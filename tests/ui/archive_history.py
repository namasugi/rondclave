#!/usr/bin/env python3
"""Owner-only archive in the standard chat, with inert actions and epoch safety."""
import base64
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    errors, violations = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    room = e2e.post("chat_create_room", {
        "client_room_id": "history", "name": "古い記録室", "visibility": "private"})["id"]
    live = e2e.post("chat_create_room", {
        "client_room_id": "live", "name": "作業中の部屋", "visibility": "private"})["id"]
    e2e.post("chat_send", {"room_id": live, "client_msg_id": "live", "body": "作業中の目印"})

    def send(i, body, **extra):
        return e2e.post("chat_send", {
            "room_id": room, "client_msg_id": str(i), "body": body, **extra})["seq"]

    oldest = send(0, "最初の記録")
    for i in range(1, 56):
        send(i, f"古いページ {i}")
    data = base64.b64encode(b"example only").decode()
    last = send(56, "**最後の確認**", reply_to=oldest, attachments=[{
        "mime": "text/plain", "name": "メモ.txt", "data_base64": data}])
    version = next(r for r in e2e.post("chat_list_rooms") if r["id"] == room)["room_version"]
    e2e.post("admin_archive_room", {"room_id": room, "archived": True, "expected_version": version})
    archived = next(r for r in e2e.post("admin_archived_rooms") if r["id"] == room)

    def request(req):
        if "/api/" not in req.url:
            return
        op = req.url.rsplit("/", 1)[-1]
        args = req.post_data_json or {}
        if op in ("chat_send", "chat_react", "chat_delete", "chat_attachment", "chat_get_attachment",
                  "chat_upload", "chat_avatar", "chat_reactions"):
            violations.append(op)
        if args.get("room_id") == room and op in ("chat_read", "owner_mark", "chat_seen", "chat_participants"):
            violations.append(op)

    page.context.add_cookies([session])
    # The native EventSource is intentionally long-lived. Readiness is the
    # hydrated room list rather than a globally idle network.
    page.goto(e2e.origin + "/ui", wait_until="domcontentloaded")
    get = page.locator
    expect(get(f'#rooms [data-room-id="{room}"]')).to_have_count(0)
    sidebar_tap(page, get(f'#rooms [data-room-id="{live}"] .room-link'))
    expect(get("#messages")).to_contain_text("作業中の目印")
    get("#body").fill("まだ送信しない下書き")
    get("#body").blur()
    sidebar_tap(page, "#sidebar-manage")
    get("#open-settings-archive").tap()
    launch = get("#archived-rooms").get_by_role("button", name="「古い記録室」の会話を見る", exact=True)
    expect(launch).to_be_visible()
    page.on("request", request)

    def expect_history():
        expect(get("#management")).to_be_hidden()
        expect(get("#room")).to_be_visible()
        expect(get("#title")).to_have_text("古い記録室")
        expect(get("#archive-return")).to_be_visible()
        expect(get("#read-only")).to_have_text("アーカイブ済みのテーブルです。")
        expect(get("#peek-mobile")).to_be_hidden()
        expect(get("#composer")).to_be_hidden()
        expect(get("#messages .post-actions,.reaction,.file-save,.preview-file,.download-file,.read-count")).to_have_count(0)
        expect(get("#archive-history")).to_have_count(0)

    launch.tap()
    expect_history()
    feed = get("#messages")
    expect(feed.locator("article.message")).to_have_count(50)
    expect(get(f"#msg-{last} .bubble .markdown strong")).to_have_text("最後の確認")
    expect(get(f"#msg-{last} .bubble .attachments")).to_contain_text("メモ.txt")
    expect(get(f"#msg-{last} .bubble .quote")).to_contain_text("最初の記録")
    expect(get(f"#msg-{oldest}")).to_have_count(0)
    get("#older").click()
    expect(feed.locator("article.message")).to_have_count(57)
    expect(feed.locator("article").first).to_have_id(f"msg-{oldest}")
    expect(get("#older")).to_be_hidden()

    get("#archive-return").click()
    expect(get("#settings-archive")).to_be_visible()
    expect(launch).to_be_focused()
    expect(get("#title")).to_have_text("作業中の部屋")
    expect(get("#body")).to_have_value("まだ送信しない下書き")

    # A reply jump outside the current window still uses the archive source.
    launch.tap()
    expect_history()
    expect(feed.locator("article")).to_have_count(50)
    get(f"#msg-{last} .quote").click()
    expect(get(f"#msg-{oldest}.focused")).to_be_visible()
    expect(get("#newer")).to_be_visible()
    get("#newer").click()
    expect(feed.locator("article")).to_have_count(51)
    expect(get(f"#msg-{last}")).to_have_count(0)
    expect(get("#latest")).to_be_visible()
    get("#latest").click()
    expect(feed.locator("article")).to_have_count(50)
    expect(get(f"#msg-{last}")).to_be_visible()
    page.keyboard.press("Escape")
    expect(get("#settings-archive")).to_be_visible()
    expect(launch).to_be_focused()

    # Hold an already-authorized private history response while the room is
    # restored. Live refresh must invalidate the rendered/awaited view.
    gate = page.evaluate_handle("""() => {
      const original = window.fetch, gate = {};
      const released = new Promise(resolve => { gate.release = resolve; });
      window.fetch = async (...args) => {
        if (args[0] !== '/api/admin_read_archived_room') return original(...args);
        window.fetch = original;
        const response = await original(...args);
        const parse = response.json.bind(response);
        response.json = async () => {
          const data = await parse();
          gate.consumed = true;
          return data;
        };
        gate.status = response.status;
        await released;
        return response;
      };
      return gate;
    }""")
    launch.tap()
    expect_history()
    page.wait_for_function("g => g.status === 200", arg=gate)
    e2e.post("admin_archive_room", {"room_id": room, "archived": False,
                                  "expected_version": archived["room_version"]})
    expect(get("#settings-archive")).to_be_visible()
    expect(get("#archive-return")).to_be_hidden()
    gate.evaluate("g => g.release()")
    page.wait_for_function("g => g.consumed", arg=gate)
    expect(launch).to_have_count(0)
    expect(get("#messages")).not_to_contain_text("最後の確認")
    expect(get("#body")).to_have_value("まだ送信しない下書き")
    assert not violations and not errors, (violations, errors)
    page.remove_listener("request", request)

    # Going back to the sidebar and opening the restored room is ordinary
    # navigation. The archived frame never automatically gains write access.
    sidebar_tap(page, get(f'#rooms [data-room-id="{room}"] .room-link'))
    expect(get("#title")).to_have_text("古い記録室")
    expect(get("#composer")).to_be_visible()


if __name__ == "__main__":
    run(exercise, "archived history in standard conversation")
