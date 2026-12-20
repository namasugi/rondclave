#!/usr/bin/env python3
"""Room selection draws on the current face before navigation starts."""
import os
from pathlib import Path
from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import open_sidebar


def exercise(page, session):
    page.set_default_timeout(8000)
    errors, reads = [], []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on("request", lambda req: reads.append(req.post_data_json["room_id"])
            if req.url.endswith("/api/chat_read") else None)
    names = ["編集室", "窓辺", "紙の地図"]
    ids = [e2e.post("chat_create_room", {"name": name, "client_room_id": str(i)})["id"]
           for i, name in enumerate(names)]
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    rooms = [get(".room-link").filter(has_text=name) for name in names]
    drawer, panel, title = get("#room-drawer"), get("#sidebar"), get("#title")
    drawing = get(".selected-stroke.drawing")
    settled = get("#rooms .room-link[aria-current] .selected-stroke:not(.drawing)")
    shots = os.environ.get("RCLV_INK_SHOTS")

    def assert_mark(mark, variant, shot=False):
        expect(mark).to_have_attribute("aria-hidden", "true")
        expect(mark.locator("use")).to_have_attribute("href", "#" + variant)
        width, height, clip, label = mark.evaluate("""mark => {
            const box = mark.firstElementChild.getBBox();
            return [box.width, box.height, mark.clientWidth, mark.parentElement.clientWidth];
        }""")
        assert width > 20 and height > 1 and 0 < clip <= min(label, 104), (width, height, clip, label)
        if shot and shots:
            mark.locator("xpath=../..").screenshot(path=str(Path(shots) / (variant + ".png")))
    # Pause the live animation after a real tap rather than guessing tap timing.
    page.evaluate("""() => {
      window.holdInk = true;
      window.inkRandom = 0;
      Math.random = () => inkRandom;
      window.addEventListener('click', e => {
        if (!e.target.closest('.room-link, .sidebar-hit')) return;
        window.ink = document.querySelector('.selected-stroke.drawing')?.getAnimations()[0];
        if (holdInk) ink?.pause();
      });
    }""")
    page.evaluate("""() => {
      window.roomReveals = [];
      const title = document.getElementById('title');
      const observer = new MutationObserver(() => {
        const label = title.querySelector('.room-title-label[data-title-ink]');
        const ink = label?.getAnimations()[0];
        if (!ink || roomReveals.includes(ink)) return;
        roomReveals.push(ink);
        // Preserve the opening frame for exact geometry and easing assertions.
        if (roomReveals.length === 1) ink.pause();
      });
      observer.observe(title, {subtree:true, childList:true, attributes:true,
                               attributeFilter:['data-title-ink']});
    }""")
    rooms[0].tap()
    pen = rooms[0].locator(".selected-stroke.drawing")
    expect(pen).to_be_visible()
    assert_mark(pen, "underline")
    clips = page.evaluate("""async () => {
      await ink.ready;
      const mark = ink.effect.target;
      return [0, .4, .97].map(p => {
        ink.currentTime = p * ink.effect.getTiming().duration;
        return getComputedStyle(mark).clipPath;
      });
    }""")
    assert len(set(clips)) == 3 and "100%" in clips[0] and "100%" not in clips[2], clips
    expect(get("#split")).to_have_attribute("data-page", "welcome")
    assert panel.bounding_box()["x"] == 0 and not reads
    # Changing the selection supersedes a pending tap. The old room is never read.
    page.evaluate("() => {inkRandom = .99}")
    rooms[1].tap()
    expect(pen).to_have_count(0)
    assert_mark(drawing, "underline-dry")
    same = page.evaluate_handle("() => ink")
    keyed_row = rooms[1].element_handle()
    # A server-driven list repaint keeps the same pen and running animation.
    e2e.post("chat_create_room", {"name": "新着", "client_room_id": "repaint"})
    page.evaluate("() => window.RondclaveUi.refresh()")
    expect(get("#rooms")).to_contain_text("新着")
    assert rooms[1].evaluate("(row, existing) => row === existing", keyed_row)
    assert_mark(drawing, "underline-dry")
    assert same.evaluate("animation => animation.effect.target === document.querySelector('.drawing')")
    rooms[1].tap()
    assert same.evaluate("animation => animation === ink")
    page.evaluate("() => ink.finish()")
    expect(drawer).to_be_hidden()
    expect(title).to_have_text(names[1])
    assert reads == [ids[1]], reads
    page.wait_for_function("roomReveals.length === 1")
    expect(title).to_have_accessible_name(names[1])
    edges = page.evaluate("""async () => {
      const ink = roomReveals[0];
      await ink.ready;
      const label = ink.effect.target;
      return [0, .5, .98].map(ratio => {
        ink.currentTime = ratio * ink.effect.getTiming().duration;
        const css = getComputedStyle(label);
        return [parseFloat(css.maskPosition), label.getBoundingClientRect().left, +css.opacity];
      });
    }""")
    assert edges[0][0] > edges[1][0] > edges[2][0], edges
    assert edges[0][1] == edges[1][1] == edges[2][1], edges
    assert edges[0][2] < edges[1][2] < edges[2][2], edges
    page.evaluate("roomReveals[0].finish()")
    expect(title.locator("[data-title-ink]")).to_have_count(0)
    get("#body").fill("下書き")
    get("#body").blur()
    open_sidebar(page)
    assert_mark(settled, "underline-dry", shot=True)
    # Selecting the current room still draws, but keeps the draft and feed.
    page.evaluate("() => {inkRandom = 0}")
    rooms[1].press("Enter")
    assert_mark(drawing, "underline")
    page.evaluate("() => ink.finish()")
    expect(drawer).to_be_hidden()
    expect(get("#body")).to_have_value("下書き")
    assert reads == [ids[1]], reads
    page.wait_for_function("roomReveals.length === 2")
    open_sidebar(page)
    assert_mark(settled, "underline", shot=True)
    page.evaluate("() => {inkRandom = .99}")
    rooms[2].tap()
    assert_mark(drawing, "underline-dry")
    page.keyboard.press("Escape")
    expect(drawer).to_be_hidden()
    expect(title).to_have_text(names[1])
    expect(get(".selected-stroke.drawing")).to_have_count(0)
    open_sidebar(page)
    assert_mark(settled, "underline")
    rooms[2].tap()
    assert_mark(drawing, "underline-wave")
    page.evaluate("() => ink.finish()")
    expect(drawer).to_be_hidden()
    expect(title).to_have_text(names[2])
    page.emulate_media(color_scheme="dark", reduced_motion="reduce")
    page.set_viewport_size({"width": 320, "height": 780})
    open_sidebar(page)
    assert_mark(settled, "underline-wave", shot=True)
    page.evaluate("() => {window.holdInk = false; inkRandom = .45}")
    rooms[0].tap()
    assert page.evaluate("() => !ink && !document.querySelector('#room-drawer').open")
    expect(title).to_have_text(names[0])
    open_sidebar(page)
    assert_mark(settled, "underline-sweep", shot=True)
    tiles = get("#rooms .room-tile")
    order = tiles.evaluate_all("rows => rows.map(row => row.dataset.roomId)")
    tiles.first.locator(".room-link").press("Alt+ArrowDown")
    assert tiles.evaluate_all("rows => rows.map(row => row.dataset.roomId)") == [order[1], order[0], *order[2:]]
    assert_mark(settled, "underline-sweep")

    # Search results draw the variant before navigating; return to the normal
    # room list to verify the settled mark is the one just drawn in search.
    page.emulate_media(reduced_motion="no-preference")
    get("#sidebar-search-toggle").tap()
    field = get("#filter")
    field.fill(names[1])
    field.press("Enter")
    hits = get(".sidebar-hit")
    expect(hits).to_have_count(1)
    page.evaluate("() => {holdInk = true; inkRandom = .99}")
    hits.tap()
    assert_mark(drawing, "underline-dry")
    page.evaluate("() => ink.finish()")
    expect(drawer).to_be_hidden()
    expect(title).to_have_text(names[1])
    open_sidebar(page)
    expect(get("#rooms")).to_be_visible()
    assert_mark(settled, "underline-dry")
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "room selection")
