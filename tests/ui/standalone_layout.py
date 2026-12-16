#!/usr/bin/env python3
"""Synthetic notch layout. Run with [--cloud] [--webkit]; not an iOS device test."""
import sys

from playwright.sync_api import Error, expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from ui.passkey_fixture import close_sidebar, open_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    get = page.locator
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)
    room = e2e.post("chat_create_room", {"name": "窓辺", "client_room_id": "safe-area"})["id"]
    e2e.post("chat_send", {"room_id": room, "client_msg_id": "sample", "body": "のんびり話す"})

    def inset(px):
        if cdp:
            try:
                cdp.send("Emulation.setSafeAreaInsetsOverride", {"insets": {
                    "top": px, "right": 0, "bottom": 34, "left": 0}})
                return
            except Error as err:
                if "wasn't found" not in str(err):
                    raise
        # WebKit's desktop automation cannot emulate the iPhone system chrome.
        page.evaluate("""top => {
            document.documentElement.style.setProperty('--safe-top', top + 'px');
            document.documentElement.style.setProperty('--bottom', '34px');
        }""", px)

    def top_padding(selector, px):
        expect(get(selector)).to_have_css("padding-top", f"{px}px")

    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    expect(get('meta[name="apple-mobile-web-app-status-bar-style"]')).to_have_count(0)
    expect(get("#welcome")).to_be_visible()

    for width, height, top, theme, canvas in (
        (320, 568, 0, "light", "rgb(248, 249, 249)"),
        (390, 844, 47, "dark", "rgb(24, 26, 28)"),
        (420, 900, 68, "light", "rgb(248, 249, 249)"),
    ):
        page.set_viewport_size({"width": width, "height": height})
        page.emulate_media(color_scheme=theme)
        inset(top)
        top_padding("#app", top)
        expect(get("#app")).to_have_css("background-color", canvas)
        assert get("#app").bounding_box()["width"] == width
        assert top <= get("#open-drawer").bounding_box()["y"] < top + 16
        open_sidebar(page)
        top_padding("#room-drawer #sidebar", top)
        drawer_box = get("#room-drawer #sidebar").bounding_box()
        tools_box = get("#sidebar-tools").bounding_box()
        assert drawer_box["width"] == width
        assert abs(drawer_box["y"] + drawer_box["height"] - tools_box["y"] - tools_box["height"] - 44) <= 1
        # The top layer should use the same inset once, not stack over the app's inset.
        for selector in ("#home", "#bell", "#refresh", "#drawer-fold"):
            assert top <= get(selector).bounding_box()["y"] < top + 26, selector
        page.tap("#bell")
        expect(get("#notifications")).to_be_visible()
        assert get("#inbox-grip").bounding_box()["y"] >= top
        page.tap("#close-inbox")
        expect(get("#notifications")).to_be_hidden()
        close_sidebar(page)
        sidebar_tap(page, ".room-link")
        layout(page, width, height)
        assert get("#body").bounding_box()["y"] > top + 44
        expect(get("#composer")).to_have_css("padding-bottom", "44px")
        app = get("#app").bounding_box()
        line = get("#composer .write-line").bounding_box()
        assert abs(app["y"] + app["height"] - line["y"] - line["height"] - 44) <= 1
        open_sidebar(page)
        page.tap("#home")
        expect(get("#welcome")).to_be_visible()
        expect(get("#room-drawer")).to_be_hidden()


if __name__ == "__main__":
    run(exercise, "safe-area layout")
