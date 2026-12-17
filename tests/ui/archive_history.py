#!/usr/bin/env python3
"""Owner-only archived history, paging, and stale-response invalidation."""
import base64
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    errors, writes = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def request(req):
        if req.url.rsplit("/", 1)[-1] in ("chat_read", "owner_mark", "chat_send", "chat_react", "chat_get_attachment"):
            writes.append(req.url)

    room = e2e.post("chat_create_room", {
        "client_room_id": "history", "name": "古い記録室", "visibility": "private"})["id"]

    def send(i, body, **extra):
        return e2e.post("chat_send", {
            "room_id": room, "client_msg_id": str(i), "body": body, **extra})["seq"]

    oldest = send(0, "最初の記録")
    for i in range(1, 56):
        send(i, f"古いページ {i}")
    note = send(56, "参照される発言")
    data = base64.b64encode(b"example only").decode()
    last = send(57, "**最後の確認**", reply_to=note, attachments=[{
        "mime": "text/plain", "name": "メモ.txt", "data_base64": data}])
    version = next(r for r in e2e.post("chat_list_rooms") if r["id"] == room)["room_version"]
    e2e.post("admin_archive_room", {"room_id": room, "archived": True, "expected_version": version})
    archived = next(r for r in e2e.post("admin_archived_rooms") if r["id"] == room)

    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    expect(get(f'#rooms [data-room-id="{room}"]')).to_have_count(0)
    sidebar_tap(page, "#sidebar-manage")
    get("#open-settings-archive").tap()
    launch = get("#archived-rooms").get_by_role("button", name="古い記録室の会話を見る", exact=True)
    expect(launch).to_be_visible()
    viewer = get("#archive-history")
    page.on("request", request)
    launch.tap()
    expect(viewer).to_have_accessible_name("古い記録室")
    expect(viewer.locator("article")).to_have_count(50)
    expect(viewer.locator(f'[data-seq="{last}"] .markdown strong')).to_have_text("最後の確認")
    expect(viewer.locator(".archived-reference")).to_contain_text("参照される発言")
    expect(viewer.locator(".archived-attachments")).to_contain_text("メモ.txt")
    expect(viewer.locator("input,textarea,.post-actions,.reactions,.file-save,embed")).to_have_count(0)
    expect(viewer.locator(f'[data-seq="{oldest}"]')).to_have_count(0)

    older = viewer.get_by_role("button", name="以前の投稿を表示", exact=True)
    older.click()
    expect(viewer.locator("article")).to_have_count(58)
    expect(viewer.locator("article").first).to_have_attribute("data-seq", str(oldest))
    expect(older).to_be_hidden()
    viewer.get_by_role("button", name="閉じる", exact=True).click()
    expect(viewer).to_be_hidden()
    expect(viewer.locator("article")).to_have_count(0)
    expect(launch).to_be_focused()
    expect(get("#settings-archive")).to_be_visible()
    assert not writes

    # Let the authenticated request complete before restoring, but hold
    # delivery of that valid old response inside this browser context.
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
    expect(viewer).to_be_visible()
    page.wait_for_function("g => g.status === 200", arg=gate)
    e2e.post("admin_archive_room", {"room_id": room, "archived": False,
                                  "expected_version": archived["room_version"]})
    expect(viewer).to_be_hidden()
    gate.evaluate("g => g.release()")
    page.wait_for_function("g => g.consumed", arg=gate)
    page.evaluate("() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))")
    expect(viewer.locator("article")).to_have_count(0)
    expect(launch).to_have_count(0)
    expect(get("#settings-archive")).to_be_visible()
    assert not writes and not errors, errors


if __name__ == "__main__":
    run(exercise, "archived history")
