#!/usr/bin/env python3
"""Room name typography and landmark on the real room-info page."""
import os
from pathlib import Path
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import open_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    short = "窓辺の談話室"
    long = "夜明け前に今週の読書記録を持ち寄って語り合う静かな談話室 " + "archive" * 5
    for index, name in enumerate((short, long)):
        e2e.post("chat_create_room", {
            "name": name, "topic": "資料や気になった一節を持ち寄ります。",
            "visibility": "private", "client_room_id": "heading-" + str(index),
        })
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    info = get("#room-info")
    expect(get("#app")).to_be_visible()
    shot_dir = os.environ.get("RONDCLAVE_ROOM_HEADING_SHOTS")
    engine = "webkit" if "--webkit" in sys.argv else "chromium"

    for name, width, height, theme in [
        (short, 390, 780, "light"), (long, 320, 568, "dark"), (long, 1260, 840, "light"),
    ]:
        page.set_viewport_size({"width": width, "height": height})
        page.emulate_media(color_scheme=theme)
        open_sidebar(page)
        sidebar_tap(page, get(".room-link").filter(has_text=name))
        expect(get("#title")).to_have_text(name)
        before = get("#title").evaluate("e => getComputedStyle(e).fontSize")
        get("#peek-mobile").tap()
        expect(get("#close-info")).to_be_focused()
        info.evaluate("el => Promise.allSettled(el.getAnimations().map(a => a.finished))")
        expect(page.get_by_role("main", name=name, exact=True)).to_be_visible()
        heading = info.get_by_role("heading", name=name, level=1, exact=True)
        expect(heading).to_be_visible()
        expect(info.get_by_role("heading", name="テーブルの情報", exact=True)).to_have_count(0)
        expect(info.get_by_text(name, exact=True)).to_have_count(1)
        expect(info.get_by_role("heading", name="参加者", exact=True)).to_be_visible()
        expect(info.locator(".room-sketch")).to_be_visible()
        geometry = heading.evaluate("""el => {
            const r = el.getBoundingClientRect(), style = getComputedStyle(el);
            const range = document.createRange();
            range.selectNodeContents(el);
            const ink = Array.from(range.getClientRects(), x => [x.left, x.right, x.top, x.bottom]);
            const room = el.closest('#room-info');
            const sketch = room.querySelector('.room-sketch').getBoundingClientRect();
            return {
                left:r.left, right:r.right, top:r.top, bottom:r.bottom,
                font:parseFloat(style.fontSize), line:parseFloat(style.lineHeight),
                overflow:room.scrollWidth - room.clientWidth, ink, sketchBottom:sketch.bottom,
            };
        }""")
        settings_size = get("#settings-title").evaluate("e => parseFloat(getComputedStyle(e).fontSize)")
        assert abs(geometry["font"] - settings_size) <= 2, geometry
        assert geometry["overflow"] <= 1, geometry
        assert geometry["ink"] and all(
            left >= geometry["left"] - 1 and right <= geometry["right"] + 1
            and top >= geometry["top"] - 2 and bottom <= geometry["bottom"] + 2
            for left, right, top, bottom in geometry["ink"]
        ), geometry
        if width == 320:
            assert geometry["bottom"] - geometry["top"] >= 2 * geometry["line"] - 1, geometry
            # A long name uses the full width beneath the sketch on a small screen.
            assert geometry["right"] - geometry["left"] >= width - 40, geometry
            assert geometry["sketchBottom"] <= geometry["top"] + 3, geometry
        if shot_dir:
            page.screenshot(path=Path(shot_dir) / f"{engine}-{width}-{theme}.png", animations="disabled")
        get("#close-info").tap()
        expect(info).to_be_hidden()
        expect(get("#peek-mobile")).to_be_focused()
        expect(get("#title")).to_have_text(name)
        expect(get("#title")).to_have_css("font-size", before)


if __name__ == "__main__":
    run(exercise, "room-info heading and wrapping")
