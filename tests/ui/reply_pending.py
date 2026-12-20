#!/usr/bin/env python3
"""Recheck the reply's alignment while a newer message request is in flight."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.client_probe import observe_client  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    room = e2e.post("chat_create_room", {
        "name": "返信の位置", "client_room_id": "pin", "visibility": "open"})["id"]

    def send(key, body):
        return e2e.post("chat_send", {
            "room_id": room, "client_msg_id": str(key), "body": body})["seq"]

    for i in range(14):
        last = send(i, "複数行の投稿には続きがあります。" * 5)
    page.context.add_cookies([session])
    observe_client(page)
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    get = page.locator
    expect(get("#room-drawer")).to_be_hidden()
    target = get(f"#msg-{last}")
    expect(target).to_be_visible()
    page.wait_for_function("() => { const f = document.getElementById('feed'); return f.scrollHeight - f.clientHeight - f.scrollTop < 2; }")

    held = []

    def is_follow(request):
        return request.url.endswith("/api/chat_read") and request.post_data_json.get("after_seq") == last

    def hold_next(route):
        if is_follow(route.request) and not held:
            held.append(route)
        else:
            route.continue_()

    page.route("**/api/chat_read", hold_next)
    with page.expect_request(is_follow):
        new = send(14, "返信の準備中に到着した新着です。")
    page.wait_for_function("() => window.__clientProbe.active.pending")
    target.locator(".more").click()
    target.get_by_role("button", name="返信", exact=True).click()
    expect(get("#reply-label")).to_contain_text("複数行の投稿")
    get("#body").fill("同じ下書き")

    def aligned():
        return target.evaluate("""async row => {
          await new Promise(requestAnimationFrame);
          await new Promise(requestAnimationFrame);
          return Math.abs(document.getElementById('feed').getBoundingClientRect().bottom -
            row.getBoundingClientRect().bottom - 6) <= 2;
        }""")

    assert aligned()
    page.set_viewport_size({"width": 390, "height": 485})
    assert page.evaluate("window.__clientProbe.active.pending") and aligned()
    assert len(held) == 1
    held[0].continue_()
    page.wait_for_function("() => !window.__clientProbe.active.pending")
    assert aligned()
    expect(get(f"#msg-{new}")).to_have_count(0)
    expect(get("#latest")).to_be_visible()
    get("#latest").press("Enter")
    expect(get(f"#msg-{new}")).to_be_visible()
    expect(get("#replying")).to_be_visible()
    expect(get("#body")).to_have_value("同じ下書き")


if __name__ == "__main__":
    run(exercise, "reply alignment during a pending fetch")
