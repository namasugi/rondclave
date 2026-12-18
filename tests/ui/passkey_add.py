#!/usr/bin/env python3
"""Passkey addition in a signed-in settings sheet, using disposable localhost only."""
import os
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import post  # noqa: E402
from ui.passkey_fixture import add_authenticator, chromium, setup_owner, sidebar_tap  # noqa: E402


def initial_action(page, label):
    add = page.get_by_role("button", name=label, exact=True)
    expect(add).to_have_attribute("id", "passkey-add")
    expect(add).to_have_attribute("title", label)
    expect(add).to_have_attribute("aria-describedby", "key-status")
    expect(add.locator("svg")).to_have_attribute("aria-hidden", "true")
    expect(add.locator("svg path")).to_have_count(3)
    expect(add.locator("svg")).to_be_visible()
    # Check layout sizes rather than transient rectangles while the account
    # page itself is animating from the parent Settings page.
    dimensions = add.evaluate("""el => {
        const glyph = getComputedStyle(el.querySelector('svg'));
        const caption = el.querySelector('span');
        return [el.offsetWidth, el.offsetHeight, getComputedStyle(el).borderTopWidth,
            glyph.width, glyph.height, caption.offsetWidth, caption.offsetHeight];
    }""")
    assert dimensions[0]>=44 and dimensions[1]>=44 and dimensions[2:] == ["0px","24px","24px",1,1], dimensions
    return add


def caption_visible(add, label):
    expect(add).to_have_text(label)
    expect(add).to_have_attribute("aria-label", label)
    expect(add).to_have_attribute("title", label)
    assert add.locator("span").evaluate("el => el.getBoundingClientRect().width > 1")


def exercise(page, clear_key):
    sidebar_tap(page, "#sidebar-manage")
    page.locator("#open-settings-security").tap()
    keys, status = [page.locator(sel) for sel in (".key-row", "#key-status")]
    add = initial_action(page, "パスキーを追加")
    # Retain one button node throughout because the WebAuthn handler is bound
    # once. Use its stable selector once the accessible name starts changing.
    add.evaluate("el => { window.initialPasskeyAction = el; }")
    add = page.locator("#passkey-add")
    expect(keys).to_have_count(1)
    # On the first Add click, simulate the production five-minute rejection.
    # Its exact server cutoff/binding/replay are tested independently in Rust;
    # both the confirmation and subsequent registration are REAL WebAuthn here.
    failures = []
    path = e2e.origin + "/auth/begin"

    def expired(route):
        assert route.request.post_data_json == {"mode": "add"}
        failures.append(1)
        route.fulfill(status=403, json={"error": {"code": "REAUTH_REQUIRED"}})

    page.route(path, expired, times=1)
    add.tap()
    caption_visible(add, "パスキーで本人確認")
    expect(status).to_contain_text("登録済みのパスキー")
    expect(page.locator("#settings-security")).to_be_visible()
    assert failures == [1]
    page.evaluate("""() => {
        const credentials = navigator.credentials;
        window.K = credentials.get;
        credentials.get = () => Promise.reject(new DOMException('test cancel', 'NotAllowedError'));
    }""")
    add.tap()
    expect(status).to_contain_text("もう一度お試しください")
    expect(add).to_be_enabled()
    caption_visible(add, "パスキーで本人確認")
    expect(keys).to_have_count(1)
    page.evaluate("() => { navigator.credentials.get = K; delete window.K; }")
    cookie = page.context.cookies(e2e.origin)
    for headers in ({}, {"Origin": "https://different.example"}):
        cs = page.request.post(path, headers=headers, data={"mode": "confirm_add"})
        assert cs.status == 403
    # A rejected assertion is not an expired browser session.
    page.route("**/auth/finish", lambda route: route.fulfill(
        status=401, json={"error": {"code": "UNAUTHORIZED"}}
    ), times=1)
    add.tap()
    expect(status).to_contain_text("このアカウントのパスキー")
    expect(page.locator("#settings-security")).to_be_visible()
    assert page.context.cookies(e2e.origin) == cookie
    with page.expect_response("**/auth/begin") as begin, page.expect_response("**/auth/finish") as confirmed:
        add.tap()
    assert begin.value.request.post_data_json == {"mode": "confirm_add"}
    assert confirmed.value.status == 200
    ready = confirmed.value.json()
    assert ready["status"] == "add_ready" and "session" not in ready and "screen_key" not in ready
    assertion = begin.value.json()["options"]
    assert assertion["rpId"] == "localhost" and assertion["userVerification"] == "required"
    options = ready["options"]
    assert options["rp"]["id"] == "localhost"
    assert options["authenticatorSelection"]["userVerification"] == "required"
    assert options["authenticatorSelection"]["residentKey"] == "required"
    assert len(options["excludeCredentials"]) == 1
    assert page.context.cookies(e2e.origin) == cookie
    caption_visible(add, "登録を続ける")
    expect(status).to_contain_text("本人確認ができました")
    expect(keys).to_have_count(1)

    # Language changes in another tab must not reset or mislabel a prepared
    # registration; the original trusted tap still submits the same ticket.
    other = page.context.new_page()
    try:
        other.goto(e2e.origin + "/ui")
        other.evaluate("localStorage.setItem('rondclave.locale.v1', 'en')")
        caption_visible(add, "Continue setup")
        expect(status).to_contain_text("Identity verified")
        assert page.context.cookies(e2e.origin) == cookie
        other.evaluate("localStorage.removeItem('rondclave.locale.v1')")
        caption_visible(add, "登録を続ける")
    finally:
        other.close()

    # Test a native registration cancellation, without consuming the ticket.
    # This call must be on the original click stack with fresh activation.
    page.evaluate("""() => {
        const credentials = navigator.credentials;
        window.C = credentials.create;
        credentials.create = () => {
            window.registrationActivation = navigator.userActivation.isActive;
            return Promise.reject(new DOMException('test cancel', 'NotAllowedError'));
        };
    }""")
    add.tap()
    expect(status).to_contain_text("もう一度お試しください")
    caption_visible(add, "登録を続ける")
    assert page.evaluate("registrationActivation")
    page.evaluate("() => { navigator.credentials.create = C; delete window.C; }")

    # A separate credential store supplies a real second, distinct passkey.
    clear_key()
    with page.expect_response("**/auth/finish") as joined:
        add.tap()
    assert joined.value.status == 200
    assert joined.value.request.post_data_json["ticket"] == ready["ticket"]
    expect(status).to_contain_text("パスキーを追加しました")
    expect(keys).to_have_count(2)
    expect(page.locator("#settings-security")).to_be_visible()
    assert len(post(page, "my_passkeys")) == 2
    assert initial_action(page, "パスキーを追加").evaluate("el => el === window.initialPasskeyAction")


def geometry(browser, session, cloud, webkit):
    for width, locale, title, theme in (
        (320, "ja-JP", "パスキーを追加", "light"),
        (390, "es-ES", "Añadir una clave de acceso", "dark"),
        (1150, "en-US", "Add a passkey", "light"),
    ):
        mobile = width < 760
        method = "tap" if mobile else "click"
        with browser.new_context(viewport={"width": width, "height": 800}, is_mobile=mobile,
                                 has_touch=mobile, locale=locale, color_scheme=theme,
                                 ignore_https_errors=cloud) as context:
            context.add_cookies([session])
            page = context.new_page()
            page.set_default_timeout(8000)
            page.add_init_script(f"localStorage.setItem('rondclave.locale.v1', '{locale[:2]}')")
            errors = []
            page.on("pageerror", lambda exc: errors.append(str(exc)))
            page.goto(e2e.origin + "/ui")
            expect(page.locator("#app")).to_be_visible()
            if cloud:
                assert page.request.get(e2e.origin + "/app.js").body() == (e2e.ROOT / "cloud/build/app.js.txt").read_bytes()
                assert page.request.get(e2e.origin + "/style.css").body() == (e2e.ROOT / "web/style.css").read_bytes()
            sidebar_tap(page, "#sidebar-manage", method)
            getattr(page.locator("#open-settings-security"), method)()
            add = initial_action(page, title)
            expect(add).to_be_enabled()
            captures = os.environ.get("RONDCLAVE_CAPTURE_PASSKEY_ADD")
            if captures:
                page.locator("#keys").screenshot(path=str(Path(captures) / f"{browser.version}-{locale}-{theme}.png"))
            if not mobile:
                # Existing shortcut remains usable while the pointer styling
                # has no border. Use keyboard activation for the focus test.
                page.keyboard.press("Tab")
                add.focus()
                expect(add).to_be_focused()
                assert add.evaluate("el => getComputedStyle(el).outlineWidth !== '0px'")
            if width == 320:
                # Hold the real begin request so the pending attributes can be
                # observed, then let Workerd return a real challenge. WebKit
                # has no CDP virtual authenticator; cancel only the OS prompt.
                pending = []
                page.route("**/auth/begin", lambda route: pending.append(route), times=1)
                page.evaluate("""() => {
                    window.cancelledPasskeyPrompt = false;
                    navigator.credentials.create = () => {
                        window.cancelledPasskeyPrompt = true;
                        return Promise.reject(new DOMException("fixture cancel", "NotAllowedError"));
                    };
                }""")
                getattr(add, method)()
                expect(add).to_be_disabled()
                expect(add).to_have_attribute("aria-busy", "true")
                assert len(pending) == 1 and pending[0].request.post_data_json == {"mode":"add"}
                with page.expect_response("**/auth/begin") as begin:
                    pending[0].continue_()
                assert begin.value.status == 200 and begin.value.json()["options"]["rp"]["id"] == "localhost"
                add = page.locator("#passkey-add")
                expect(add).to_be_enabled()
                if add.get_attribute("aria-label") == "登録を続ける":
                    caption_visible(add, "登録を続ける")
                    add.tap()
                expect(page.locator("#key-status")).to_contain_text("もう一度お試しください")
                assert page.evaluate("window.cancelledPasskeyPrompt")
                expect(add).to_be_enabled()
                expect(add).to_have_attribute("aria-busy", "false")
            assert not errors, errors
            print(f"  {'WebKit' if webkit else 'Chromium'} {width}px {locale} {theme} PASS", flush=True)


def run(cloud, webkit):
    with e2e.server(cloud) as token, sync_playwright() as pw, chromium(pw) as browser:
        context = browser.new_context(viewport={"width": 390, "height": 780}, is_mobile=True,
                                has_touch=True, locale="ja-JP", ignore_https_errors=cloud)
        page = context.new_page()
        cdp, old = add_authenticator(page)
        page.goto(e2e.origin + "/setup#" + token)
        expect(page.locator("#passkey-setup")).to_have_text("パスキーを作成")
        assert page.locator("#passkey-setup").evaluate("el => !el.classList.contains('ink-action')")
        session = setup_owner(page, e2e.origin, token)

        def clear_key():
            cdp.send("WebAuthn.removeVirtualAuthenticator", {"authenticatorId": old})
            add_authenticator(page)

        exercise(page, clear_key)
        print(("workerd" if cloud else "native") + ": step-up passkey addition PASS · Chromium", browser.version)
        # Successful add rotates the browser session; never seed another
        # browser with the now-revoked setup session.
        session = next(c for c in context.cookies(e2e.origin) if c["name"] == session["name"])
        if webkit:
            with pw.webkit.launch() as safari:
                geometry(safari, session, cloud, True)
        else:
            geometry(browser, session, cloud, False)


if __name__ == "__main__":
    run("--cloud" in sys.argv, "--webkit" in sys.argv)
