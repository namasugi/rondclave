#!/usr/bin/env python3
"""python3 tests/ui/emoji.py [--webkit] [--cloud] after cargo build --locked."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.client_probe import observe_client  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    page.set_default_timeout(7000)
    errors, loads = [], []
    page.on("pageerror", lambda err: errors.append(str(err)))
    page.on("request", lambda req: loads.append(req.url) if req.url.endswith("/emoji-search-18.v2.json") else None)
    get = page.locator
    room = e2e.post("chat_create_room", {"visibility": "open", "name": "絵文字", "client_room_id": "emoji"})["id"]
    seq = e2e.post("chat_send", {"room_id": room, "body": "拍手！", "client_msg_id": "post"})["seq"]
    entry = get(f"#msg-{seq}")
    picker = entry.locator(".emoji-picker")
    more = picker.locator(".emoji-more")
    dialog = get("#emoji-dialog")
    search = get("#emoji-search")
    choices = get(".emoji-results .emoji")
    initial = ["👍", "❤️", "😂", "🎉", "👀", "🙏", "🔥"]

    def open_menu():
        entry.locator(".more").tap()
        expect(picker.locator(".emoji")).to_have_count(7)
        expect(more).to_be_visible()
        return picker.locator(".emoji").all_text_contents()

    def pick(s, glyph):
        more.tap()
        search.fill(s)
        found = get(f'.emoji-results .emoji[data-emoji="{glyph}"]')
        expect(found).to_be_visible()
        found.tap()
        expect(dialog).to_have_count(0)
        expect(picker).to_have_count(0)
        expect(entry.locator(f'.reaction[data-emoji="{glyph}"]')).to_have_attribute("aria-pressed", "true")

    observe_client(page)
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    page.set_viewport_size({"width": 320, "height": 568})
    sidebar_tap(page, ".room-link")
    assert open_menu() == initial and not loads
    # A failed index request does not disable the existing shortcuts.
    page.route("**/emoji-search-18.v2.json", lambda route: route.abort(), times=1)
    more.tap()
    dialog.get_by_text("再読み込み").tap()
    expect(dialog.get_by_role("status")).to_have_text("3,963件")
    expect(choices.first).to_be_visible()
    assert 0 < choices.count() < 200
    assert len(loads) == 2
    assert dialog.evaluate("""d => {
        const r = d.getBoundingClientRect(), grid = d.querySelector('.emoji-results');
        return r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight + 1 &&
          d.scrollWidth <= d.clientWidth && grid.scrollWidth <= grid.clientWidth &&
          grid.querySelector('button').clientWidth >= 44;
    }""")
    dialog.locator("select").select_option("Flags")
    expect(choices.first).to_have_text("🏁")
    grid = get(".emoji-results")
    grid.evaluate("g => g.scrollTop = g.scrollHeight")
    expect(choices.nth(100)).to_be_attached()
    search.fill("not an emoji search hit")
    expect(choices).to_have_count(0)
    expect(dialog).to_contain_text("見つかりません")
    search.fill("Cat")
    expect(choices.first).to_have_text("🐈")
    search.fill("ﾛｹｯﾄ")
    expect(choices.first).to_have_text("🚀")
    search.press("ArrowDown")
    expect(choices.first).to_be_focused()
    page.keyboard.press("Escape")
    expect(dialog).to_have_count(0)
    expect(more).to_be_focused()

    # A rejected reaction must not change the shortcut order.
    page.route("**/api/chat_react", lambda route: route.fulfill(
        status=429, json={"error": {"code": "RATE_LIMITED"}}), times=1)
    more.tap()
    search.fill("🐈")
    choices.first.tap()
    expect(get("#alert")).to_contain_text("回数")
    entry.locator(".more").tap()
    assert open_menu() == initial

    page.route("**/api/chat_react", e2e.lose_ack, times=1)
    pick("拍手", "👏")
    assert open_menu() == ["👏"] + initial[:6]
    pick("rocket", "🚀")
    for s, glyph in [("ねこ", "🐈"), ("sushi", "🍣"), ("👩🏽‍❤️‍💋‍👩🏼", "👩🏽‍❤️‍💋‍👩🏼"),
                     ("日本", "🇯🇵"), ("虹色の旗", "🏳️‍🌈"), ("✅", "✅")]:
        open_menu()
        pick(s, glyph)
    latest = ["✅", "🏳️‍🌈", "🇯🇵", "👩🏽‍❤️‍💋‍👩🏼", "🍣", "🐈", "🚀"]
    assert open_menu() == latest
    assert len(loads) == 2
    # Undo isn't a new favorite. Re-adding from a shortcut promotes just once.
    with page.expect_response(lambda r: r.url.endswith("/api/chat_react") and
                              (r.request.post_data_json or {}).get("emoji") == "🍣" and
                              (r.request.post_data_json or {}).get("active") is False) as undone:
        picker.locator('[data-emoji="🍣"]').tap()
        expect(picker).to_have_count(0)
    assert undone.value.status == 200
    expect(entry.locator('.reaction[data-emoji="🍣"]')).to_have_count(0)
    assert open_menu() == latest
    # Wait for the reaction write and pending updates to settle before reloading.
    with page.expect_response(lambda r: r.url.endswith("/api/chat_react") and
                              (r.request.post_data_json or {}).get("emoji") == "🍣" and
                              (r.request.post_data_json or {}).get("active") is True) as reacted:
        picker.locator('[data-emoji="🍣"]').tap()
        expect(picker).to_have_count(0)
    assert reacted.value.status == 200
    expect(entry.locator('.reaction[data-emoji="🍣"]')).to_have_attribute("aria-pressed", "true")
    page.wait_for_function("() => window.__clientProbe.idle")
    latest.remove("🍣")
    latest.insert(0, "🍣")
    page.reload(wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    assert open_menu() == latest
    assert len(loads) == 2
    assert page.evaluate("RondclaveEmoji.recent('other')") == []
    page.set_viewport_size({"width": 1260, "height": 800})
    more.click()
    search.fill("ありがとう")
    expect(get('.emoji-results .emoji[data-emoji="🙏"]')).to_be_visible()
    search.fill("😀")
    search.press("Enter")
    expect(entry.locator('.reaction[data-emoji="😀"]')).to_have_attribute("aria-pressed", "true")
    # A late reply to a pick on another message must not jump the queue.
    first, second = [get("#msg-" + str(e2e.post("chat_send", {
        "room_id": room, "body": text, "client_msg_id": text
    })["seq"])) for text in ("first", "second")]
    expect(second).to_be_attached()
    held = []

    def delay(route):
        held.append((route, e2e.routed_post(route)))

    page.route("**/api/chat_react", delay, times=1)
    first.locator(".more").click()
    with page.expect_request("**/api/chat_react"):
        first.locator('.emoji[data-emoji="✅"]').click()
    second.locator(".more").click()
    second.locator('.emoji[data-emoji="🍣"]').click()
    expect(second.locator(".reaction")).to_have_text("🍣 1")
    route, result = held.pop()
    route.fulfill(status=200, json=result)
    expect(first.locator(".reaction")).to_have_text("✅ 1")
    assert open_menu()[:3] == ["🍣", "✅", "😀"]
    entry.locator(".more").click()
    # A bad storage entry can't inject new choices or duplicate a button.
    page.evaluate("""localStorage.setItem('rondclave.emoji.boss', JSON.stringify(
        ['🎵', '🎵', 'non-emoji', '👍👍', null, '❤️']))""")
    assert open_menu() == ["🎵", "❤️", "👍", "😂", "🎉", "👀", "🙏"]
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "emoji")
