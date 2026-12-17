#!/usr/bin/env python3
"""Passkey resume, renamed accounts and author-only receipts on one local hub."""
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import authenticate, device, post, signed_in, tap  # noqa: E402
from ui.passkey_fixture import chromium, close_sidebar, open_sidebar, setup_owner, sidebar_tap  # noqa: E402
from ui.read_receipts import background, viewer  # noqa: E402
from ui.user_profile import open_editor, save  # noqa: E402


def exercise(owner, guest, setup_token):
    def show(page):
        sidebar_tap(page, page.locator(".room-link").filter(has_text="紙の工房"))

    def receipt(seq):
        return owner.locator(f"#msg-{seq} .read-count")

    setup_owner(owner, e2e.origin, setup_token)
    room = post(owner, "chat_create_room", name="紙の工房", visibility="private", client_room_id="workshop")["id"]
    link = post(owner, "admin_invite", permission="write")
    guest.goto(e2e.origin + "/invite#" + link["token"])
    guest.fill("#join-name", "ミツ")
    authenticate(guest, "#passkey-join", "invite")
    code = guest.locator("#verification-number")
    expect(code).to_be_visible()
    member = post(owner, "admin_approve", id=link["id"], confirmation=code.text_content())["id"]
    post(owner, "admin_grant", room_id=room, id=member, permission="write")
    authenticate(guest, "#pending-login", "login")
    signed_in(guest, "member")

    owner.bring_to_front()
    show(owner)
    guest.bring_to_front()
    show(guest)
    guest.fill("#body", "よろしく")
    before = tap(guest, "#send", "chat_send")
    assert before["author"]["id"] == member
    open_editor(guest)
    saved = save(guest, "ミツの手帖", "note-room")
    assert saved == {"id": member, "display_name": "ミツの手帖", "handle": "note-room"}
    expect(owner.locator(f'#msg-{before["seq"]} .meta bdi')).to_have_text("@note-room")

    # Preserve the unsent text, never the profile form or visible chat. Lock
    # from inside the settings modal and then return into the same room.
    guest.tap("#open-settings-security")
    with guest.expect_response("**/api/session_lock") as locked:
        guest.select_option("#return-lock", "on")
    assert locked.value.status == 200
    expect(guest.locator("#return-lock")).to_be_enabled()
    open_sidebar(guest)
    close_sidebar(guest)
    guest.fill("#body", "続きは")
    sidebar_tap(guest, "#sidebar-manage")
    guest.tap("#edit-profile")
    guest.fill("#profile-name", "保存しない名前")
    background(guest, True)
    expect(guest.locator("#gate")).to_be_visible()
    expect(guest.locator("dialog[open]")).to_have_count(0)
    expect(guest.locator("#body")).to_have_value("")
    expect(guest.locator("#profile-name")).to_have_value("")
    expect(guest.locator("#messages")).to_be_empty()
    post(guest, "chat_whoami", status=401)

    owner.bring_to_front()
    # Resolve mention spelling to the original identity after profile change.
    owner.fill("#body", "@note-")
    owner.tap(f'#mention-options [data-id="{member}"]')
    owner.keyboard.insert_text("この件を確認")
    tagged = tap(owner, "#send", "chat_send")
    seq = tagged["seq"]
    assert tagged["mentions"] == [member] and tagged["mention_handles"] == {member: "note-room"}
    assert post(owner, "chat_seen", cache=viewer(owner), room_id=room, seqs=[seq]) == {"counts": {str(seq): 0}}
    expect(receipt(seq)).to_be_hidden()

    guest.bring_to_front()
    background(guest, False)
    expect(guest.locator("#gate")).to_be_visible()
    authenticate(guest, "#passkey-login", "login")
    signed_in(guest, "member")
    expect(guest.locator("#room-drawer")).to_be_hidden()
    expect(guest.locator("#body")).to_have_value("続きは")
    expect(guest.locator(f"#msg-{seq} .mention")).to_have_text("@note-room")
    expect(guest.locator(f"#msg-{seq} .read-count")).to_have_count(0)
    owner.bring_to_front()
    expect(receipt(seq)).to_have_text("既読 1")
    guest.bring_to_front()
    guest.tap(f"#msg-{seq} .more")
    tap(guest, f'#msg-{seq} .emoji[data-emoji="👍"]', "chat_react")
    expect(guest.locator(f"#msg-{seq} .reaction")).to_have_attribute("aria-pressed", "true")
    expect(owner.locator(f"#msg-{seq} .reaction")).to_have_attribute("aria-label", "👍 1人：ミツの手帖 (@note-room)")
    expect(receipt(seq)).to_have_text("既読 1")
    guest.locator("#body").press("End")
    guest.keyboard.insert_text("後で決めよう")
    after = tap(guest, "#send", "chat_send")
    assert after["author"]["id"] == member and after["author"]["handle"] == "note-room"
    assert after["body"] == "続きは後で決めよう"
    # Once removed, a reconnect cannot restore an old readable grant or a
    # remembered draft. The removed participant no longer counts as a reader.
    background(guest, True)
    expect(guest.locator("#gate")).to_be_visible()
    post(owner, "admin_grant", room_id=room, id=member, permission="none")
    guest.bring_to_front()
    background(guest, False)
    authenticate(guest, "#passkey-login", "login")
    expect(guest.locator('#app[data-role="member"]')).to_be_visible()
    expect(guest.locator("#rooms")).to_contain_text("テーブルがありません")
    expect(guest.locator("#messages")).to_be_empty()
    expect(guest.locator("#body")).to_have_value("")
    assert post(owner, "chat_seen", cache=viewer(owner), room_id=room, seqs=[seq]) == {"counts": {str(seq): 0}}
    owner.bring_to_front()
    expect(receipt(seq)).to_be_hidden()


if __name__ == "__main__":
    cloud = "--cloud" in sys.argv
    with e2e.server(cloud) as setup, sync_playwright() as pw, chromium(pw) as browser:
        errors = []
        exercise(device(browser, errors), device(browser, errors), setup)
        assert not errors, errors
    print("PASS: handle and mention stability, fresh passkey resume, scoped receipts, and revoke")
