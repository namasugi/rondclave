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
    assert page.evaluate(
        "getComputedStyle(document.getElementById('feed')).overscrollBehaviorX"
    ) == "none"
    assert page.evaluate(r"""() => {
        const viewport = document.querySelector('meta[name=viewport]').content;
        return !/user-scalable\s*=\s*no|maximum-scale\s*=/.test(viewport);
    }""")
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)

    def swipe(x, delta, height=y, drift=False):
        def dispatch(kind, client_x, height=height):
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
        if drift:
            dispatch("Move", x + (2 if delta > 0 else -2), height + 11)
        for step in range(1, 6):
            dispatch("Move", x + delta * step / 5)
        dispatch("End", x + delta)
        panel.evaluate("""async el => {
            await new Promise(requestAnimationFrame);
            await Promise.all(el.getAnimations().map(a => a.finished.catch(() => {})));
        }""")

    for x, delta in ((3, 150), (7, 128), (width - 3, -150)):
        swipe(x, delta)
        expect(drawer).to_be_hidden()
    # Only cancellable starts at the outer edge are suppressed.
    assert page.evaluate("""y => [3, innerWidth - 3].every(clientX => {
        const event = new Event('touchstart', { bubbles: true, cancelable: true });
        Object.defineProperty(event, 'touches', { value: [{ clientX }] });
        return !document.elementFromPoint(clientX, y).dispatchEvent(event);
    })""", y)

    swipe(9, 130)
    expect(drawer).to_be_visible()
    swipe(width - 3, -150)
    expect(drawer).to_be_visible()
    # Emulate a wider safe area, e.g. landscape on a notched phone. Use the
    # drawer backdrop, which is not itself padded by the app's safe area.
    page.evaluate("() => { document.getElementById('app').style.paddingRight = '88px'; }")
    swipe(width - 60, -150)
    expect(drawer).to_be_visible()
    page.evaluate("() => { document.getElementById('app').style.removeProperty('padding-right'); }")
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
    field.evaluate("n => n.setSelectionRange(n.value.length, n.value.length)")
    field.press("Space")
    expect(field).to_have_value("下書きの部屋 ")
    page.locator("#cancel-room").press("Enter")
    expect(field).to_be_hidden()
    panel.evaluate("n => n.querySelector('.sidebar-body').scrollTop = 0")
    swipe(width - 9, -138)
    expect(drawer).to_be_hidden()
    opener = page.locator("#open-drawer")
    opener.tap()
    expect(drawer).to_be_visible()
    page.locator("#drawer-fold").tap()
    expect(drawer).to_be_hidden()
    expect(opener).to_be_focused()
    expect(opener).to_have_css("outline-style", "none")
    opener.press("Enter")
    expect(drawer).to_be_visible()
    page.keyboard.press("Escape")
    expect(drawer).to_be_hidden()
    expect(opener).to_be_focused()
    expect(opener).to_have_css("outline-style", "solid")

    for w in (320, 430):
        page.set_viewport_size({"width": w, "height": 700})
        swipe(9, 130, 300, drift=not cdp)
        expect(drawer).to_be_visible()
        swipe(w - 9, -130, 300, drift=not cdp)
        expect(drawer).to_be_hidden()

    # Both saved views use the same drawer gesture even on a tappable result.
    for view, row in (("mentions", ".mention-hit"), ("bookmarks", ".saved-hit")):
        page.route("**/api/chat_" + view, lambda route: route.fulfill(json={"messages": [{
            "room_id": room, "room_name": "談話室", "seq": 1, "body": "投稿",
            "created_at": 1700000000, "author": {"id": "owner", "display_name": "Owner"},
        }]}))
        opener.tap()
        sidebar_tap(page, "#open-" + view)
        expect(drawer).to_be_hidden()
        heading = page.locator("#" + view + " h1")
        expect(heading).to_be_focused()
        expect(heading).to_have_css("outline-style", "none")
        hit = page.locator(row).first
        expect(hit).to_be_visible()
        rect = hit.bounding_box()
        line = rect["y"] + rect["height"] / 2
        swipe(65, 35, line)
        expect(drawer).to_be_hidden()
        expect(hit).to_be_visible()
        swipe(65, 145, line)
        expect(drawer).to_be_visible()
        page.locator("#open-" + view).press("Enter")
        expect(drawer).to_be_hidden()
        expect(heading).to_be_focused()
        expect(heading).to_have_css("outline-style", "solid")
        expect(hit).to_be_visible()

    assert page.evaluate("[history.length, history.state]") == history

    # No artificial route markers, and no navigation trap.
    page.go_back()
    expect(page.get_by_role("heading", name="Previous page")).to_be_visible()
    page.go_forward()
    assert page.url == e2e.origin + "/ui"
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "web-side swipe boundaries and browser history")
