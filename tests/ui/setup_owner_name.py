#!/usr/bin/env python3
"""Choose an owner display name through the actual first-passkey ceremony."""
import json
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import post  # noqa: E402
from ui.passkey_fixture import add_authenticator, chromium, login_owner  # noqa: E402


def run(cloud):
    with e2e.server(cloud) as token, sync_playwright() as pw, chromium(pw) as browser:
        context = browser.new_context(
            viewport={"width": 390, "height": 780}, is_mobile=True, has_touch=True,
            locale="es-MX", ignore_https_errors=cloud,
        )
        page = context.new_page()
        add_authenticator(page)
        requests, errors = [], []
        page.on("request", lambda req: requests.append(req) if req.url.endswith("/auth/begin") else None)
        page.on("pageerror", lambda err: errors.append(str(err)))
        page.goto(e2e.origin + "/setup#" + token)
        assert page.url == e2e.origin + "/ui"
        field, button = page.locator("#setup-name"), page.locator("#passkey-setup")
        expect(field).to_be_visible()
        expect(field).to_have_accessible_name("Nombre visible")
        expect(field).to_have_value("")
        expect(field).not_to_be_focused()
        button.click()
        assert not requests  # Native required-field validation.
        field.fill("   ")
        button.click()
        expect(page.locator("#login-message")).not_to_be_empty()
        assert not requests  # Whitespace-only is also rejected before WebAuthn.
        name = "円卓のナナ / Nadia"
        field.fill(name)
        other = context.new_page()
        other.goto(e2e.origin + "/ui")
        other.evaluate("localStorage.setItem('rondclave.locale.v1', 'zh-Hant')")
        expect(page.locator("html")).to_have_attribute("lang", "zh-Hant")
        expect(field).to_have_accessible_name("顯示名稱")
        expect(field).to_have_value(name)
        other.close()
        expect(field).to_be_visible()

        def finish_with_another_name(route):
            data = route.request.post_data_json
            data.update({"locale": "en", "display_name": "Not the chosen name"})
            route.continue_(post_data=json.dumps(data))

        page.route("**/auth/finish", finish_with_another_name, times=1)
        with (page.expect_response("**/auth/begin") as begin,
              page.expect_response("**/auth/finish") as finish):
            button.click()
        assert begin.value.ok and finish.value.ok
        start = requests[0].post_data_json
        assert start["locale"] == "zh-Hant" and start["display_name"] == name
        label = begin.value.json()["options"]["user"]
        assert label["name"] == name and label["displayName"] == name
        expect(page.locator("#recovery-code")).to_be_visible()
        page.locator("#recovery-saved").click()
        expect(page.locator("#app")).to_be_visible()
        assert not field.input_value()

        def confirmed_profile():
            profile = post(page, "chat_whoami")
            assert (profile["id"], profile["handle"], profile["display_name"]) == ("boss", "owner", name)

        confirmed_profile()
        page.evaluate("""() => {
            const key = 'rondclave.locale.v1';
            localStorage.setItem(key, 'ja');
            window.dispatchEvent(new StorageEvent('storage', {key, newValue:'ja'}));
        }""")
        expect(page.locator("html")).to_have_attribute("lang", "ja")
        login_owner(page, e2e.origin)
        confirmed_profile()
        assert not errors, errors
        print(("workerd" if cloud else "native") + ": setup owner name and stable handle PASS")


if __name__ == "__main__":
    run("--cloud" in sys.argv)
