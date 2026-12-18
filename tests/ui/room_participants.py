#!/usr/bin/env python3
"""Room-specific membership in an empty room and across access changes."""
from contextlib import ExitStack
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.auth_access import authenticate, device, post, signed_in  # noqa: E402
from ui.passkey_fixture import chromium, setup_owner, sidebar_tap  # noqa: E402


def join(owner, reader):
    invite = post(owner, "admin_invite", permission="read")
    reader.goto(e2e.origin + "/invite#" + invite["token"])
    reader.fill("#join-name", "参加者")
    authenticate(reader, "#passkey-join", "invite")
    number = reader.locator("#verification-number")
    expect(number).to_be_visible()
    result = post(owner, "admin_approve", id=invite["id"], confirmation=number.text_content())
    authenticate(reader, "#pending-login", "login")
    signed_in(reader, "member")
    return result["id"]


def run(cloud, webkit):
    with e2e.server(cloud) as token, sync_playwright() as pw, ExitStack() as stack:
        browser = stack.enter_context(chromium(pw))
        errors = []
        owner, reader = device(browser, errors), device(browser, errors)
        setup_owner(owner, e2e.origin, token)
        if not cloud:
            post(owner, "admin_revoke", id="bot")  # Native test fixture account.
        lobby = post(owner, "chat_create_room", name="広間", visibility="open", client_room_id="open")["id"]
        room = post(owner, "chat_create_room", name="別室", client_room_id="private")["id"]
        silent = post(owner, "admin_add", id="silent", display_name="灯台", kind="muse", agent_type="claude_duet")["token"]
        post(owner, "admin_add", id="outside", display_name="別のAI")
        post(owner, "admin_add", id="former", display_name="停止済み")
        post(owner, "admin_grant", room_id=room, id="silent", permission="read")
        post(owner, "admin_grant", room_id=room, id="former", permission="write")
        post(owner, "admin_revoke", id="former")
        post(owner, "admin_grant", room_id=lobby, id="outside", permission="none")
        member = join(owner, reader)
        post(reader, "chat_participants", room_id=room, status=404)
        post(owner, "admin_grant", room_id=room, id=member, permission="read")
        people = post(reader, "chat_participants", room_id=room)
        assert {p["id"] for p in people} == {"boss", member, "silent"}
        profile_fields = {"id", "handle", "display_name", "role", "kind", "avatar_version"}
        for p in people:
            if p["id"] == "silent":
                assert set(p) == profile_fields | {"agent_type"}
                assert p["agent_type"] == "claude_duet" and p["kind"] == "muse"
            else:
                assert set(p) == profile_fields
        assert e2e.post("chat_participants", {"room_id": room}, agent=silent) == people
        if webkit:
            # Both cookie jars came from the Hub's real passkey/approval flow.
            # Playwright only exposes a virtual authenticator on Chromium.
            web = stack.enter_context(pw.webkit.launch())

            def replay(source):
                page = web.new_page(viewport={"width": 360, "height": 720}, is_mobile=True,
                                    has_touch=True, locale="ja-JP", ignore_https_errors=cloud)
                page.set_default_timeout(9000)
                page.on("pageerror", lambda error: errors.append(error.name))
                page.on("dialog", lambda dialog: dialog.accept())
                page.context.add_cookies(source.context.cookies(e2e.origin))
                page.goto(e2e.origin + "/ui")
                source.context.close()
                return page

            owner, reader = replay(owner), replay(reader)
            signed_in(owner, "owner")
            signed_in(reader, "member")

        reader.set_viewport_size({"width": 320, "height": 568})
        reader.emulate_media(color_scheme="dark")
        sidebar_tap(reader, '.room-link[data-visibility="private"]')
        expect(reader.locator("#read-only")).to_be_visible()
        reader.tap("#peek-mobile")
        panel = reader.locator("#room-info")
        roster = panel.locator("#room-participants")
        expect(panel.locator("#room-invite")).to_be_hidden()
        expect(roster.locator(".seat-permission")).to_have_count(0)
        expect(panel.locator("#room-invitation")).to_be_hidden()
        post(reader, "admin_access", room_id=room, status=403)
        post(reader, "admin_grant", room_id=room, id=member, permission="write", status=403)
        expect(panel.locator("#speaker-history")).to_be_hidden()
        expect(panel.locator("#participant-count")).to_have_text("2人・AI 1体")
        expect(roster.locator(".participant-role")).to_have_text(["オーナー", "メンバー", "AI"])
        expect(roster.locator('[data-role="member"] bdi')).to_have_text("@" + member)
        expect(roster.locator('[data-role="agent"] strong')).to_have_text("灯台")
        badge = roster.locator('.people-agent-type')
        expect(badge).to_have_count(1)
        expect(badge).to_have_text("Claude Duet")
        expect(badge.locator("use")).to_have_attribute("href", "#agent-type-claude_duet")
        assert panel.evaluate("p => p.scrollWidth <= p.clientWidth + 1")

        # A shared reader need not get a socket hint for someone else's grant.
        # Reopening must fetch current membership, not reuse a recent mention list.
        reader.tap("#close-info")
        post(owner, "admin_grant", room_id=room, id="silent", permission="none")
        e2e.post("chat_participants", {"room_id": room}, agent=silent, want=404)
        reader.tap("#peek-mobile")
        expect(panel.locator("#participant-count")).to_have_text("2人")
        expect(roster.locator("li")).to_have_count(2)
        reader.tap("#close-info")
        reader.route("**/api/chat_participants", lambda route: route.abort(), times=1)
        reader.tap("#peek-mobile")
        expect(roster).to_be_empty()
        reader.tap("#participant-status button")
        expect(roster.locator("li")).to_have_count(2)
        post(owner, "admin_grant", room_id=room, id=member, permission="none")
        expect(panel).to_be_hidden()
        expect(roster).to_be_empty()
        expect(panel.locator("#context-name")).to_be_empty()
        expect(panel.locator("#context-visibility")).to_be_empty()
        expect(panel.locator("#room-invite")).to_be_hidden()
        post(reader, "chat_participants", room_id=room, status=404)

        # The wide room page shows everyone, not only the first 16 mention
        # matches. A slow answer for the lobby cannot replace the private list.
        for i in range(16):
            post(owner, "admin_add", id=f"reader-{i}", display_name="長い名前の参加者" * 4)
        owner.bring_to_front()
        owner.set_viewport_size({"width": 1260, "height": 840})
        sidebar_tap(owner, '.room-link[data-visibility="open"]')
        owner.tap("#peek-mobile")
        listing = owner.locator("#room-participants")
        expect(listing.locator("li")).to_have_count(19)
        expect(listing).not_to_contain_text("別のAI")
        expect(listing).not_to_contain_text("停止済み")
        assert owner.locator("#room-info").evaluate("p => p.scrollWidth <= p.clientWidth + 1")
        owner.set_viewport_size({"width": 320, "height": 568})
        expect(owner.locator("#room-info")).to_be_visible()
        expect(listing.locator("li")).to_have_count(19)
        # Rotated monograms create stacking contexts. They must scroll behind
        # the sticky header, never across its heading or close control.
        assert owner.locator("#room-info").evaluate("""async panel => {
            // Measure after the two faces settle.
            await Promise.all(panel.getAnimations().map(a => a.finished.catch(() => {})));
            const head = panel.querySelector('#info-header');
            const avatar = panel.querySelector('#room-participants .avatar');
            panel.scrollTop = avatar.getBoundingClientRect().top - head.getBoundingClientRect().top - 8;
            await new Promise(requestAnimationFrame);
            const rect = avatar.getBoundingClientRect();
            return head.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
        }""")
        owner.tap("#close-info")
        expect(owner.locator("#room-info")).to_be_hidden()
        owner.set_viewport_size({"width": 1260, "height": 840})
        owner.tap("#peek-mobile")
        expect(listing.locator("li")).to_have_count(19)
        owner.wait_for_load_state("networkidle")
        gate = owner.evaluate_handle("""() => {
            const fetch = window.fetch, gate = {};
            const release = new Promise(resolve => { gate.release = resolve; });
            window.fetch = async (...args) => {
                if (args[0] !== '/api/browser_sync' || !JSON.parse(args[1].body).watch?.roster) return fetch(...args);
                window.fetch = fetch;
                const response = await fetch(...args);
                await release;
                return response;
            };
            return gate;
        }""")
        with owner.expect_response(lambda response: response.url.endswith("/api/browser_sync") and
                                   (response.request.post_data_json.get("watch") or {}).get("roster")) as response:
            sidebar_tap(owner, "#refresh")
        assert response.value.status == 200
        sidebar_tap(owner, '.room-link[data-visibility="private"]')
        owner.tap("#peek-mobile")
        expect(listing.locator("li")).to_have_count(1)
        gate.evaluate("gate => gate.release()")
        owner.wait_for_load_state("networkidle")
        expect(listing.locator(".participant-role")).to_have_text(["オーナー"])
        # Invite an approved person to this room. Do not modify the open lobby.
        owner.tap("#room-invite")
        owner.locator("#seats li").filter(has_text="@" + member).locator(".seat-pick").tap()
        owner.get_by_role("button", name="招待する").tap()
        expect(owner.locator("#participant-change")).to_contain_text("招待しました")
        expect(owner.locator("#room-invitation")).to_be_hidden()
        assert [r["can_write"] for r in post(reader, "chat_list_rooms") if r["id"] == room] == [False]
        person = listing.locator("li").filter(has_text="@" + member)
        person.locator(".seat-permission").tap()
        person.get_by_label("閲覧と投稿").check()
        person.get_by_role("button", name="保存", exact=True).tap()
        expect(owner.locator("#participant-change")).to_contain_text("変更しました")
        assert {r["id"]: r["can_write"] for r in post(reader, "chat_list_rooms")} == {room: True, lobby: False}
        assert not errors, errors
        print(("workerd" if cloud else "native") + ": room participants PASS · " + ("webkit" if webkit else "chromium"))


if __name__ == "__main__":
    run("--cloud" in sys.argv, "--webkit" in sys.argv)
