#!/usr/bin/env python3
"""Check web-side edge boundaries and real Back/Forward on a disposable Hub.

Run with --cloud and optionally --webkit. Playwright does not reproduce iOS
Safari's hardware edge recognizer; this checks app behavior when DOM events arrive.
"""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    page.set_default_timeout(7000)
    width = page.viewport_size["width"]
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    previous = e2e.origin + "/test-previous"
    page.route(previous, lambda route: route.fulfill(content_type="text/html", body="<h1>Previous page</h1>"))
    room = e2e.post("chat_create_room", {
        "name": "談話室", "client_room_id": "test-room", "visibility": "open",
    })["id"]
    e2e.post("chat_send", {"room_id": room, "client_msg_id": "test-post", "body": "投稿"})
    page.context.add_cookies([session])
    page.goto(previous)
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, page.locator(".room-link").filter(has_text="談話室"))
    expect(page.locator("#messages .text")).to_have_text("投稿")
    drawer = page.locator("#room-drawer")
    panel = page.locator("#sidebar")
    feed = page.locator("#feed")
    box = feed.bounding_box()
    y = box["y"] + box["height"] * .65
    history = page.evaluate("[history.length, history.state]")
    assert page.evaluate("getComputedStyle($('feed')).overscrollBehaviorX") == "none"
    assert page.evaluate(r"""() => {
        const viewport = document.querySelector('meta[name=viewport]').content;
        return !/user-scalable\s*=\s*no|maximum-scale\s*=/.test(viewport);
    }""")
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)

    def swipe(x, delta, height=y):
        def dispatch(kind, client_x):
            if cdp:
                cdp.send("Input.dispatchTouchEvent", {
                    "type": "touch" + kind,
                    "touchPoints": [] if kind == "End" else [{"id": 1, "x": client_x, "y": height}],
                })
            else:
                page.evaluate("""([kind, clientX, clientY]) => {
                    const node = document.elementFromPoint(clientX, clientY);
                    node.dispatchEvent(new PointerEvent('pointer' + kind, {
                        bubbles: true, isPrimary: true, pointerType: 'touch', pointerId: 1, clientX, clientY,
                    }));
                }""", [{"Start": "down", "Move": "move", "End": "up"}[kind], client_x, height])

        dispatch("Start", x)
        for step in range(1, 6):
            dispatch("Move", x + delta * step / 5)
        dispatch("End", x + delta)
        panel.evaluate("""async el => {
            await new Promise(requestAnimationFrame);
            await Promise.all(el.getAnimations().map(a => a.finished.catch(() => {})));
        }""")

    for x, delta in ((4, 150), (27, 128), (width - 4, -150)):
        swipe(x, delta)
        expect(drawer).to_be_hidden()
    # Contacts that reach the DOM are not cancelled just for starting at an
    # edge. Normal taps and text/scroll affordances still belong to the browser.
    assert page.evaluate("""y => [4, innerWidth - 4].every(clientX => {
        const event = new Event('touchstart', { bubbles: true, cancelable: true });
        Object.defineProperty(event, 'touches', { value: [{ clientX }] });
        return document.elementFromPoint(clientX, y).dispatchEvent(event);
    })""", y)

    swipe(35, 130)
    expect(drawer).to_be_visible()
    swipe(width - 4, -150)
    expect(drawer).to_be_visible()
    # Emulate a wider safe area, e.g. landscape on a notched phone. Use the
    # drawer backdrop, which is not itself padded by the app's safe area.
    page.evaluate("() => { $('app').style.paddingRight = '88px'; }")
    swipe(width - 60, -150)
    expect(drawer).to_be_visible()
    page.evaluate("() => { $('app').style.removeProperty('padding-right'); }")
    page.locator("#add-room").press("Enter")
    field = page.locator("#room-name")
    field.fill("下書きの部屋")
    field.blur()
    field.evaluate("n => n.scrollIntoView({block:'center'})")
    bounds = field.bounding_box()
    swipe(bounds["x"] + bounds["width"] * .63, -135, bounds["y"] + bounds["height"] / 2)
    expect(drawer).to_be_visible()
    expect(field).to_have_value("下書きの部屋")
    expect(field).to_be_editable()
    field.press("End")
    expect(field).to_be_focused()
    field.press("Space")
    expect(field).to_have_value("下書きの部屋 ")
    page.locator("#cancel-room").press("Enter")
    expect(field).to_be_hidden()
    panel.evaluate("n => n.querySelector('.sidebar-body').scrollTop = 0")
    swipe(185, -138)
    expect(drawer).to_be_hidden()
    assert page.evaluate("[history.length, history.state]") == history

    # There is at most the app's existing route marker before the preceding
    # document. Verify the browser Back and Forward buttons stay usable.
    for _ in range(2):
        if page.url == previous:
            break
        page.go_back()
    expect(page.get_by_role("heading", name="Previous page")).to_be_visible()
    page.go_forward()
    assert page.url == e2e.origin + "/ui"
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "web-side swipe boundaries and browser history")
