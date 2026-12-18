#!/usr/bin/env python3
"""Normal native HTML navigation after genuine disposable WebAuthn onboarding."""
import json
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
import time

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from gadget_pilot_http import AGENT, BASE, MARKER, ROOM, fixture, sha  # noqa: E402
from ui.passkey_fixture import owner_page  # noqa: E402


def browser_form(wrapper, cfg):
    # No local/private browser profile, preseeded browser session, or captured
    # cookies. Use the public first-party setup buttons and virtual test passkey.
    with e2e.server(True, wrangler_config=wrapper, variables={"RCLV_GADGET_PILOT":json.dumps(cfg)}) as setup:
        with sync_playwright() as pw, owner_page(pw,True) as page:
            page.goto(e2e.origin+"/setup#"+setup)
            page.locator("#setup-name").fill("試験用オーナー")
            with page.expect_response(e2e.origin+"/auth/finish") as finished:
                page.locator("#passkey-setup").click()
            assert finished.value.status==200
            expect(page.locator("#recovery-code")).to_be_visible()
            page.locator("#recovery-saved").click()
            expect(page.locator("#app")).to_be_visible()
            # A client block of setup.js cannot hide errors or disable the form.
            page.route("**"+BASE+"setup.js",lambda route:route.abort("blockedbyclient"))
            devtools=page.context.new_cdp_session(page)
            devtools.send("Emulation.setScriptExecutionDisabled",{"value":True})
            page.goto(e2e.origin+BASE+"setup")
            expect(page.locator("#pilot-prepare")).to_be_visible()
            assert page.locator("script").count()==0
            with page.expect_response(e2e.origin+BASE+"prepare-form") as prepared:
                page.locator("#pilot-prepare").click()
            r=prepared.value
            assert r.request.method=="POST" and r.request.is_navigation_request()
            assert r.request.header_value("Origin")==e2e.origin
            assert not r.request.post_data
            assert r.status==200,r.status
            expect(page.locator("#pilot-status")).to_have_text("非公開テストの準備ができました。")
            expect(page.locator("#pilot-channel-id")).to_have_text(re.compile("[a-f0-9]{64}"))
            expect(page.locator("#pilot-route-id")).to_have_text(re.compile("[a-f0-9]{64}"))


if __name__=="__main__":
    subprocess.run(["sh","scripts/build-worker.sh"],check=True)
    with tempfile.TemporaryDirectory(prefix="gadget-owner-browser-") as tmp:
        now=int(time.time())
        cfg=dict(agent=AGENT,room=ROOM,marker_hash=sha(MARKER),
            side_chat_hash=sha("fixture side chat"),relay_key_hash=sha(secrets.token_hex(32)),
            key_hash=sha("mg1_"+secrets.token_hex(32)),issued=now-1,expires=now+300)
        browser_form(fixture(Path(tmp),None),cfg)
    print("PASS: real Chromium WebAuthn setup, JavaScript-disabled native form and same-origin HTML receipt")
