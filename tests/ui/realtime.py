#!/usr/bin/env python3
"""Two real browser sessions against a disposable loopback Hub. No remote URLs."""
from contextlib import closing
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import authenticate, device, post, signed_in  # noqa: E402
from ui.passkey_fixture import chromium, setup_owner, sidebar_tap  # noqa: E402


# Observe the real browser transport, not just the filtered API responses.
# A dropped/disabled stream must not prevent authenticated reconciliation.
PROBE = """
const name = location.protocol === 'https:' ? 'WebSocket' : 'EventSource';
window.probe = {opened: 0, frames: [], disabled: false};
window[name] = class extends window[name] {
  constructor(...args) {
    if (probe.disabled) throw new Error('stream unavailable');
    super(...args);
    probe.client = this;
    this.addEventListener('open', () => ++probe.opened);
    this.addEventListener('message', e => probe.frames.push(e.data));
  }
};
"""


def rejected_handshakes(cloud, session):
    headers = {"Origin": e2e.origin}
    if cloud:
        headers.update({"Upgrade": "websocket", "Connection": "Upgrade",
                        "Sec-WebSocket-Version": "13", "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ=="})
    cookie = session["name"] + "=" + session["value"]
    for extra, status in [
        ({}, 401),
        ({"Cookie": cookie, "Origin": "https://other.invalid"}, 403),
        ({"Cookie": cookie, "Authorization": "Bearer ignored"}, 401),
    ]:
        with closing(e2e.fixture_connection(timeout=6)) as conn:
            conn.request("GET", "/ws" if cloud else "/events", headers=headers | extra)
            assert conn.getresponse().status == status


def join(owner, guest):
    invitation = post(owner, "admin_invite", permission="read")
    guest.goto(e2e.origin + "/invite#" + invitation["token"])
    guest.fill("#join-name", "参加者")
    authenticate(guest, "#passkey-join", "invite")
    number = guest.locator("#verification-number")
    expect(number).to_be_visible()
    expect(owner.locator("#pending-count")).to_have_text("1")
    member = post(owner, "admin_approve", id=invitation["id"], confirmation=number.text_content())
    authenticate(guest, "#pending-login", "login")
    signed_in(guest, "member")
    guest.wait_for_function("() => probe.opened > 0")
    return member["id"]


def count(page):
    frames = page.evaluate("probe.frames")
    assert all(frame == "update" for frame in frames)
    return len(frames)


def received(page, total):
    page.wait_for_function("n => probe.frames.length >= n", arg=total, timeout=5000)
    assert count(page) == total


def run(cloud):
    with e2e.server(cloud) as token, sync_playwright() as pw, chromium(pw) as browser:
        errors = []
        owner, guest = device(browser, errors), device(browser, errors)
        for page in [owner, guest]:
            page.add_init_script(PROBE)
        guest.clock.install()
        session = setup_owner(owner, e2e.origin, token)
        owner.wait_for_function("() => probe.opened > 0")
        rejected_handshakes(cloud, session)
        lobby = post(owner, "chat_create_room", name="談話室", visibility="open", client_room_id="open")["id"]
        member = join(owner, guest)
        sidebar_tap(guest, ".room-link")
        expect(guest.locator("#read-only")).to_be_visible()

        def send(room, text):
            return post(owner, "chat_send", room_id=room, body=text, client_msg_id=text)

        def grant(permission):
            post(owner, "admin_grant", room_id=private, id=member, permission=permission)

        # Keep both sockets open. A visible post is the ordering fence: even a
        # generic update about an invisible room would make the count wrong.
        start = count(guest)
        prior = count(owner)
        private = post(owner, "chat_create_room", name="個別", client_room_id="private")["id"]
        received(owner, prior + 1)
        earlier = send(private, "招待前")
        received(owner, prior + 2)
        assert count(guest) == start
        first = send(lobby, "公開範囲内")
        received(guest, start + 1)
        expect(guest.locator("#messages")).to_contain_text("公開範囲内")
        sidebar_tap(guest, "#home")
        assert send(lobby, "公開範囲内")["seq"] == first["seq"]
        post(guest, "chat_send", room_id=lobby, body="拒否", client_msg_id="denied", status=403)
        grant("read")
        received(guest, start + 2)
        sidebar_tap(guest, '.room-link[data-visibility="private"]')
        expect(guest.locator("#messages")).to_contain_text("まだ投稿がありません")
        post(owner, "chat_react", seq=earlier["seq"], emoji="👍", active=True)
        allowed = send(private, "招待後")
        received(guest, start + 3)
        expect(guest.locator("#messages")).to_contain_text("招待後")
        expect(guest.locator("#messages")).not_to_contain_text("招待前")
        post(owner, "chat_react", seq=allowed["seq"], emoji="👍", active=True)
        received(guest, start + 4)
        expect(guest.locator("#messages")).to_contain_text("👍")

        # Reconnect without navigating or manually refreshing the room.
        opened = guest.evaluate("probe.opened")
        guest.evaluate("dispatchEvent(new Event('offline'))")
        send(private, "接続の切れ目")
        guest.evaluate("dispatchEvent(new Event('online'))")
        guest.wait_for_function("n => probe.opened > n", arg=opened)
        expect(guest.locator("#messages")).to_contain_text("接続の切れ目")
        grant("none")
        expect(guest.locator(".room-link")).to_have_count(1)
        expect(guest.locator("#messages article")).to_have_count(0)
        start = count(guest)
        send(private, "退出後")
        send(lobby, "新着")
        received(guest, start + 1)
        sidebar_tap(guest, ".room-link")
        expect(guest.locator("#messages")).to_contain_text("新着")

        # The existing agent API publishes through the same commit path.
        agent = post(owner, "admin_add", id="qa-ai", display_name="テストAI")["token"]
        epoch = e2e.post("chat_whoami", agent=agent)["epoch"]
        e2e.post("chat_send", {"room_id": lobby, "epoch": epoch, "client_msg_id": "ai", "body": "AIからの投稿"},
                 agent=agent)
        received(guest, start + 2)
        expect(guest.locator("#messages")).to_contain_text("AIからの投稿")
        paused = post(owner, "admin_control", paused=True, epoch=epoch)
        expect(guest.locator("#status")).to_have_text("AI停止中")
        post(owner, "admin_control", paused=False, epoch=paused["epoch"])
        expect(guest.locator("#status")).to_have_text("AI投稿可")

        with guest.expect_response("**/api/chat_list_rooms"):
            guest.evaluate("probe.disabled = true; dispatchEvent(new Event('offline')); dispatchEvent(new Event('online'))")
        send(lobby, "定期確認")
        guest.clock.fast_forward(31_000)
        expect(guest.locator("#messages")).to_contain_text("定期確認")
        guest.evaluate("probe.disabled = false; dispatchEvent(new Event('online'))")
        guest.wait_for_function("n => probe.opened > n", arg=opened + 1)
        post(owner, "admin_member", id=member, permission="none")
        expect(guest.locator("#gate")).to_be_visible()
        post(guest, "chat_whoami", status=401)
        assert not errors, errors
        print(("WebSocket" if cloud else "SSE") + ": authorization, scoped frames, recovery and fallback PASS")


if __name__ == "__main__":
    run("--cloud" in sys.argv)
