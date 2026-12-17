#!/usr/bin/env python3
"""Multi-user acceptance on a disposable localhost hub, never a deployed URL.

After cargo build --locked: python3 tests/ui/auth_access.py [--cloud]
Requires Chromium with Playwright's virtual authenticator support. --cloud
uses local Wrangler over HTTPS. No saved profiles, passkeys or chat data.
"""

from contextlib import closing
import json
from pathlib import Path
import re
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.passkey_fixture import (  # noqa: E402
    add_authenticator, approve_participant_change, chromium, close_sidebar, manage_people, open_sidebar,
    participant_page, sidebar_tap,
)


def device(browser, errors):
    context = browser.new_context(
        viewport={"width": 360, "height": 720}, is_mobile=True, has_touch=True,
        locale="ja-JP", ignore_https_errors=e2e.origin.startswith("https://"),
    )
    return tab(context, errors)


def tab(context, errors):
    page = context.new_page()
    page.set_default_timeout(9000)
    page.on("pageerror", lambda error: errors.append(error.name))
    page.on("dialog", lambda dialog: dialog.accept())
    add_authenticator(page)
    return page


def post(page, operation, *, status=200, **data):
    # Reuse this browser's cookie jar, not a fixture-wide owner session.
    path = "/auth/begin" if operation == "begin" else "/api/" + operation
    if e2e.origin.startswith("https://"):
        # Wrangler may close an idle TLS socket kept by Playwright's API client.
        # Use a fresh loopback connection for each probe; never retry a write.
        cookies = page.context.cookies(e2e.origin)
        headers = {
            "Origin": e2e.origin, "Content-Type": "application/json", "Connection": "close",
            "Cookie": "; ".join(c["name"] + "=" + c["value"] for c in cookies),
        }
        with closing(e2e.fixture_connection(timeout=12)) as conn:
            conn.request("POST", path, json.dumps(data), headers)
            reply = conn.getresponse()
            assert reply.status == status, (operation, reply.status)
            return json.loads(reply.read())
    result = page.request.post(e2e.origin + path, headers={"Origin": e2e.origin}, data=data)
    assert result.status == status, (operation, result.status)
    return result.json()


def tap(page, selector, operation, status=200, *, sidebar=False, participant_confirm=False):
    if sidebar:
        open_sidebar(page)
    with page.expect_response(e2e.origin + "/api/" + operation) as event:
        page.locator(selector).tap()
        if participant_confirm:
            approve_participant_change(page)
    assert event.value.status == status, (operation, event.value.status)
    return event.value.json()


def fits(page):
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")


def authenticate(page, selector, mode, status=200):
    with page.expect_response("**/auth/begin") as start, page.expect_response("**/auth/finish") as finish:
        page.locator(selector).tap()
    assert start.value.status == 200, (mode, start.value.status)
    options = start.value.json()["options"]
    if mode == "login":
        assert options["rpId"] == "localhost" and options["userVerification"] == "required"
        assert not options.get("allowCredentials")
    else:
        assert options["rp"]["id"] == "localhost"
        selection = options["authenticatorSelection"]
        assert selection["residentKey"] == selection["userVerification"] == "required"
    assert finish.value.status == status, (mode, finish.value.status)
    assert "session" not in finish.value.json()


def signed_in(page, role):
    expect(page.locator(f'#app[data-role="{role}"]')).to_be_visible()
    expect(page.locator("#rooms")).not_to_be_empty()
    fits(page)


def save_recovery(page):
    field = page.locator("#recovery-code")
    expect(field).to_be_visible()
    value = field.input_value()
    assert value
    fits(page)
    page.tap("#recovery-saved")
    signed_in(page, "owner")
    assert not field.input_value()
    return value


def enroll_owner(owner, token):
    owner.goto(e2e.origin + "/setup#" + token)
    assert owner.url == e2e.origin + "/ui"
    fits(owner)
    post(owner, "chat_list_rooms", status=401)
    owner.fill("#setup-name", "オーナー")
    authenticate(owner, "#passkey-setup", "setup")
    recovery = save_recovery(owner)
    keys = post(owner, "my_passkeys")
    assert len(keys) == 1
    post(owner, "remove_passkey", status=409, id=keys[0]["id"])
    sidebar_tap(owner, '[data-open="settings"]')
    tap(owner, "#logout", "logout")
    post(owner, "chat_whoami", status=401)
    post(owner, "begin", mode="setup", token=token, status=401)
    authenticate(owner, "#passkey-login", "login")
    signed_in(owner, "owner")
    return recovery


def rotate_passkey(owner, errors):
    # Another authenticator in the same signed-in browser, not a copied key.
    alternate = tab(owner.context, errors)
    alternate.goto(e2e.origin + "/ui")
    signed_in(alternate, "owner")
    sidebar_tap(alternate, '[data-open="settings"]')
    alternate.tap("#open-settings-security")
    expect(alternate.locator(".key-row")).to_have_count(1)
    authenticate(alternate, "#passkey-add", "add")
    expect(alternate.locator(".key-row")).to_have_count(2)
    keys = post(alternate, "my_passkeys")
    current = [key["id"] for key in keys if key["current"]]
    assert len(current) == 1
    post(alternate, "remove_passkey", status=409, id=current[0])
    expect(alternate.locator(".remove-passkey")).to_have_count(1)
    tap(alternate, ".remove-passkey", "remove_passkey")
    expect(alternate.locator(".key-row")).to_have_count(1)
    alternate.tap("#manage-back")
    tap(alternate, "#logout", "logout")
    expect(owner.locator("#gate")).to_be_visible()
    authenticate(owner, "#passkey-login", "login", status=401)
    owner.close()
    authenticate(alternate, "#passkey-login", "login")
    signed_in(alternate, "owner")
    return alternate


def create_room(owner, name, visibility):
    sidebar_tap(owner, "#add-room")
    owner.fill("#room-name", name)
    expect(owner.locator("#room-visibility")).to_have_value("private")
    owner.select_option("#room-visibility", visibility)
    room = tap(owner, "#submit-room", "chat_create_room")
    assert room["visibility"] == visibility and room["can_write"]
    expect(owner.locator("#body")).to_be_visible()
    expect(owner.locator("#room-drawer")).to_be_hidden()
    sidebar_tap(owner, "#home")
    return room["id"]


def invite(owner, guest, declined, lobby):
    # Only advance the browser's clock. The hub's expiry and WebAuthn checks
    # use its own clock, and all requests hit the disposable local server.
    owner.clock.install()
    owner.reload()
    signed_in(owner, "owner")
    badge = owner.locator("#pending-count")
    open_sidebar(owner)
    expect(owner.locator("#bell")).to_be_visible()
    expect(badge).to_be_hidden()
    manage_people(owner)
    owner.tap("#people-invite-open")
    expect(owner.locator("#invite-permission")).to_have_value("read")
    canceled = tap(owner, "#invite-create", "admin_invite")
    tap(owner, ".cancel-invite", "admin_cancel_invite", participant_confirm=True)
    expect(owner.locator("#invite-issued")).to_be_hidden()
    post(guest, "begin", mode="invite", display_name="参加者", token=canceled["token"], status=401)
    issued = tap(owner, "#invite-create", "admin_invite")
    url = owner.locator("#invite-url")
    expect(url).to_be_visible()
    link = url.input_value()
    assert link == e2e.origin + "/invite#" + issued["token"]
    owner.tap("#dismiss-invite")
    assert not url.input_value()
    other = tap(owner, "#invite-create", "admin_invite")
    expect(url).to_be_visible()
    second_link = url.input_value()
    assert second_link == e2e.origin + "/invite#" + other["token"]
    owner.tap("#dismiss-invite")
    expect(owner.locator(".cancel-invite")).to_have_count(2)
    expect(badge).to_be_hidden()
    sidebar_tap(owner, "#home")
    expect(owner.locator("#agents")).to_be_hidden()
    details = []
    owner.on("request", lambda r: details.append(r.post_data_json) if r.url.endswith("/api/admin_access") else None)
    guest.goto(link)
    assert guest.url == e2e.origin + "/ui"
    fits(guest)
    guest.fill("#join-name", "参加者")
    authenticate(guest, "#passkey-join", "invite")
    number = guest.locator("#verification-number")
    expect(number).to_be_visible()
    code = number.text_content()
    assert re.fullmatch(r"[0-9]{6}", code)
    post(guest, "chat_list_rooms", status=401)
    post(guest, "begin", mode="invite", display_name="参加者", token=issued["token"], status=401)
    authenticate(guest, "#pending-login", "login", status=401)
    expect(guest.locator("#app")).to_be_hidden()
    owner.bring_to_front()
    with owner.expect_response("**/api/chat_whoami"):
        owner.clock.fast_forward(31_000)
    expect(badge).to_have_text("1")
    assert not details
    open_sidebar(owner)
    expect(owner.locator("#bell")).to_have_accessible_name("お知らせ・参加申請1件")
    expect(owner.locator(".approval-number")).to_have_count(0)
    inbox = tap(owner, "#bell", "admin_access", sidebar=True)
    assert details[-1] == {"pending_only": True}
    assert list(inbox) == ["invites"] and len(inbox["invites"]) == 1
    assert inbox["invites"][0]["id"] == issued["id"] and "confirmation" not in inbox["invites"][0]
    expect(owner.locator("#notifications")).to_be_visible()
    expect(owner.locator("#pending-invites")).to_contain_text("参加者")
    expect(owner.locator(".approval-number")).to_have_value("")
    owner.fill(".approval-number", code[:3])
    declined.goto(second_link)
    declined.fill("#join-name", "別の申請")
    authenticate(declined, "#passkey-join", "invite")
    owner.bring_to_front()
    tap(owner, "#refresh-inbox", "admin_access")
    expect(badge).to_have_text("2")
    expect(owner.locator(".approval-number").first).to_have_value(code[:3])
    owner.set_viewport_size({"width": 320, "height": 570})
    owner.emulate_media(color_scheme="dark")
    fits(owner)
    assert owner.locator("#sidebar").evaluate("""panel => {
        const bounds = panel.getBoundingClientRect();
        return ['#home', '#bell', '#control'].every(id => {
            const r = panel.querySelector(id).getBoundingClientRect();
            return r.width >= 44 && r.height >= 44 && r.left >= bounds.left &&
                r.right <= bounds.right + 1;
        });
    }""")
    rejected = owner.locator("#pending-invites article").filter(has_text="別の申請")
    with owner.expect_response("**/api/admin_cancel_invite") as result:
        rejected.locator(".reject-member").tap()
    assert result.value.status == 200 and result.value.request.post_data_json["status"] == "pending"
    expect(rejected).to_have_count(0)
    expect(badge).to_have_text("1")
    expect(owner.locator(".approval-number")).to_have_value(code[:3])
    authenticate(declined, "#pending-login", "login", status=401)
    owner.reload()
    signed_in(owner, "owner")
    expect(badge).to_have_text("1")
    sidebar_tap(owner, "#sidebar-manage")
    tap(owner, "#manage-people", "admin_access")
    owner.tap("#people-invite-open")
    expect(owner.locator("#review-invites")).to_be_visible()
    expect(owner.locator("#agents .approve-member, #agents .reject-member, #agents .cancel-invite")).to_have_count(0)
    tap(owner, "#review-invites", "admin_access")
    expect(owner.locator(".approval-number")).to_have_value("")
    pending = post(owner, "admin_access")
    assert not pending["members"] and pending["invites"][0]["status"] == "pending"
    assert "confirmation" not in pending["invites"][0]
    mismatch = f"{(int(code) + 1) % 1000000:06}"
    owner.fill(".approval-number", mismatch)
    tap(owner, ".approve-member", "admin_approve", status=400)
    expect(owner.locator("#alert")).to_contain_text("番号が一致しません")
    expect(badge).to_have_text("1")
    expect(owner.locator(".approve-member")).to_be_enabled()
    assert not post(owner, "admin_access")["members"]
    # The history boundary is approval time, NOT link issue or registration time.
    post(owner, "chat_send", room_id=lobby, body="承認前", client_msg_id="pending")
    owner.set_viewport_size({"width": 360, "height": 720})
    owner.emulate_media(color_scheme="light")
    owner.fill(".approval-number", code)
    member = tap(owner, ".approve-member", "admin_approve")
    assert member["permission"] == "read"
    expect(owner.locator(".approval-number")).to_have_count(0)
    expect(owner.locator("#inbox-status")).to_have_text("参加申請はありません。")
    expect(badge).to_be_hidden()
    owner.tap("#close-inbox")
    expect(owner.locator("#notifications")).to_be_hidden()
    expect(owner.locator("#bell")).to_have_attribute("aria-label", "お知らせ")
    expect(owner.locator("#close-manage")).to_be_focused()
    expect(owner.locator("#review-invites")).to_be_hidden()
    owner.tap("#manage-back")
    expect(owner.locator(f'#members button[data-person-id="{member["id"]}"]')).to_be_visible()
    authenticate(guest, "#pending-login", "login")
    signed_in(guest, "member")
    assert post(guest, "chat_whoami")["id"] == member["id"]
    assert not number.text_content()
    return member["id"]


def grant(owner, room, person, permission):
    participant_page(owner, person, "permissions")
    expect(owner.locator("#grant-person")).to_have_value(person)
    owner.select_option("#grant-room", room)
    owner.select_option("#grant-permission", permission)
    fits(owner)
    with owner.expect_response("**/api/admin_access"):
        tap(owner, "#save-grant", "admin_grant", participant_confirm=True)
    expect(owner.locator("#save-grant")).to_be_disabled()


def history(owner, guest, lobby, private, old):
    # Even metadata and references must use the same visibility window.
    open_sidebar(guest)
    for selector in ("#control", "#room-invite", "#bell", "#pending-count", "#notifications", "#manage-people"):
        expect(guest.locator(selector)).to_be_hidden()
    assert "pending_count" not in post(guest, "chat_whoami")
    post(guest, "admin_access", pending_only=True, status=403)
    for op in ("admin_access", "admin_export", "admin_control", "admin_add", "admin_invite", "admin_grant",
               "admin_approve", "admin_cancel_invite"):
        post(guest, op, status=403)
    rooms = post(guest, "chat_list_rooms")
    assert [room["id"] for room in rooms] == [lobby]
    assert not rooms[0]["can_write"] and rooms[0]["last_seq"] == rooms[0]["unread"] == 0
    post(guest, "chat_read", room_id=private, status=404)
    post(guest, "chat_participants", room_id=private, status=404)
    post(guest, "chat_wait", room_id=private, after_seq=0, timeout_s=0, status=404)
    post(guest, "chat_reactions", seqs=[old["seq"]], status=404)
    for variant in ("original", "thumbnail"):
        post(guest, "chat_attachment", id=old["attachments"][0]["id"], variant=variant, status=404)
    post(owner, "chat_send", room_id=private, body="非公開の記録", client_msg_id="private")
    quote = post(owner, "chat_send", room_id=lobby, body="共有する記録", client_msg_id="after",
                 quote_of=old["seq"])
    assert quote["reference"]["body"] == old["body"]
    for op, args in [("chat_read", {"room_id": lobby}),
                     ("chat_read_updates", {"since_seq": 0}),
                     ("chat_wait", {"after_seq": 0, "timeout_s": 0}),
                     ("chat_search", {"query": "記録"})]:
        messages = post(guest, op, **args)["messages"]
        assert [m["seq"] for m in messages] == [quote["seq"]], op
        assert messages[0]["reference"] is None and messages[0]["quote_of"] is None
    post(guest, "chat_react", seq=quote["seq"], emoji="👍", active=True, status=403)
    post(guest, "chat_send", room_id=lobby, body="閲覧のみ", client_msg_id="denied", status=403)
    expect(guest.locator(".room-link")).to_have_count(1)
    sidebar_tap(guest, ".room-link")
    expect(guest.locator("#messages article")).to_have_count(1)
    expect(guest.locator("#messages")).to_contain_text(quote["body"])
    expect(guest.locator("#messages .quote")).to_have_count(0)
    expect(guest.locator("#read-only")).to_be_visible()
    expect(guest.locator("#composer")).to_be_hidden()
    fits(guest)


def member_rooms(owner, guest, member, lobby, token):
    # A read-only default applies to others' open rooms, not new rooms of one's own.
    sidebar_tap(guest, "#home")
    participant_page(owner, member, "permissions")
    owner.select_option(".member-permission", "read")
    tap(owner, ".save-member", "admin_member", participant_confirm=True)
    tap(guest, "#refresh", "chat_list_rooms", sidebar=True)
    close_sidebar(guest)
    assert post(guest, "chat_whoami")["permission"] == "read"
    for visibility, title in (("open", "共同作業"), ("private", "個人メモ")):
        sidebar_tap(guest, "#add-room")
        expect(guest.locator("#room-visibility")).to_have_value("private")
        guest.fill("#room-name", title)
        if visibility == "open":
            guest.select_option("#room-visibility", "open")
        fits(guest)
        created = tap(guest, "#submit-room", "chat_create_room")
        assert created["visibility"] == visibility and created["created_by"] == member
        assert created["can_write"]
        room = created["id"]
        expect(guest.locator("#room-drawer")).to_be_hidden()
        guest.fill("#body", title)
        message = tap(guest, "#send", "chat_send")
        assert message["author"]["id"] == member and message["room_id"] == room
        expect(guest.locator("#room-invite")).to_be_hidden()
        assert post(owner, "chat_read", room_id=room)["messages"][0]["body"] == title
        ai_rooms = e2e.post("chat_list_rooms", agent=token)
        assert (room in [r["id"] for r in ai_rooms]) == (visibility == "open")
        post(guest, "admin_grant", room_id=room, id="qa-ai", permission="write", status=403)
        sidebar_tap(guest, "#home")
    post(guest, "chat_send", room_id=lobby, body="既定の権限", client_msg_id="still-read-only", status=403)
    assert not next(r for r in post(guest, "chat_list_rooms") if r["id"] == lobby)["can_write"]
    post(owner, "admin_grant", room_id=room, id=member, permission="read")
    post(guest, "chat_send", room_id=room, body="権限変更後", client_msg_id="override", status=403)


def exercise(owner, guest, lobby, private, member, token):
    # A membership change and a room-specific exception are independent.
    open_sidebar(guest)
    participant_page(owner, member, "permissions")
    owner.select_option(".member-permission", "write")
    tap(owner, ".save-member", "admin_member", participant_confirm=True)
    # The role update creates a fresh visibility generation. Close over old
    # window state before reopening the same room with the new permissions.
    expect(guest.locator("#room-drawer")).to_be_hidden()
    expect(guest.locator("#body")).to_be_visible()
    guest.fill("#body", "参加後の書き込み")
    sent = tap(guest, "#send", "chat_send")
    assert sent["author"]["id"] == member
    expect(guest.locator("#msg-" + str(sent["seq"]))).to_be_visible()
    sidebar_tap(guest, "#home")
    grant(owner, private, member, "read")
    assert not post(guest, "chat_read", room_id=private)["messages"]
    assert [r["id"] for r in e2e.post("chat_list_rooms", agent=token)] == [lobby]
    e2e.post("chat_read", {"room_id": private}, agent=token, want=404)
    allowed = post(owner, "chat_send", room_id=private, body="招待後", client_msg_id="granted",
                   attachments=[e2e.thumbnail_upload(8192, 4096)])
    image = allowed["attachments"][0]["id"]
    assert post(guest, "chat_attachment", id=image, variant="thumbnail")["previewable"]
    sidebar_tap(guest, "#refresh")
    sidebar_tap(guest, '.room-link[data-visibility="private"]')
    expect(guest.locator("#messages article")).to_have_count(1)
    expect(guest.locator("#read-only")).to_be_visible()
    grant(owner, private, "qa-ai", "read")
    assert not e2e.post("chat_read", {"room_id": private}, agent=token)["messages"]
    grant(owner, private, member, "write")
    expect(guest.locator("#body")).to_be_visible()
    guest.fill("#body", "参加者とAIの記録")
    sent = tap(guest, "#send", "chat_send")
    assert [m["seq"] for m in e2e.post("chat_read", {"room_id": private}, agent=token)["messages"]] == [sent["seq"]]
    epoch = e2e.post("chat_whoami", agent=token)["epoch"]
    reply = {"epoch": epoch, "room_id": private, "client_msg_id": "agent", "body": "AIから返信"}
    e2e.post("chat_send", reply, agent=token, want=403)
    grant(owner, private, "qa-ai", "write")
    assert e2e.post("chat_send", reply, agent=token)["author"]["id"] == "qa-ai"
    guest.fill("#body", "非公開の下書き")
    grant(owner, private, member, "none")
    expect(guest.locator("#welcome")).to_be_visible()
    expect(guest.locator(".room-link")).to_have_count(1)
    expect(guest.locator("#messages article")).to_have_count(0)
    expect(guest.locator("#body")).to_have_value("")
    post(guest, "chat_read", room_id=private, status=404)
    post(guest, "chat_attachment", id=image, variant="thumbnail", status=404)
    post(owner, "chat_send", room_id=private, body="退出中", client_msg_id="absent")
    grant(owner, private, member, "read")
    assert not post(guest, "chat_read", room_id=private)["messages"]
    # Revocation and re-entry can both happen between UI refreshes. The room
    # ID stays the same, but neither old messages nor drafts may reappear.
    post(owner, "chat_send", room_id=private, body="再参加後", client_msg_id="second")
    sidebar_tap(guest, "#refresh")
    sidebar_tap(guest, '.room-link[data-visibility="private"]')
    expect(guest.locator("#messages")).to_contain_text("再参加後")
    # Ensure both changes actually fall between snapshots. A live hint in
    # the middle correctly exits the room and tests a different sequence.
    guest.context.set_offline(True)
    grant(owner, private, member, "none")
    grant(owner, private, member, "read")
    post(owner, "chat_send", room_id=private, body="新しい参加期間", client_msg_id="third")
    guest.context.set_offline(False)
    expect(guest.locator("#messages")).to_contain_text("新しい参加期間")
    expect(guest.locator("#messages article")).to_have_count(1)
    grant(owner, private, "qa-ai", "none")
    e2e.post("chat_read", {"room_id": private}, agent=token, want=404)
    member_rooms(owner, guest, member, lobby, token)

    # A matching account and room ID are not enough to restore a suspended
    # draft after revocation and another write grant during the app switch.
    post(owner, "admin_grant", room_id=private, id=member, permission="write")
    tap(guest, "#refresh", "chat_list_rooms", sidebar=True)
    private_link = f'#rooms [data-room-id="{private}"] .room-link'
    sidebar_tap(guest, private_link)
    expect(guest.locator("#messages")).to_contain_text("新しい参加期間")
    sidebar_tap(guest, "#sidebar-manage")
    guest.tap("#open-settings-security")
    with guest.expect_response("**/api/session_lock") as locked:
        guest.select_option("#return-lock", "on")
    assert locked.value.status == 200
    expect(guest.locator("#return-lock")).to_be_enabled()
    open_sidebar(guest)
    close_sidebar(guest)
    guest.fill("#body", "権限変更前の下書き")
    guest.evaluate("""() => {
        Object.defineProperty(document, 'hidden', {configurable:true, value:true});
        document.dispatchEvent(new Event('visibilitychange'));
    }""")
    expect(guest.locator("#gate")).to_be_visible()
    expect(guest.locator("#body")).to_have_value("")
    post(owner, "admin_grant", room_id=private, id=member, permission="none")
    post(owner, "admin_grant", room_id=private, id=member, permission="write")
    post(owner, "chat_send", room_id=private, body="再認証後", client_msg_id="fourth")
    guest.evaluate("""() => {
        delete document.hidden;
        document.dispatchEvent(new Event('visibilitychange'));
    }""")
    authenticate(guest, "#passkey-login", "login")
    signed_in(guest, "member")
    sidebar_tap(guest, private_link)
    expect(guest.locator("#messages")).to_contain_text("再認証後")
    expect(guest.locator("#messages article")).to_have_count(1)
    expect(guest.locator("#body")).to_have_value("")
    open_sidebar(guest)
    participant_page(owner, member)
    tap(owner, ".revoke-member", "admin_member", participant_confirm=True)
    if guest.locator("#refresh").is_visible():
        guest.tap("#refresh")
    expect(guest.locator("#gate")).to_be_visible()
    post(guest, "chat_list_rooms", status=401)
    authenticate(guest, "#passkey-login", "login", status=401)


def recover(owner, replacement, recovery):
    replacement.goto(e2e.origin + "/ui")
    replacement.tap("#use-recovery")
    replacement.fill("#recovery-input", recovery)
    authenticate(replacement, "#passkey-recover", "recover")
    assert save_recovery(replacement) != recovery
    post(owner, "chat_whoami", status=401)
    # A live update may lock the old session at any point after recovery.
    # Exercise the ordinary periodic check instead of racing to tap Refresh
    # before that update hides the former owner's controls.
    owner.bring_to_front()
    owner.clock.fast_forward(31_000)
    expect(owner.locator("#gate")).to_be_visible()
    post(owner, "begin", mode="recover", token=recovery, status=401)
    authenticate(owner, "#passkey-login", "login", status=401)
    assert len(post(replacement, "chat_list_rooms")) == 4
    assert len(post(replacement, "my_passkeys")) == 1


def run(cloud):
    errors = []
    with e2e.server(cloud) as token, sync_playwright() as pw, chromium(pw) as browser:
        owner = device(browser, errors)
        guest = device(browser, errors)
        recovery = enroll_owner(owner, token)
        owner = rotate_passkey(owner, errors)
        private = create_room(owner, "個別", "private")
        lobby = create_room(owner, "談話室", "open")
        agent = post(owner, "admin_add", id="qa-ai", display_name="テストAI")["token"]
        old = post(owner, "chat_send", room_id=lobby, body="参加前の記録", client_msg_id="before",
                   attachments=[e2e.thumbnail_upload(8192, 4096)])
        assert "pending_count" not in e2e.post("chat_whoami", agent=agent)
        member = invite(owner, guest, device(browser, errors), lobby)
        history(owner, guest, lobby, private, old)
        exercise(owner, guest, lobby, private, member, agent)
        export = str(post(owner, "admin_export"))
        assert not any(secret in export for secret in (agent, token, recovery))
        # Leave the completed owner task before revoking this session below.
        # A passive poll can lock it while the new device is recovering.
        owner.tap("#close-manage")
        expect(owner.locator("#management")).to_be_hidden()
        recover(owner, device(browser, errors), recovery)
        assert not errors, errors
        print(("workerd" if cloud else "native") + ": passkeys and room access PASS · Chromium", browser.version)


if __name__ == "__main__":
    run("--cloud" in sys.argv)
