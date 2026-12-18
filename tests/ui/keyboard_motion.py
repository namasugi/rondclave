#!/usr/bin/env python3
"""Replay abrupt and progressive keyboard reports in the real mobile UI.

The native keyboard's visual travel must be verified separately on an
iPhone or iOS Simulator. This suite covers the app-owned viewport motion.
"""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import close_sidebar, open_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    get = page.locator
    page.set_viewport_size({"width": 420, "height": 900})
    e2e.post("chat_create_room", {"name": "Keyboard motion", "client_room_id": "keyboard-motion"})
    page.add_init_script("Object.defineProperty(navigator,'standalone',{value:true,configurable:true})")
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    expect(get("#room")).to_be_visible()
    page.clock.install()

    def install_viewport():
        page.evaluate("""() => {
            window.qaViewport = { height: innerHeight, top: 0, width: innerWidth, scale: 1 };
            Object.defineProperties(visualViewport, {
                height: { get: () => qaViewport.height, configurable: true },
                offsetTop: { get: () => qaViewport.top, configurable: true },
                scale: { get: () => qaViewport.scale, configurable: true },
            });
        }""")

    def report(height, top=0, notify=True):
        page.evaluate("""([height, top, notify]) => {
            Object.assign(qaViewport, {height,top});
            if (notify) visualViewport.dispatchEvent(new Event('resize'));
        }""", [height, top, notify])

    def height(surface):
        return round(get(surface).evaluate("node => node.getBoundingClientRect().height"))

    def pause():
        page.clock.pause_at(page.evaluate("Date.now() / 1000 + 1"))

    def trace(surface, *, shrink):
        # Use Playwright's frame clock to verify actual interpolation, not
        # that some transition registered or the end happened after a delay.
        positions = []
        for _ in range(12):
            page.clock.run_for(28)
            positions.append(height(surface))
        if shrink:
            assert 470 < positions[0] <= 900 and positions[2] < positions[0], positions
            assert all(a >= b for a, b in zip(positions, positions[1:])), positions
            assert positions[-1] == 470, positions
        else:
            assert 470 <= positions[0] < 900 and positions[2] > positions[0], positions
            assert all(a <= b for a, b in zip(positions, positions[1:])), positions
            assert positions[-1] == 900, positions
        assert len(set(positions)) >= 6, positions

    install_viewport()
    pause()
    field = get("#body")
    field.evaluate("e => e.focus()")
    # Genuine, unpanned overlay after the browser fails to send a resize
    # event. The frame sampler must still move the composer into place.
    report(470, notify=False)
    page.clock.run_for(118)  # The possible delayed iOS pan must be ruled out first.
    trace("#app", shrink=True)
    expect(field).to_be_focused()
    field.blur()
    report(900)
    trace("#app", shrink=False)
    page.clock.resume()

    open_sidebar(page)
    pause()
    get("#sidebar-search-toggle").evaluate("e => e.click()")
    expect(get("#filter")).to_be_focused()
    report(470)
    trace("#room-drawer", shrink=True)
    get("#filter").fill("Keep this query")
    get("#filter").blur()
    report(900)
    trace("#room-drawer", shrink=False)
    expect(get("#filter")).to_have_value("Keep this query")
    page.keyboard.press("Escape")
    page.clock.resume()

    page.tap("#add-room")
    expect(get("#create-dialog")).to_be_visible()
    expect(get("#room-name")).not_to_be_focused()
    # The user cannot enter a field during the floating-button flight. Let
    # the real modal reveal settle before freezing the fake viewport clock.
    expect(get("#create[data-surface-launch]")).to_have_count(0)
    expect(get("#room-name")).to_be_visible()
    pause()
    for name in ("#room-name", "#topic"):
        editor = get(name)
        editor.evaluate("e => e.focus()")
        report(470)
        page.clock.run_for(118)
        trace("#create-dialog", shrink=True)
        editor.blur()
        report(900)
        trace("#create-dialog", shrink=False)
        # No intermediate selection/navigation events from either approach.
        expect(get("#create-dialog")).to_be_visible()
    page.clock.resume()
    page.tap("#cancel-room")
    expect(get("#create-dialog")).to_be_hidden()

    page.tap("#sidebar-manage")
    expect(get("#management")).to_be_visible()
    page.tap("#edit-profile")
    expect(get("#profile-name")).to_be_focused()
    pause()
    report(470)
    trace("#management", shrink=True)
    # A multi-frame, browser-led close must advance immediately with every
    # intermediate sample, and not be followed by a second animation.
    get("#profile-name").blur()
    for size in (526, 680, 794, 871, 900):
        report(size)
        page.clock.run_for(32)
        assert height("#management") == size, size
    name = get("#profile-name")
    name.evaluate("e => e.focus()")
    report(470)
    trace("#management", shrink=True)
    name.blur()
    report(900)
    page.clock.run_for(80)
    assert 470 < height("#management") < 900
    get("#profile-handle").evaluate("e => e.focus()")
    page.clock.run_for(16)
    # Refocus cancels the outgoing motion, so a later close cannot act on
    # the now-active input or overwrite its new viewport.
    assert height("#management") == 900
    report(495)
    page.clock.run_for(400)
    assert height("#management") == 495
    expect(get("#profile-handle")).to_be_focused()
    page.emulate_media(reduced_motion="reduce")
    page.wait_for_function("matchMedia('(prefers-reduced-motion: reduce)').matches")
    get("#profile-handle").blur()
    report(900)
    page.clock.run_for(32)
    assert height("#management") == 900
    page.clock.resume()
    page.tap("#close-manage")
    close_sidebar(page)
    expect(get("#room")).to_be_visible()


if __name__ == "__main__":
    run(exercise, "app keyboard motion")
