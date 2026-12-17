#!/usr/bin/env python3
"""Passkey addition in a signed-in settings sheet, using disposable localhost only."""
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import post  # noqa: E402
from ui.passkey_fixture import add_authenticator, chromium, setup_owner, sidebar_tap  # noqa: E402


def exercise(page, setup_token, clear_key):
    setup_owner(page, e2e.origin, setup_token)
    sidebar_tap(page, "#sidebar-manage")
    page.locator("#open-settings-security").tap()
    keys, add, status = [page.locator(sel) for sel in (".key-row", "#passkey-add", "#key-status")]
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
    expect(add).to_have_text("パスキーで本人確認")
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
    expect(add).to_have_text("パスキーで本人確認")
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
    expect(add).to_have_text("登録を続ける")
    expect(status).to_contain_text("本人確認ができました")
    expect(keys).to_have_count(1)

    # Language changes in another tab must not reset or mislabel a prepared
    # registration; the original trusted tap still submits the same ticket.
    other = page.context.new_page()
    try:
        other.goto(e2e.origin + "/ui")
        other.evaluate("localStorage.setItem('rondclave.locale.v1', 'en')")
        expect(add).to_have_text("Continue setup")
        expect(status).to_contain_text("Identity verified")
        assert page.context.cookies(e2e.origin) == cookie
        other.evaluate("localStorage.removeItem('rondclave.locale.v1')")
        expect(add).to_have_text("登録を続ける")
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
    expect(add).to_have_text("登録を続ける")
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


def run(cloud):
    with e2e.server(cloud) as token, sync_playwright() as pw, chromium(pw) as browser:
        context = browser.new_context(viewport={"width": 390, "height": 780}, is_mobile=True,
                                has_touch=True, locale="ja-JP", ignore_https_errors=cloud)
        page = context.new_page()
        cdp, old = add_authenticator(page)

        def clear_key():
            cdp.send("WebAuthn.removeVirtualAuthenticator", {"authenticatorId": old})
            add_authenticator(page)

        exercise(page, token, clear_key)
        print(("workerd" if cloud else "native") + ": step-up passkey addition PASS · Chromium", browser.version)


if __name__ == "__main__":
    run("--cloud" in sys.argv)
