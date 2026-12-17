#!/usr/bin/env python3
"""Shared control geometry through room navigation. Run with [--cloud] [--webkit]."""
import os
from pathlib import Path
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from ui.passkey_fixture import open_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    shot_dir = os.environ.get("RONDCLAVE_HEADER_SHOTS")
    room = e2e.post("chat_create_room", {
        "name": "窓辺の小さな談話室", "client_room_id": "float-controls", "topic": "画面の表示確認",
    })["id"]
    e2e.post("chat_send", {"room_id": room, "client_msg_id": "sample", "body": "机のそばに椅子を置きました。"})
    page.add_init_script("Object.defineProperty(navigator,'standalone',{value:true,configurable:true})")
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    expect(get("#app")).to_be_visible()

    def geometry(selector, y=None):
        control = get(selector)
        expect(control).to_be_visible()
        box = control.bounding_box()
        assert (box["width"], box["height"]) == (44, 44), (selector, box)
        if y is not None:
            assert abs(y - box["y"]) < 1, (selector, box, y)
        svg = control.locator("svg").bounding_box()
        assert (svg["width"], svg["height"]) == (23, 23), (selector, svg)
        expect(control).to_have_css("border-top-width", "0px")
        expect(control).to_have_css("border-radius", "50%")
        assert control.evaluate("""e => {
            const b = e.getBoundingClientRect();
            return e.contains(document.elementFromPoint(b.x + b.width / 2, b.y + b.height / 2));
        }"""), selector
        return box

    def shot(label):
        if shot_dir:
            engine = "webkit" if "--webkit" in sys.argv else "chromium"
            page.screenshot(path=Path(shot_dir) / f"{engine}-{label}.png", animations="disabled")

    for width, height, inset, theme in [(390, 844, 47, "light"), (320, 568, 0, "dark")]:
        page.set_viewport_size({"width": width, "height": height})
        page.emulate_media(color_scheme=theme)
        page.evaluate("(n) => document.documentElement.style.setProperty('--safe-top', n + 'px')", inset)
        open_sidebar(page)
        expect(get("#bell")).to_have_accessible_name("お知らせ")
        expect(get("#pending-count")).to_be_hidden()
        for name in ("#bell", "#refresh", "#drawer-fold"):
            last = geometry(name, inset + 8)
        assert last["x"] == width - 54
        assert get("#home").bounding_box()["x"] + get("#home").bounding_box()["width"] < get("#bell").bounding_box()["x"]
        shot(f"{theme}-sidebar")
        page.tap("#bell")
        expect(get("#notifications")).to_be_visible()
        get("#inbox-card").evaluate("e => Promise.allSettled(e.getAnimations().map(a => a.finished))")
        card, source = get("#inbox-card").bounding_box(), get("#bell").bounding_box()
        assert abs(card["y"] - source["y"]) < 1 and card["y"] >= inset + 7, (card, source)
        assert card["y"] + card["height"] > source["y"] + source["height"], (card, source)
        page.tap("#close-inbox")
        expect(get("#notifications")).to_be_hidden()
        expect(get("#bell")).to_be_focused()
        page.tap("#drawer-fold")
        expect(get("#room-drawer")).to_be_hidden()
        expect(get("#welcome")).to_be_visible()
        home_button = geometry("#open-drawer", inset + 8)
        assert home_button["x"] == 10
        expect(get("#open-drawer")).to_have_css("outline-style", "none")
        shot(f"{theme}-welcome")
        sidebar_tap(page, ".room-link")
        expect(get("#title")).to_have_text("窓辺の小さな談話室")
        layout(page, width, height)
        assert geometry("#open-drawer", inset + 8) == home_button
        assert geometry("#peek-mobile", inset + 8) == last
        shot(f"{theme}-conversation")
        page.tap("#peek-mobile")
        expect(get("#close-info")).to_be_focused()
        get("#room-info").evaluate("e => Promise.allSettled(e.getAnimations().map(a => a.finished))")
        assert geometry("#close-info", inset + 8) == home_button
        shot(f"{theme}-room-info")
        page.tap("#close-info")
        expect(get("#room-info")).to_be_hidden()
        expect(get("#peek-mobile")).to_be_focused()
        open_sidebar(page)
        page.tap("#home")
        expect(get("#room-drawer")).to_be_hidden()

    page.set_viewport_size({"width": 1240, "height": 880})
    page.emulate_media(color_scheme="light")
    expect(get("#sidebar")).to_be_visible()
    expect(get("#open-drawer")).to_be_hidden()
    expect(get("#drawer-fold")).to_be_hidden()
    geometry("#bell", 8)
    geometry("#refresh", 8)
    page.click(".room-link")
    expect(get("#title")).to_have_text("窓辺の小さな談話室")
    layout(page, 1240, 880)
    geometry("#peek-mobile", 8)
    shot("desktop-conversation")
    page.click("#peek-mobile")
    expect(get("#close-info")).to_be_focused()
    get("#room-info").evaluate("e => Promise.allSettled(e.getAnimations().map(a => a.finished))")
    assert geometry("#close-info", 8)["x"] == get("main").bounding_box()["x"] + 10
    shot("desktop-room-info")


if __name__ == "__main__":
    run(exercise, "floating header controls")
