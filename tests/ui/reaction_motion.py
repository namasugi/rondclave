#!/usr/bin/env python3
"""Verify feedback follows the confirmed reaction once, not every redraw."""

from playwright.sync_api import expect

from chat_features import run, e2e
from ui.passkey_fixture import sidebar_tap, close_sidebar, open_sidebar


def exercise(page, session):
    room = e2e.post("chat_create_room", {"name": "筆づかい", "visibility": "open",
                                       "client_room_id": "motion"})["id"]
    peer = e2e.post("admin_add", {"id": "ink-peer", "display_name": "文具"})["token"]
    epoch = e2e.post("chat_whoami", agent=peer)["epoch"]
    post = e2e.post("chat_send", {"room_id": room, "body": "紙見本", "client_msg_id": "sample"})
    seq = post["seq"]
    page.context.add_cookies([session])
    page.set_viewport_size({"width": 320, "height": 568})
    page.emulate_media(reduced_motion="no-preference")
    # Record intent through WAAPI instead of racing the last frame of a short
    # animation. Leave actual painting and controls untouched.
    page.add_init_script("""(() => {
      window.stamps = [];
      const animate = Element.prototype.animate;
      Element.prototype.animate = function(frames, options) {
        const selectors = ['.action-menu','#emoji-dialog','.reaction','.reaction-exit','.folio','.emoji','.reaction-glyph'];
        const kind = selectors.find(s => this.matches(s));
        if (kind) window.stamps.push([kind, Math.max(1, ...Array.from(frames, f => parseFloat(f.scale) || 1))]);
        return animate.call(this, frames, options);
      };
      const request = window.fetch;
      window.fetch = (url, ...args) => {
        const result = request.call(window, url, ...args);
        if (!window.holdPick || !String(url).endsWith('/api/chat_react')) return result;
        const pressed = new Promise(resolve => { window.releasePick = resolve; });
        return Promise.all([result, pressed]).then(([reply]) => reply);
      };
    })()""")
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    post = page.locator("#msg-" + str(seq))
    actions = post.locator(".more")
    shortcuts = post.locator(".emoji-picker")
    chip = post.locator('.reaction[data-emoji="👍"]')

    def count(kind):
        return page.evaluate("kind => window.stamps.filter(a => a[0] === kind).length", kind)

    actions.tap()
    assert count(".action-menu") == 1
    quick = shortcuts.locator('.emoji[data-emoji="👍"]')
    page.evaluate("window.holdPick = true")
    with page.expect_response("**/api/chat_react"):
        quick.tap()
    expect(quick).to_have_attribute("data-pick-pending", "")
    expect(chip).to_have_count(0)
    assert count(".emoji") == 1 and count(".reaction-glyph") == 0
    page.evaluate("() => { window.holdPick = false; window.releasePick(); }")
    expect(chip).to_have_text("👍 1")
    expect(chip).to_have_attribute("aria-pressed", "true")
    expect(chip.locator(".reaction-glyph")).to_have_text("👍")
    expect(chip.locator(".reaction-count")).to_have_text("1")
    assert count(".reaction") == 0
    assert page.evaluate("stamps.filter(([slot, scale]) => slot === '.reaction-glyph' && scale > 1.4).length") == 1
    old = chip.element_handle()
    e2e.post("chat_react", {"seq": seq, "emoji": "👍", "active": True, "epoch": epoch}, agent=peer)
    sidebar_tap(page, "#refresh")
    close_sidebar(page)
    expect(chip).to_have_text("👍 2")
    assert old.evaluate("node => node.isConnected") and count(".reaction-glyph") == 1

    with page.expect_response("**/api/chat_react"):
        chip.tap()
    expect(chip).to_have_attribute("aria-pressed", "false")
    assert old.evaluate("node => node.isConnected") and count(".reaction") == 1
    assert page.evaluate("stamps.filter(([slot, scale]) => slot === '.reaction-glyph' && scale > 1.4).length") == 1
    # Removing someone else's mark must not generate an outgoing local stamp.
    e2e.post("chat_react", {"seq": seq, "emoji": "👍", "active": False, "epoch": epoch}, agent=peer)
    sidebar_tap(page, "#refresh")
    close_sidebar(page)
    expect(chip).to_have_count(0)
    assert count(".reaction-exit") == 0
    actions.tap()
    shortcuts.locator('.emoji[data-emoji="👍"]').tap()
    expect(chip).to_have_attribute("aria-pressed", "true")
    chip.focus()
    chip.press("Enter")
    expect(chip).to_have_count(0)
    expect(actions).to_be_focused()
    expect(post.locator(".reaction-exit")).to_have_count(0)
    assert count(".reaction-exit") == 1

    actions.tap()
    more = shortcuts.locator(".emoji-more")
    more.tap()
    search = page.locator("#emoji-search")
    expect(search).to_be_visible()
    assert count("#emoji-dialog") == 1
    search.fill("ロケット")
    rocket = page.locator('#emoji-dialog .emoji[data-emoji="🚀"]').first
    expect(rocket).to_be_visible()
    page.route("**/api/chat_react", lambda r: r.fulfill(
        status=429, json={"error": {"code": "RATE_LIMITED"}}), times=1)
    rocket.tap()
    expect(page.locator("#emoji-dialog")).to_have_count(0)
    expect(more).to_be_focused()
    expect(page.locator("#alert")).to_contain_text("回数")
    assert count("#emoji-dialog") == 2 and count(".reaction") == 1
    assert page.evaluate("stamps.filter(([slot, scale]) => slot === '.reaction-glyph' && scale > 1.4).length") == 2
    expect(post.locator(".reaction")).to_have_count(0)

    more.tap()
    search.fill("ロケット")
    rocket.tap()
    expect(post.locator('.reaction[data-emoji="🚀"]')).to_have_attribute("aria-pressed", "true")
    assert count("#emoji-dialog") == 4 and count(".reaction") == 1
    assert page.evaluate("stamps.filter(([slot, scale]) => slot === '.reaction-glyph' && scale > 1.4).length") == 3

    open_sidebar(page)
    page.locator(".room-more").press("Enter")
    page.get_by_role("button", name="ピン留め", exact=True).tap()
    expect(page.locator("#room-actions")).to_be_hidden()
    expect(page.locator(".room-link")).to_have_attribute("data-pinned", "")
    assert count(".folio") == 1
    expect(page.locator("#alert")).not_to_contain_text("一覧の更新に失敗")
    close_sidebar(page)

    page.emulate_media(reduced_motion="reduce")
    page.evaluate("window.stamps.length = 0")
    actions.tap()
    more.tap()
    search.fill("ハート")
    expect(page.locator("#emoji-dialog")).to_be_visible()
    search.press("Escape")
    expect(page.locator("#emoji-dialog")).to_have_count(0)
    shortcuts.locator('.emoji[data-emoji="👍"]').tap()
    expect(chip).to_have_attribute("aria-pressed", "true")
    chip.tap()
    expect(chip).to_have_count(0)
    assert page.evaluate("window.stamps.length") == 0


if __name__ == "__main__":
    run(exercise, "confirmed reaction feedback")
