#!/usr/bin/env python3
"""Archive restore through the real Settings list on a disposable Hub."""
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
from auth_access import authenticate, post as member_post  # noqa: E402
from chat_features import e2e  # noqa: E402
from ui.passkey_fixture import chromium, owner_page, setup_owner, sidebar_tap  # noqa: E402


def exercise(page, session, member):
    get = page.locator
    post = e2e.post
    errors, writes, deletes, posts = [], [], [], []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def record(request):
        path = request.url.rsplit("/", 1)[-1]
        if path == "admin_archive_room":
            writes.append(request.post_data_json)
        elif path == "admin_delete_room":
            deletes.append(request.post_data_json)
        elif path == "chat_send":
            posts.append(request.post_data_json)

    page.on("request", record)
    def create(key, name, visibility="private"):
        return post("chat_create_room", {"client_room_id": key, "name": name, "visibility": visibility})["id"]

    live = create("live", "進行中", "open")
    private = create("record-a", "保管 A")
    isolated = create("record-b", "保管 B")
    navigation = create("record-c", "保管 C")
    nonvisible = post("chat_send", {"room_id": private, "client_msg_id": "old", "body": "承認前の記録"})["seq"]
    bot = post("admin_add", {"id": "archive-test-ai", "display_name": "試験AI"})["token"]
    post("admin_grant", {"id": "archive-test-ai", "room_id": private, "permission": "read"})
    who = post("chat_whoami")
    has_inbox = who.get("inbox_supported")
    if "--cloud" in sys.argv:
        assert has_inbox is True, who
    else:
        assert "inbox_supported" not in who, who
    if has_inbox:
        post("admin_inbox", {"id": "archive-test-ai", "enabled": True,
                            "rooms": [private, live], "mode": "poll"})

    def change(room, archived, version):
        return post("admin_archive_room", {"room_id": room, "archived": archived, "expected_version": version})

    def tile(room, selector="#archived-rooms"):
        return get(f'{selector} [data-room-id="{room}"]')

    def restore(room):
        return tile(room).locator(".archive-restore")

    def archive_screen():
        sidebar_tap(page, "#sidebar-manage")
        get("#open-settings-archive").tap()
        expect(get("#settings-archive")).to_be_visible()

    def check_payload(room, version):
        assert writes[-1] == {"room_id": room, "archived": False, "expected_version": version}, writes

    def hold_request():
        requests = []
        page.route("**/api/admin_archive_room", requests.append, times=1)
        return requests

    def play(page, member):
        invitation = post("admin_invite", {"permission": "read"})
        member.goto(e2e.origin + "/invite#" + invitation["token"])
        member.fill("#join-name", "確認用メンバー")
        authenticate(member, "#passkey-join", "invite")
        approval = post("admin_approve", {"id": invitation["id"],
                                              "confirmation": member.locator("#verification-number").text_content()})
        authenticate(member, "#pending-login", "login")
        post("admin_grant", {"id": approval["id"], "room_id": private, "permission": "read"})
        marker = post("chat_send", {"room_id": private, "client_msg_id": "new", "body": "許可後の記録"})["seq"]
        for room in (private, isolated, navigation):
            assert change(room, True, 0)["ok"]
        assert member_post(member, "admin_archived_rooms", status=403)["error"]["code"] == "FORBIDDEN"
        for actor in (member, None):
            fields = {"room_id": private, "archived": False, "expected_version": 1}
            denied = (
                member_post(actor, "admin_archive_room", status=403, **fields)
                if actor is not None
                else post("admin_archive_room", fields, agent=bot, want=403)
            )
            assert denied["error"]["code"] == "FORBIDDEN"
        sidebar_tap(member, "#sidebar-manage")
        expect(member.locator("#open-settings-archive")).to_be_hidden()
        expect(member.locator(".archive-restore")).to_have_count(0)

        page.context.add_cookies([session])
        page.set_viewport_size({"width": 320, "height": 640})
        page.goto(e2e.origin + "/ui", wait_until="domcontentloaded")
        sidebar_tap(page, tile(live, "#rooms").locator(".room-link"))
        get("#body").fill("送信しない下書き")
        get("#body").blur()
        page.route("**/api/admin_archived_rooms", lambda route: route.abort(), times=1)
        archive_screen()
        expect(get(".archive-load-error")).to_contain_text("アーカイブ一覧を読み込めませんでした。")
        expect(get(".archive-restore")).to_have_count(0)
        get(".archive-load-error button").tap()
        expect(tile(private)).to_be_visible()
        expect(tile(private, "#rooms")).to_have_count(0)
        expect(restore(private)).to_have_accessible_name("「保管 A」のアーカイブを解除")

        # Visible tap target and independent labels in all enabled locales.
        for locale, label in [
            ("en", "Restore from archive"), ("zh-Hans", "取消归档"), ("zh-Hant", "從封存中還原"),
            ("es", "Restaurar del archivo"), ("pt-BR", "Restaurar do arquivo"), ("ja", "アーカイブを解除"),
        ]:
            page.evaluate("""lang => window.dispatchEvent(new StorageEvent('storage', {
                key: 'rondclave.locale.v1', newValue: lang
            }))""", locale)
            expect(restore(private)).to_have_text(label)
            assert restore(private).evaluate("""b => {
                const hit = b.getBoundingClientRect();
                const row = b.closest('.archived-room').getBoundingClientRect();
                return hit.height >= 44 && hit.height < 52 && b.scrollWidth <= hit.width + 1 &&
                    hit.left >= row.left && hit.right <= row.right;
            }"""), locale
        expect(tile(private).locator(".archive-view")).to_be_visible()
        tile(private).locator(".archive-view").press("Shift+F10")
        expect(get("#room-actions .room-op")).to_have_text(["削除"])
        page.keyboard.press("Escape")
        expect(get("#room-actions")).to_be_hidden()

        held = hold_request()
        restore(private).press("Enter")
        expect(get("#archive-status")).to_have_text("アーカイブを解除しています…")
        expect(restore(private)).to_have_attribute("aria-disabled", "true")
        page.wait_for_function("() => document.activeElement.id === 'archive-status'")
        restore(private).evaluate("button => { button.click(); button.click(); }")
        tile(private).locator(".room-more").evaluate("b => b.click()")
        expect(get("#room-actions")).to_be_hidden()
        page.wait_for_function("() => document.querySelector('#archive-status').textContent.length > 0")
        assert len(held) == len(writes) == 1
        check_payload(private, 1)
        with page.expect_response("**/api/admin_archive_room") as acknowledgment:
            held.pop().continue_()
        assert acknowledgment.value.ok
        expect(get("#archive-status")).to_have_text("アーカイブを解除しました。")
        expect(tile(private)).to_have_count(0)
        expect(get("#settings-archive")).to_be_visible()
        expect(tile(isolated).locator(".archive-view")).to_be_focused()
        expect(tile(private, "#rooms")).to_have_count(1)
        expect(get("#title")).to_have_text("進行中")
        expect(get("#body")).to_have_value("送信しない下書き")

        room = next(r for r in post("chat_list_rooms") if r["id"] == private)
        assert room["visibility"] == "private" and room["room_version"] == 2
        assert [m["seq"] for m in post("chat_read", {"room_id": private})["messages"]] == [nonvisible, marker]
        assert member_post(member, "chat_list_rooms", query="保管 A")[0]["can_write"] is False
        assert [m["seq"] for m in member_post(member, "chat_read", room_id=private)["messages"]] == [marker]
        assert member_post(member, "chat_read", room_id=isolated, status=404)["error"]["code"] == "NOT_FOUND"
        if has_inbox:
            assert post("admin_inbox", {"id": "archive-test-ai"})["rooms"] == [live]

        # CAS must not reopen a fresh archive made in a second tab.
        held = hold_request()
        restore(isolated).tap()
        expect(get("#archive-status")).to_have_text("アーカイブを解除しています…")
        assert len(held) == 1
        check_payload(isolated, 1)
        change(isolated, False, 1)
        change(isolated, True, 2)
        with page.expect_response("**/api/admin_archive_room") as conflict:
            held.pop().continue_()
        assert conflict.value.status == 409
        expect(get("#archive-status")).to_have_text("テーブルの状態が変わりました。一覧を確認してください。")
        expect(restore(isolated)).not_to_have_attribute("aria-disabled", "true")
        assert next(r["room_version"] for r in post("admin_archived_rooms") if r["id"] == isolated) == 3
        expect(tile(isolated, "#rooms")).to_have_count(0)
        assert len(writes) == 2

        # Lose an acknowledgement after the real Hub commits. Never write
        # twice or claim success based solely on a missing archive row.
        page.route("**/api/admin_archive_room", e2e.lose_ack, times=1)
        restore(isolated).tap()
        expect(get("#archive-status")).to_have_text("アーカイブの解除を確認できませんでした。テーブル一覧を確認してください。")
        check_payload(isolated, 3)
        expect(tile(isolated)).to_have_count(0)
        expect(tile(isolated, "#rooms")).to_have_count(1)
        assert len(writes) == 3
        assert member_post(member, "chat_read", room_id=isolated, status=404)["error"]["code"] == "NOT_FOUND"

        # A late successful response must not steal focus or show stale
        # confirmation when leaving Settings and reopening it later.
        held = hold_request()
        restore(navigation).tap()
        expect(get("#archive-status")).to_contain_text("解除しています")
        assert len(held) == 1
        get("#close-manage").tap()
        expect(get("#management")).to_be_hidden()
        with page.expect_response("**/api/admin_archive_room") as later:
            held.pop().continue_()
        assert later.value.ok
        expect(tile(navigation, "#rooms")).to_have_count(1)
        expect(get("#title")).to_have_text("進行中")
        expect(get("#body")).to_have_value("送信しない下書き")
        archive_screen()
        expect(get("#archive-status")).to_be_empty()
        expect(get(".archive-list")).to_contain_text("アーカイブ済みのテーブルはありません。")
        assert len(writes) == 4 and not deletes and not posts and not errors, (writes, deletes, posts, errors)

    play(page, member)

def main():
    cloud = "--cloud" in sys.argv
    with e2e.server(cloud) as token, sync_playwright() as p:
        with owner_page(p, cloud) as owner:
            session = setup_owner(owner, e2e.origin, token)
            e2e.use_session(session)
        webkit = "--webkit" in sys.argv
        with owner_page(p, cloud) as member, (p.webkit.launch() if webkit else chromium(p)) as browser:
            page = browser.new_page(viewport={"width": 390, "height": 780}, is_mobile=True,
                                    has_touch=True, locale="ja-JP", ignore_https_errors=cloud)
            exercise(page, session, member)
            print("archive restore PASS", "workerd" if cloud else "native", browser.version)


if __name__ == "__main__":
    main()
