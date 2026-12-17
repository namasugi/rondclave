#!/usr/bin/env python3
"""Muse service owner UI on disposable loopback workerd; no Muse/browser secrets."""
from contextlib import closing
import hashlib
import json
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch
import uuid

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from muse_web_http import mkroom  # noqa: E402
from ui.passkey_fixture import login_owner, owner_page, setup_owner  # noqa: E402


ENTRY = "/connectors/muse/service"
OWNER = "**/connectors/muse/v2/owner/"
FIXTURE_CLIPBOARD = """
Object.defineProperty(navigator, 'clipboard', {value: {writeText: async text => {
    if (window.rejectCopy) throw new DOMException('fixture denial', 'NotAllowedError');
    if (window.delayCopy) await new Promise(resolve => { window.completeCopy = resolve; });
    const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
    window.writes ??= [];
    window.writes.push({
        digest: Array.from(new Uint8Array(bytes), n => n.toString(16).padStart(2, '0')).join(''),
        looksSecret: /^rms1_[a-f0-9]{64}$/.test(text),
        containsSecret: /rms1_[a-f0-9]{64}/.test(text),
        includesRoute: text.includes('route_id'),
        includesProbe: text.includes('GET me'),
        reusableProtocol: ['POST me','POST pull','POST page','POST finish'].every(op => text.includes(op)),
        ownChatOnly: text.includes('そのチャット自身のUUIDを確認できる場合にだけ') &&
            text.includes('他のチャットのIDを流用・推測しない'),
        manualOnly: text.includes('Rondclaveで明示的に紐づけた部屋') && text.includes('手動で依頼された後にだけ'),
        initialProbeOnly: text.includes('初回はキー入力後の GET me だけ'),
    });
}}});
"""


def run():
    with (tempfile.TemporaryDirectory(prefix="muse-service-ui-") as tmp,
          sync_playwright() as pw, owner_page(pw, True) as page):
        state = Path(tmp) / "state"
        port = e2e.free_port()
        def same():
            return patch.object(e2e, "free_port", side_effect=[port, e2e.free_port()])

        def load_entry():
            response = page.goto(e2e.origin + ENTRY)
            assert response.status == 200
            assert response.headers["cache-control"] == "no-store"
            assert "frame-ancestors 'none'" in response.headers["content-security-policy"]

        page.add_init_script(FIXTURE_CLIPBOARD)
        page_errors = []
        page.on("pageerror", lambda error: page_errors.append(str(error)))
        with same(), e2e.server(True, persist=state) as setup:
            assert page.goto(e2e.origin + ENTRY).status == 404
            e2e.use_session(setup_owner(page, e2e.origin, setup))
            post("admin_add", {"id":"tulip", "display_name":"Museテスト"})
            a, b, c = [mkroom(n) for n in ("scope-read", "scope-write", "not-for-muse")]
            assert page.goto(e2e.origin + ENTRY).status == 404
            page.goto("about:blank")

        cfg = {"RCLV_MUSE_WEB":"1", "RCLV_MUSE_WEB_AGENT":"tulip", "RCLV_MUSE_SERVICE":"1"}
        with same(), e2e.server(True, persist=state, variables=cfg):
            e2e.use_session(login_owner(page, e2e.origin))
            load_entry()
            expect(page.locator("#issue-key")).to_be_enabled()
            expect(page.locator("#key-state")).to_have_text("キーなし")
            expect(page.locator("#room-count")).to_have_text("テーブル 0件")
            expect(page.locator("#room-help")).to_contain_text("テーブルの権限")

            # Use the real return-lock and WebAuthn API with this test page's
            # virtual passkey. Cancel once without producing an assertion,
            # then verify again without reloading or issuing anything.
            page.evaluate("localStorage.setItem('rondclave.returnLock','on')")
            viewer = {k:post("chat_whoami")[k] for k in ("id","role","generation")}
            locked = post("session_lock", {"viewer":viewer, "enabled":True})
            assert locked["locked"] and locked["screen_key"]
            load_entry()
            expect(page.locator("#settings")).to_be_hidden()
            expect(page.locator("#room option")).to_have_count(1)  # placeholder only
            expect(page.locator("#reauth")).to_be_visible()
            page.evaluate("""() => {
                const prototype = CredentialsContainer.prototype;
                const get = prototype.get;
                prototype.get = function(...args) {
                    prototype.get = get;
                    return Promise.reject(new DOMException('fixture cancelled','NotAllowedError'));
                };
            }""")
            page.locator("#reauth").click()
            expect(page.locator("#notice")).to_contain_text("パスキーを確認できませんでした")
            expect(page.locator("#settings")).to_be_hidden()
            with page.expect_response("**/auth/finish") as checked:
                page.locator("#reauth").click()
            assert checked.value.status == 200
            assert checked.value.json()["screen_key"]
            expect(page.locator("#settings")).to_be_visible()
            expect(page.locator("#issue-key")).to_be_enabled()
            expect(page.locator("#room-form")).to_be_hidden()

            page.locator("#setup-steps").click()
            expect(page.locator("#key-feedback")).to_contain_text("登録手順をコピーしました")
            assert page.evaluate("""() => {
                const w = writes[0];
                return w.includesProbe && w.initialProbeOnly && w.reusableProtocol &&
                    w.ownChatOnly && w.manualOnly && !w.containsSecret;
            }""")
            with page.expect_response(OWNER + "issue") as issued:
                page.locator("#issue-key").click()
            assert issued.value.status == 200
            key = issued.value.json()["key"]
            expect(page.locator("#copy-key")).to_be_visible()
            expect(page.locator("#room-form")).to_be_hidden()
            assert key not in page.content()
            assert page.evaluate("writes.length") == 1
            page.evaluate("window.rejectCopy = true")
            page.locator("#copy-key").click()
            expect(page.locator("#key-feedback")).to_contain_text("コピーできませんでした")
            expect(page.locator("#copy-key")).to_be_enabled()
            page.evaluate("window.rejectCopy = false; window.delayCopy = true")
            page.locator("#copy-key").click()
            expect(page.locator("#copy-key")).to_be_disabled()
            expect(page.locator("#key-feedback")).to_have_text("コピーしています…")
            page.evaluate("window.delayCopy = false; window.completeCopy()")
            expect(page.locator("#key-feedback")).to_contain_text("キーをコピーしました")
            assert page.evaluate("writes[1].looksSecret")
            assert page.evaluate("writes[1].digest") == hashlib.sha256(key.encode()).hexdigest()
            assert key not in page.content()

            # Add the two explicit base grants as the same authenticated
            # test owner, without asking for a fresh passkey for either room.
            origin = e2e.origin
            screen = checked.value.json()["screen_key"]
            def grant_with_screen(r, permission):
                page.evaluate("""async ({room_id, permission, screen}) => {
                    const r = await fetch('/api/admin_grant', {method:'POST',
                        credentials:'same-origin', headers:{'Content-Type':'application/json',
                        'X-Rondclave-Screen':screen}, body:JSON.stringify({id:'tulip',room_id,permission})});
                    if (r.status !== 200) throw new Error('synthetic grant update refused');
                }""", dict(room_id=r,permission=permission,screen=screen))
            grant_with_screen(a, "read")
            grant_with_screen(b, "write")

            # Refresh the room options, retaining the active lock-aware
            # session. Neither checking nor adding rooms needs step-up.
            page.locator("#refresh-rooms").click()
            expect(page.locator("#room option")).to_have_count(3)
            assert "not-for-muse" not in page.locator("#room").inner_text()
            room_auth, registration_ops = [], []
            def record(request):
                if "/auth/" in request.url:
                    room_auth.append(1)
                if request.url.endswith("/owner/issue"):
                    registration_ops.append(1)
            page.on("request", record)
            first, second = str(uuid.uuid4()), str(uuid.uuid4())
            page.set_viewport_size({"width":320, "height":640})
            page.emulate_media(color_scheme="dark")
            expect(page.locator("html")).to_have_attribute("data-theme","dark")
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            page.locator("#room").select_option(a)
            expect(page.locator("#allow-reply")).to_be_disabled()
            expect(page.locator("#allow-actions")).to_be_disabled()
            expect(page.locator("#allow-reply")).not_to_be_checked()
            page.locator("#chat").fill("https://muse.ai.invalid/thread/" + first)
            page.locator("#bind-room").click()
            expect(page.locator("#room-feedback")).to_contain_text("URLをコピー")
            expect(page.locator("#room-count")).to_have_text("テーブル 0件")
            page.locator("#chat").fill("https://muse.ai/thread/" + first)
            with page.expect_response(OWNER + "bind") as binding:
                page.locator("#bind-room").click()
            assert binding.value.status == 200
            assert binding.value.request.post_data_json["allow_reply"] is False
            expect(page.locator("#room-count")).to_have_text("テーブル 1件")
            expect(page.locator("#room-links")).to_contain_text("閲覧のみ")
            page.locator("#room-steps").click()
            expect(page.locator("#room-feedback")).to_contain_text("テーブルの手順をコピーしました")
            assert page.evaluate("writes.at(-1).includesRoute && !writes.at(-1).containsSecret")

            page.locator("#room").select_option(b)
            expect(page.locator("#allow-reply")).not_to_be_checked()
            expect(page.locator("#allow-reply")).to_be_enabled()
            expect(page.locator("#room-handoff")).to_be_hidden()
            page.locator("#chat").fill(second)
            page.locator("#allow-reply").check()
            with page.expect_response(OWNER + "bind") as binding:
                page.locator("#bind-room").click()
            assert binding.value.status == 200 and binding.value.request.post_data_json["allow_reply"]
            assert binding.value.request.post_data_json["allow_actions"] is False
            expect(page.locator("#room-count")).to_have_text("テーブル 2件")
            expect(page.locator("#room-links")).to_contain_text("閲覧・返信")
            assert not room_auth and not registration_ops

            edit = page.get_by_role("button", name="private-scope-writeの権限を確認")
            edit.click()
            expect(page.locator("#allow-reply")).to_be_checked()
            expect(page.locator("#allow-actions")).to_be_enabled()
            expect(page.locator("#allow-actions")).not_to_be_checked()
            page.locator("#allow-actions").check()
            page.locator("#chat").fill(second)
            with page.expect_response(OWNER + "bind") as binding:
                page.locator("#bind-room").click()
            assert binding.value.status == 200 and binding.value.request.post_data_json["allow_actions"]
            expect(page.locator("#room-links")).to_contain_text("閲覧・書き込み")
            edit.click()
            expect(page.locator("#allow-actions")).to_be_checked()
            page.locator("#allow-reply").uncheck()
            expect(page.locator("#allow-actions")).to_be_disabled()
            expect(page.locator("#allow-actions")).not_to_be_checked()
            page.locator("#chat").fill(second)
            with page.expect_response(OWNER + "bind") as binding:
                page.locator("#bind-room").click()
            assert binding.value.status == 200
            expect(page.locator("#room-links")).not_to_contain_text("閲覧・返信")
            assert not room_auth and not registration_ops

            # Unbinding is reversible only with a fresh side-chat; the
            # other room and the shared service key must remain intact.
            unbind = page.get_by_role("button", name="private-scope-writeとの連携を解除")
            unbind.click()
            expect(page.get_by_role("dialog")).to_be_visible()
            page.keyboard.press("Escape")
            expect(page.get_by_role("dialog")).to_be_hidden()
            expect(page.locator("#room-count")).to_have_text("テーブル 2件")
            unbind.click()
            with page.expect_response(OWNER + "unbind") as detached:
                page.locator("#confirm-action").click()
            assert detached.value.status == 200
            expect(page.locator("#room-count")).to_have_text("テーブル 1件")
            expect(page.locator("#room-links")).to_contain_text("private-scope-read")
            expect(page.locator("#key-state")).to_have_text("キー有効")
            assert not room_auth and not registration_ops

            page.locator("#issue-key").click()
            expect(page.get_by_role("dialog")).to_be_visible()
            expect(page.get_by_role("dialog")).to_contain_text("紐づけ済みのテーブルはそのまま")
            with page.expect_response(OWNER + "issue") as rotated:
                page.locator("#confirm-action").click()
            assert rotated.value.status == 200
            revised = rotated.value.json()["key"]
            assert revised != key
            expect(page.locator("#copy-key")).to_be_visible()
            expect(page.locator("#room-count")).to_have_text("テーブル 1件")
            assert revised not in page.content()

            page.evaluate("window.dispatchEvent(new Event('pagehide'))")
            expect(page.locator("#settings")).to_be_hidden()
            expect(page.locator("#room-links li")).to_have_count(0)
            expect(page.locator("#copy-key")).to_be_hidden()
            page.locator("#reauth").click()
            expect(page.locator("#key-state")).to_have_text("キー有効")
            expect(page.locator("#room-count")).to_have_text("テーブル 1件")
            expect(page.locator("#copy-key")).to_be_hidden()

            page.locator("#revoke-key").click()
            expect(page.get_by_role("dialog")).to_contain_text("すべてのテーブルとの連携")
            with page.expect_response(OWNER + "revoke") as revoked:
                page.locator("#confirm-action").click()
            assert revoked.value.status == 200
            expect(page.locator("#key-state")).to_have_text("キーなし")
            expect(page.locator("#room-count")).to_have_text("テーブル 0件")
            expect(page.locator("#room-form")).to_be_hidden()
            assert page.url == origin + ENTRY

            # A later issuance may have exactly the same UNIX expiry. An
            # observed version mismatch must withhold the key regardless.
            def supersede_status(route):
                # A fresh loopback connection avoids the browser's request
                # pool retaining the TLS socket of a previous fixture Worker.
                request = route.request
                path = "/connectors/muse/v2/owner/status"
                assert request.method == "POST" and request.url == origin + path
                headers = request.all_headers()
                with closing(e2e.fixture_connection(8)) as conn:
                    conn.request("POST", path, request.post_data_buffer,
                                 {h: headers[h] for h in ("content-type", "cookie", "origin",
                                                          "x-rondclave-screen")})
                    response = conn.getresponse()
                    assert response.status == 200
                    data = json.loads(response.read())
                data["version"] = "0" * 64 if data["version"] != "0" * 64 else "1" * 64
                route.fulfill(status=200, content_type="application/json", body=json.dumps(data))

            copied = page.evaluate("window.writes?.length || 0")
            page.route(OWNER + "status", supersede_status)
            with page.expect_response(OWNER + "issue") as superseded:
                page.locator("#issue-key").click()
            assert superseded.value.status == 200
            expect(page.locator("#notice")).to_contain_text("操作結果を確認できません")
            expect(page.locator("#copy-key")).to_be_hidden()
            expect(page.locator("#settings")).to_be_hidden()
            assert superseded.value.json()["key"] not in page.content()
            assert page.evaluate("window.writes?.length || 0") == copied
            page.unroute(OWNER + "status")
            page.locator("#retry").click()
            expect(page.locator("#key-state")).to_have_text("キー有効")
            expect(page.locator("#copy-key")).to_be_hidden()
            page.evaluate("localStorage.removeItem('rondclave.returnLock')")
            page.goto("about:blank")
            assert not page_errors, page_errors

        # The service registration survived, but the deployment changed
        # scope. Revoke remains available; issue and room assignment do not.
        with same(), e2e.server(True, persist=state, variables=dict(cfg,RCLV_MUSE_WEB_ROOM=a)):
            e2e.use_session(login_owner(page, e2e.origin))
            load_entry()
            expect(page.locator("#room-help")).to_contain_text("接続先の設定が変わりました")
            expect(page.locator("#key-state")).to_have_text("停止中")
            expect(page.locator("#issue-key")).to_be_disabled()
            expect(page.locator("#room-form")).to_be_hidden()
            expect(page.locator("#revoke-key")).to_be_enabled()
            page.locator("#revoke-key").click()
            with page.expect_response(OWNER + "revoke") as revoked:
                page.locator("#confirm-action").click()
            assert revoked.value.status == 200
            expect(page.locator("#key-state")).to_have_text("キーなし")
            expect(page.locator("#issue-key")).to_be_enabled()
            assert not page_errors, page_errors
    print("PASS: Muse service owner UI · passkey/return lock · one registration, two rooms · version/scope fencing · masked fixture only")


if __name__ == "__main__":
    run()
