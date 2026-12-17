#!/usr/bin/env python3
"""Mobile keyboard geometry on loopback: keyboard_viewport.py [--cloud] [--webkit].

Playwright has no iOS software keyboard. Replay its viewport reports against
the real composer, including transient frames, not just the settled layout.
"""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    page.set_default_timeout(7000)
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    room = e2e.post("chat_create_room", {"name": "入力確認", "client_room_id": "typing"})["id"]
    # Same-author bubbles use less height. Seed genuine off-screen history
    # so 100px is safely above the bottom even before the keyboard opens.
    posts = 28
    for n in range(posts):
        e2e.post("chat_send", {"room_id": room, "body": f"投稿 {n}", "client_msg_id": f"post-{n}"})
    page.context.add_cookies([session])
    page.set_viewport_size({"width": 390, "height": 797})
    # This replay asserts geometry without app-added interpolation.
    page.emulate_media(reduced_motion="reduce")
    page.clock.install()
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    expect(page.locator("#messages article")).to_have_count(posts)
    field, feed, hide = map(page.locator, ("#body", "#feed", "#hide-keys"))
    page.clock.pause_at(page.evaluate("Date.now() / 1000 + 1"))

    def report(height, top=0, event="resize", scale=1):
        page.evaluate("""([height, top, event, scale]) => {
            const vp = window.visualViewport;
            const values = {height, offsetTop: top, pageTop: top, scale};
            for (const [key, value] of Object.entries(values)) {
                if (height === null) delete vp[key];
                else Object.defineProperty(vp, key, {value, configurable: true});
            }
            if (event) vp.dispatchEvent(new Event(event));
        }""", [height, top, event, scale])

    def check(top, height, ms=16, *, settled=True):
        page.clock.run_for(ms)
        bounds = page.evaluate("""() => ['app', 'body', 'send'].map(id => {
            const {top, bottom} = document.getElementById(id).getBoundingClientRect();
            return [top, bottom];
        })""")
        if settled:
            assert abs(bounds[0][0] - top) <= 1 and abs(bounds[0][1] - top - height) <= 1, bounds
        # Measure against the simulated visible region, not the lagging API.
        for start, end in bounds[1:]:
            assert top + height / 2 < start < end <= top + height + 1, bounds
            assert end >= top + height - 32, bounds

    # WebKit #237851: resize reports a short height before the viewport's
    # pan is reported. Its offset may then correct without another event.
    field.tap()
    check(0, 797, 224)  # The resize itself may be delayed until after focus.
    report(417)
    for _ in range(3):
        check(380, 417, settled=False)
    report(417, 380, event=None)
    check(380, 417)
    check(380, 417, 128)
    expect(hide).to_be_visible()
    assert feed.evaluate("f => f.scrollHeight - f.clientHeight - f.scrollTop <= 2")

    # Moving the viewport and changing candidate-bar height during conversion
    # must not blur, drop a draft, or submit an unconfirmed character.
    report(417, 310, "scroll")
    check(310, 417)
    field.fill("変換中")
    field.dispatch_event("compositionstart")
    report(374)
    check(353, 374, settled=False)
    report(374, 353, "scroll")
    check(353, 374)
    field.dispatch_event("keydown", {"key": "Enter", "ctrlKey": True, "isComposing": True})
    field.dispatch_event("compositionend")
    expect(field).to_be_focused()
    expect(field).to_have_value("変換中")
    expect(page.locator("#messages article")).to_have_count(posts)
    report(797)
    check(0, 797, 160)
    expect(hide).to_be_hidden()
    field.blur()

    # Zero may also be genuine. Do not require a second event to converge,
    # and do not pull someone reading older messages to the latest post.
    # Let the browser deliver the native ResizeObserver and scroll callbacks
    # between the simulated keyboard traces.
    page.clock.resume()
    feed.evaluate("""async f => {
        const paint = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        await paint();
        f.scrollTop = 100;
        await paint();
    }""")
    assert feed.evaluate("f => Math.abs(f.scrollTop - 100) <= 1 && f.scrollHeight - f.clientHeight - f.scrollTop >= 32")
    page.clock.pause_at(page.evaluate("Date.now() / 1000 + 1"))
    field.tap()
    report(417)
    check(0, 417, 160)
    position = feed.evaluate("f => f.scrollTop")
    assert abs(position - 100) <= 1, position
    hide.tap()
    # Blur arrives before the last resize. Each intermediate frame follows
    # the visible viewport, even after crossing the opening threshold.
    for height, top in [(442, 20), (512, 12), (650, 0), (750, 0), (784, 0)]:
        report(height, top)
        check(top, height)
        expect(hide).to_be_visible()
    report(797)
    check(0, 797, 160)
    expect(field).not_to_be_focused()

    # Allow for a slower keyboard animation as well. The composer must stay
    # at the bottom throughout and follow the silent correction immediately.
    field.tap()
    report(417)
    for _ in range(6):
        check(380, 417, settled=False)
    report(417, 380, event=None)
    check(380, 417)
    field.blur()
    report(797)
    check(0, 797)

    # Dismissing before the offset settles must not leave a late correction
    # behind. A pinch during the next opening also belongs to the browser.
    field.tap()
    report(417)
    check(380, 417, settled=False)
    field.blur()
    report(417, 380, event=None)
    check(0, 797, 160)
    expect(hide).to_be_hidden()
    report(797)
    check(0, 797)
    field.tap()
    report(417)
    check(380, 417, settled=False)
    report(260, 140, scale=1.5)
    check(0, 797, 256)
    expect(hide).to_be_hidden()

    # Restore the engine's viewport for layout resize and rotation.
    report(None)
    page.clock.resume()
    for width, height in [(390, 417), (797, 390), (390, 797)]:
        page.set_viewport_size({"width": width, "height": height})
        page.wait_for_function("""() => {
            const box = document.querySelector('#body').getBoundingClientRect();
            return box.height > 0 && box.bottom <= innerHeight && box.bottom >= innerHeight - 32;
        }""")
    expect(field).to_have_value("変換中")
    expect(hide).to_be_hidden()
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "keyboard viewport")
