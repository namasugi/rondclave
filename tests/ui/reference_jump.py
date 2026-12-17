#!/usr/bin/env python3
"""Reply/quote jumps on a disposable Hub, using trusted browser touch and keys."""
import re

from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import sidebar_tap


def exercise(page, session):
    page.set_default_timeout(7000)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    get = page.locator

    room = e2e.post("chat_create_room", {
        "visibility": "open", "name": "参照の試験", "client_room_id": "reference-jump"
    })["id"]
    peer = e2e.post("admin_add", {"id": "reference-peer", "display_name": "相手"})["token"]
    epoch = e2e.post("chat_whoami", agent=peer)["epoch"]

    def send(key, body, agent=None, **reference):
        return e2e.post("chat_send", {
            "room_id": room, "client_msg_id": key, "body": body, "epoch": epoch, **reference
        }, agent=agent)["seq"]

    earlier = send("earlier", "最初の自分の投稿")
    for i in range(6):
        send(f"old-{i}", f"以前の投稿 {i}", peer)
    source = send("own", "参照される自分の投稿")
    near = send("near", "参照ボタンを持たない本文", peer)
    for i in range(9):
        send(f"new-{i}", f"最近の投稿 {i}", peer)
    reply = send("reply", "返信の本文", peer, reply_to=source)
    quote = send("quote", "古い投稿への引用の本文", peer, quote_of=earlier)

    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="domcontentloaded")
    expect(get("#sidebar")).to_be_visible()
    page.route("**/api/chat_read", lambda route: route.continue_(post_data={
        **route.request.post_data_json, "limit": 14
    }), times=1)
    sidebar_tap(page, get(".room-link").filter(has_text="参照の試験"))
    original = get(f"#msg-{source}")
    target = original.locator(".bubble")
    reply_row = get(f"#msg-{reply}")
    reply_link = reply_row.locator(".quote")
    near_text = get(f"#msg-{near} .text")
    expect(reply_link).to_be_in_viewport()
    expect(get(f"#msg-{earlier}")).to_have_count(0)
    focused = re.compile(r"\bfocused\b")
    feed = get("#feed")

    # The body, even on a reply bubble, isn't a button to its source.
    before = feed.evaluate("node => node.scrollTop")
    reply_row.locator(".text").tap()
    expect(get("html")).to_have_attribute("data-focus-input", "touch")
    assert abs(feed.evaluate("node => node.scrollTop") - before) <= 1
    expect(original).not_to_have_class(focused)
    expect(target).to_have_css("outline-style", "none")

    # The actual reference button still jumps, but doesn't add a red frame.
    ordinary_color = target.evaluate("n => getComputedStyle(n).backgroundColor")
    reply_link.tap()
    expect(original).to_have_class(focused)
    expect(target).to_have_css("outline-style", "none")
    expect(original).to_be_in_viewport()
    expect(target).not_to_have_css("background-color", ordinary_color)
    expect(original).not_to_have_class(focused, timeout=2500)
    expect(target).to_have_css("background-color", ordinary_color)

    # A further body tap dismisses the leftover feedback immediately.
    reply_link.tap()
    expect(original).to_have_class(focused)
    expect(near_text).to_be_in_viewport()
    near_text.tap()
    expect(original).not_to_have_class(focused, timeout=250)
    expect(target).to_have_css("outline-style", "none")

    # Keyboard users land on and can find the same target. Returning to a
    # touch doesn't carry over the keyboard frame, including in WebKit.
    reply_link.press("Enter")
    expect(original).to_be_in_viewport()
    expect(original).to_be_focused()
    expect(target).to_have_css("outline-style", "solid")
    near_text.tap()
    expect(target).to_have_css("outline-style", "none")
    expect(original).not_to_have_class(focused)

    # Jumping to an unloaded quote still requests and reaches its page.
    with page.expect_response(lambda res: res.url.endswith("/api/chat_read") and
                              (res.request.post_data_json or {}).get("before_seq") == earlier + 1) as read:
        get(f"#msg-{quote} .quote.explicit").tap()
    assert read.value.ok
    old = get(f"#msg-{earlier}")
    expect(old).to_be_in_viewport()
    expect(old).to_have_class(focused)
    expect(old.locator(".bubble")).to_have_css("outline-style", "none")
    expect(old).not_to_have_class(focused, timeout=2500)
    # Jumping in a short thread (no scrolling needed) leaves live follow on.
    room = e2e.post("chat_create_room", {
        "visibility": "open", "name": "短い参照の試験", "client_room_id": "short-reference-jump"
    })["id"]
    short = send("short", "短い自分の投稿")
    short_reply = send("short-reply", "短い返信", peer, reply_to=short)
    sidebar_tap(page, "#refresh")
    sidebar_tap(page, get(".room-link").filter(has_text="短い参照の試験"))
    get(f"#msg-{short_reply} .quote").tap()
    expect(get(f"#msg-{short}")).to_have_class(focused)
    live = send("after-jump", "参照タップに続く新着", peer)
    expect(get(f"#msg-{live}")).to_be_in_viewport(timeout=10000)
    expect(get("#latest")).to_be_hidden()
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "reply and quote jump focus")
