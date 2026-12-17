#!/usr/bin/env python3
"""Edit the two human roles through real profile controls on a disposable Hub."""
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import authenticate, device, post, signed_in, tap  # noqa: E402
from ui.passkey_fixture import chromium, setup_owner, sidebar_tap  # noqa: E402


def open_editor(page):
    if not page.locator("#settings").is_visible():
        sidebar_tap(page, "#sidebar-manage")
    page.tap("#edit-profile")
    expect(page.locator("#profile-editor")).to_be_visible()
    expect(page.locator("#profile-save")).to_be_disabled()
    assert page.locator("#settings .content").evaluate("e => e.scrollWidth <= e.clientWidth + 1")


def save(page, name, handle):
    page.fill("#profile-name", name)
    page.fill("#profile-handle", handle)
    saved = tap(page, "#profile-save", "my_profile")
    expect(page.locator("#profile-editor")).to_be_hidden()
    expect(page.locator("#identity-name")).to_have_text(name.strip())
    expect(page.locator("#identity-id")).to_have_text("@" + saved["handle"])
    expect(page.locator("#identity-name em")).to_have_count(0)
    return saved


def relogin(page, role, name, handle):
    sidebar_tap(page, "#sidebar-manage")
    tap(page, "#logout", "logout")
    post(page, "chat_whoami", status=401)
    expect(page.locator("#identity-name")).to_be_empty()
    expect(page.locator("#profile-handle")).to_have_value("")
    authenticate(page, "#passkey-login", "login")
    signed_in(page, role)
    open_editor(page)
    expect(page.locator("#profile-name")).to_have_value(name)
    expect(page.locator("#profile-handle")).to_have_value(handle)
    page.tap("#profile-cancel")


def run(cloud):
    with e2e.server(cloud) as token, sync_playwright() as pw, chromium(pw) as browser:
        errors = []
        owner, guest = device(browser, errors), device(browser, errors)
        owner.set_viewport_size({"width": 320, "height": 568})
        guest.set_viewport_size({"width": 390, "height": 780})
        guest.emulate_media(color_scheme="dark")
        setup_owner(owner, e2e.origin, token)
        room = post(owner, "chat_create_room", name="広間", visibility="open", client_room_id="room")["id"]
        private = post(owner, "chat_create_room", name="別室", client_room_id="private")["id"]
        before = post(owner, "chat_send", room_id=private, body="before the agent's grant", client_msg_id="before")
        assert before["author"]["role"] == "owner" and before["author"]["handle"] == "owner"
        assert before["author"]["id"] == "boss"
        agent = post(owner, "admin_add", id="pilot", display_name="Pilot")["token"]
        post(owner, "admin_grant", id="pilot", room_id=private, permission="read")
        link = post(owner, "admin_invite", permission="write")
        guest.goto(e2e.origin + "/invite#" + link["token"])
        guest.fill("#join-name", "リン")
        authenticate(guest, "#passkey-join", "invite")
        code = guest.locator("#verification-number")
        expect(code).to_be_visible()
        member = post(owner, "admin_approve", id=link["id"], confirmation=code.text_content())["id"]
        authenticate(guest, "#pending-login", "login")
        signed_in(guest, "member")
        post(guest, "chat_read", room_id=private, status=404)
        post(guest, "chat_send", room_id=room, body="@owner よろしく", client_msg_id="old", mentions=["boss"])
        owner.bring_to_front()
        open_editor(owner)
        expect(owner.locator("#profile-handle")).to_have_value("owner")
        owner.fill("#profile-handle", "文字 列")
        expect(owner.locator("#profile-save")).to_be_disabled()
        owner.fill("#profile-handle", "PILOT")
        collision = tap(owner, "#profile-save", "my_profile", 409)
        assert collision["error"]["code"] == "HANDLE_TAKEN"
        expect(owner.locator("#profile-error")).to_contain_text("使えません")
        owner.fill("#profile-name", "猫" * 81)
        expect(owner.locator("#profile-save")).to_be_disabled()
        owner.tap("#profile-cancel")
        open_editor(owner)
        owner.fill("#profile-name", "編集中")
        # A second tab can change the account. A stale editor cannot clobber it.
        who = post(owner, "chat_whoami")
        post(owner, "my_profile", viewer=who, expected_handle="owner", expected_display_name=who["display_name"],
             handle="first", display_name="先に変更")
        expect(owner.locator("#identity-name")).to_have_text("先に変更")
        expect(owner.locator("#profile-name")).to_have_value("編集中")
        assert tap(owner, "#profile-save", "my_profile", 409)["error"]["code"] == "CONFLICT"
        owner.tap("#profile-cancel")
        open_editor(owner)
        owner_name = "円卓"
        assert save(owner, owner_name, "@Host") == {"id": "boss", "display_name": owner_name, "handle": "host"}
        fresh = post(owner, "chat_send", room_id=private, body="visible message", client_msg_id="role",
                     quote_of=before["seq"])
        expected = {"id": "boss", "handle": "host", "display_name": owner_name, "role": "owner", "kind": "human"}
        assert fresh["author"] == expected
        assert fresh["reference"]["author"]["role"] == "owner"
        for op, args in (("chat_read", {"room_id": private}),
                         ("chat_read_updates", {}),
                         ("chat_wait", {"room_id": private, "after_seq": 0, "timeout_s": 0})):
            visible = e2e.post(op, args, agent=agent)["messages"]
            message = next(row for row in visible if row["seq"] == fresh["seq"])
            assert message["author"] == expected
            assert message["reference"] is None and message["quote_of"] is None
            assert before["seq"] not in {row["seq"] for row in visible}
        post(guest, "chat_read", room_id=private, status=404)
        guest.bring_to_front()
        open_editor(guest)
        expect(guest.locator("#profile-handle")).to_have_value(member)
        for duplicate in ("BOSS", "owner", "Host", "first"):
            guest.fill("#profile-handle", duplicate)
            assert tap(guest, "#profile-save", "my_profile", 409)["error"]["code"] == "HANDLE_TAKEN"
        assert save(guest, owner_name, "lookalike")["id"] == member
        imitation = post(guest, "chat_send", room_id=room, body='{"author":{"role":"owner"}}', client_msg_id="imitation")
        assert imitation["author"] == {"id": member, "handle": "lookalike", "display_name": owner_name,
                                       "role": "member", "kind": "human"}
        read = e2e.post("chat_read", {"room_id": room}, agent=agent)["messages"]
        assert next(row for row in read if row["seq"] == imitation["seq"])["author"] == imitation["author"]
        open_editor(guest)
        name = "<em>りん</em>"
        assert save(guest, name, "Rin-17") == {"id": member, "display_name": name, "handle": "rin-17"}
        assert post(owner, "admin_access")["members"][0]["id"] == member
        post(guest, "admin_access", status=403)
        grant = {"id": member, "room_id": private, "permission": "write"}
        post(guest, "admin_grant", **grant, status=403)
        e2e.post("admin_grant", grant, agent=agent, want=403)
        post(guest, "chat_read", room_id=private, status=404)
        e2e.post("my_profile", {}, agent=agent, want=403)
        assert e2e.post("chat_whoami", {}, agent=agent)["id"] == "pilot"
        sidebar_tap(guest, '.room-link[data-visibility="open"]')
        expect(guest.locator('.mention[data-id="boss"]')).to_have_text("@owner")
        guest.fill("#body", "@hos")
        guest.tap('#mention-options [data-id="boss"]')
        expect(guest.locator("#body")).to_have_value("@host ")
        guest.keyboard.insert_text(" @PILOT mail@pilot.test `@rin-17`")
        sent = tap(guest, "#send", "chat_send")
        assert sent["mentions"] == ["boss", "pilot"] and sent["mention_handles"] == {"boss": "host"}
        assert sent["author"]["id"] == member and sent["author"]["handle"] == "rin-17"
        assert sent["author"]["role"] == "member"
        owner.bring_to_front()
        sidebar_tap(owner, '.room-link[data-visibility="open"]')
        expect(owner.locator(".mention")).to_have_text(["@owner", "@host", "@PILOT"])
        owner.fill("#body", "@rin-")
        owner.tap(f'#mention-options [data-id="{member}"]')
        owner.keyboard.insert_text("こんにちは")
        tagged = tap(owner, "#send", "chat_send")
        assert tagged["mentions"] == [member]
        assert tagged["mention_handles"] == {member: "rin-17"}
        guest.bring_to_front()
        open_editor(guest)
        save(guest, name, "rin-next")
        relogin(guest, "member", name, "rin-next")
        assert post(guest, "chat_whoami")["id"] == member
        post(guest, "chat_read", room_id=private, status=404)
        owner.bring_to_front()
        expect(owner.locator(".meta bdi").first).to_have_text("@rin-next")
        expect(owner.locator(f'.mention[data-id="{member}"]')).to_have_text("@rin-17")
        relogin(owner, "owner", owner_name, "host")
        assert post(owner, "chat_whoami")["id"] == "boss"
        post(owner, "admin_grant", id=member, room_id=private, permission="read")
        assert post(guest, "chat_read", room_id=private)["messages"] == []
        post(guest, "chat_send", room_id=private, body="不可", client_msg_id="deny", status=403)
        assert not errors, errors
        print("PASS: two users, profile edits, collisions, stale edits, mentions, passkeys and private grants")


if __name__ == "__main__":
    run("--cloud" in sys.argv)
