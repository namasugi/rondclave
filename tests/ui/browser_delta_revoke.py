#!/usr/bin/env python3
"""Real browser revocation while the payload WebSocket is open."""
import sys
from pathlib import Path
from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e
from ui.auth_access import device, post
from ui.browser_delta import enabled, room_id
from ui.passkey_fixture import chromium, setup_owner, sidebar_tap
from ui.room_participants import join


def run():
    with enabled(True) as token, sync_playwright() as pw, chromium(pw) as browser:
        errors = []
        owner, reader = device(browser, errors), device(browser, errors)
        e2e.use_session(setup_owner(owner, e2e.origin, token))
        room = room_id(owner, "Private scope changes", "browser-delta-revoke")
        member = join(owner,reader)
        post(owner, "admin_grant", room_id=room, id=member, permission="read")
        def send(body):
            return post(owner,"chat_send",room_id=room,body=body,client_msg_id=body)["seq"]
        baseline=send("exact scope cached before revoke")
        visible = reader.locator(f'#msg-{baseline} .text')
        tile = reader.locator(f'.room-tile[data-room-id="{room}"] button.room-link')
        sidebar_tap(reader, f'.room-tile[data-room-id="{room}"] button.room-link')
        expect(visible).to_have_text("exact scope cached before revoke")
        post(owner,"admin_grant",room_id=room,id=member,permission="none")
        expect(visible).to_have_count(0)
        expect(tile).to_have_count(0)
        post(owner,"admin_grant",room_id=room,id=member,permission="read")
        next_seq=send("scope newly granted")
        expect(tile).to_have_count(1,timeout=15000)
        sidebar_tap(reader,f'.room-tile[data-room-id="{room}"] button.room-link')
        expect(reader.locator(f'#msg-{next_seq} .text')).to_have_text("scope newly granted")
        expect(visible).to_have_count(0)
        assert not errors,errors
    print("PASS Workerd Chrome exact active revocation purges old room and same-ID regrant does not revive old history",flush=True)


if __name__=="__main__":
    run()
