#!/usr/bin/env python3
"""Exercise the hosted Solid Muse screens in isolated workerd + mobile WebKit."""

from pathlib import Path
import sys
import tempfile
import uuid

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from muse_web_http import mkroom  # noqa: E402
from ui.passkey_fixture import owner_page, setup_owner  # noqa: E402


def run():
    cfg = {"RCLV_MUSE_WEB":"1", "RCLV_MUSE_WEB_AGENT":"tulip", "RCLV_MUSE_SERVICE":"1"}
    setup, service = "/connectors/muse/setup", "/connectors/muse/service"
    with (tempfile.TemporaryDirectory(prefix="muse-solid-webkit-") as tmp,
          sync_playwright() as pw, owner_page(pw, True) as chromium,
          e2e.server(True, persist=Path(tmp), variables=cfg) as token):
        session = setup_owner(chromium, e2e.origin, token)
        e2e.use_session(session)
        post("admin_add", {"id":"tulip", "display_name":"Muse fixture"})
        room = mkroom("web-kit-room")
        post("admin_grant", {"id":"tulip","room_id":room,"permission":"write"})
        post("admin_inbox", {"id":"tulip","enabled":True,"rooms":[room],"mode":"poll"})
        browser = pw.webkit.launch()
        try:
            context = browser.new_context(viewport={"width":390,"height":784}, is_mobile=True,
                                          has_touch=True, locale="ja-JP", ignore_https_errors=True)
            page = context.new_page()
            assert page.goto(e2e.origin + service).status == 401
            context.add_cookies([session])
            # Verify the protected static bytes before opening either
            # integration page or generating any credential.
            for route, name in ((setup, "setup"), (service, "service")):
                script = page.request.get(e2e.origin + route + ".js")
                assert script.status == 200
                assert script.headers["content-type"].startswith("text/javascript")
                assert script.headers["cache-control"] == "no-store"
                assert script.body() == Path(f"web/solid-muse-{name}.js").read_bytes()
            errors, csp = [], []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.add_init_script("""document.addEventListener('securitypolicyviolation',
                e => window.csp.push(e.violatedDirective)); window.csp = [];
                Object.defineProperty(navigator, 'clipboard', {value: {writeText: async text => {
                  window.onlyLength = text.length;
                }}});""")

            # Check language selection actually happens on both protected pages.
            for language, setup_title, service_title in (
                ("en", "Connect Muse", "Muse integration"),
                ("ja", "Muse接続", "Muse連携"),
                ("zh-Hans", "连接 Muse", "Muse 集成"),
                ("zh-Hant", "連接 Muse", "Muse 整合"),
                ("es", "Conectar Muse", "Integración de Muse"),
                ("pt-BR", "Conectar Muse", "Integração do Muse"),
                ("it", "Connect Muse", "Muse integration"),
            ):
                for path, title in ((setup, setup_title), (service, service_title)):
                    response = page.goto(e2e.origin + path)
                    assert response.status == 200
                    assert response.headers["cache-control"] == "no-store"
                    assert "frame-ancestors 'none'" in response.headers["content-security-policy"]
                    # Unsupported override behaves as system; explicitly model
                    # an unsupported device separately from the Japanese fixture.
                    if language == "it":
                        page.evaluate("""Object.defineProperty(navigator, 'languages', {value:['it-IT']});
                            localStorage.removeItem('rondclave.locale.v1');
                            dispatchEvent(new Event('languagechange'));""")
                    else:
                        page.evaluate("(lang) => localStorage.setItem('rondclave.locale.v1', lang)", language)
                        page.reload()
                    expect(page.locator("h1")).to_have_text(title)
                    expect(page.locator("html")).to_have_attribute("lang", "en" if language == "it" else language)
                    expect(page.locator("#issue" if path == setup else "#issue-key")).to_be_enabled()
                    csp.extend(page.evaluate("window.csp"))

            page.evaluate("localStorage.setItem('rondclave.locale.v1', 'ja')")
            page.goto(e2e.origin + service)
            expect(page.locator("#issue-key")).to_be_enabled()
            response = page.locator("#issue-key")
            with page.expect_response("**/v2/owner/issue") as issued:
                response.click()
            assert issued.value.status == 200
            secret = issued.value.json()["key"]
            assert secret not in page.content()
            expect(page.locator("#copy-key")).to_be_enabled()
            page.locator("#copy-key").click()
            expect(page.locator("#copy-key")).to_be_hidden()
            assert page.evaluate("window.onlyLength") == len(secret)
            page.locator("#room").select_option(room)
            page.locator("#chat").fill("https://muse.ai/thread/" + str(uuid.uuid4()))
            expect(page.locator("#allow-reply")).to_be_enabled()
            with page.expect_response("**/v2/owner/bind") as binding:
                page.locator("#bind-room").click()
            assert binding.value.status == 200
            expect(page.locator("#room-count")).to_have_text("テーブル 1件")
            assert page.locator("#room-links").get_by_text("private-web-kit-room").is_visible()
            page.locator("#room").select_option("")
            page.get_by_role("button", name="private-web-kit-roomの権限を確認").click()
            expect(page.locator("#room + .rclv-select-trigger")).to_contain_text("private-web-kit-room")
            page.locator("#revoke-key").click()
            expect(page.locator("#confirm")).to_be_visible()
            with page.expect_response("**/v2/owner/revoke") as revoked:
                page.locator("#confirm-action").click()
            assert revoked.value.status == 200
            expect(page.locator("#room-count")).to_have_text("テーブル 0件")
            csp.extend(page.evaluate("window.csp"))

            # Exercise the separate legacy bundle and its native fallbacks.
            page.goto(e2e.origin + setup)
            expect(page.locator("#issue")).to_be_enabled()
            assert page.locator("#room").input_value() == "0"
            page.locator("#chat").fill("https://muse.ai/thread/" + str(uuid.uuid4()))
            page.locator("#expiry").select_option("3600")
            with page.expect_response("**/v1/owner/issue") as issued:
                page.locator("#issue").click()
            assert issued.value.status == 200
            assert issued.value.request.post_data_json["ttl_s"] == 3600
            older = issued.value.json()["key"]
            assert older not in page.content()
            expect(page.locator("#key")).to_be_visible()
            page.locator("#key").click()
            expect(page.locator("#key")).to_be_disabled()
            assert page.evaluate("window.onlyLength") == len(older)
            expect(page.locator("#issue")).to_have_text("キーを再発行")
            expect(page.locator("#issue")).to_be_enabled()
            page.evaluate("window.dispatchEvent(new Event('pagehide'))")
            expect(page.locator("#handoff")).to_be_hidden()
            csp.extend(page.evaluate("window.csp"))
            assert not csp, csp
            assert not errors, errors
        finally:
            browser.close()
    print("PASS: authenticated workerd + mobile WebKit · both Solid bundles · six locales/fallback · scope · key isolation")


if __name__ == "__main__":
    run()
