#!/usr/bin/env python3
"""Room selection draws on the current face before navigation starts."""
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
    # Pause the live animation after a real tap rather than guessing tap timing.
    page.evaluate("""() => {
      window.holdInk = true;
      window.addEventListener('click', e => {
        if (!e.target.closest('.room-link, .sidebar-hit')) return;
        window.ink = document.querySelector('.selected-stroke.drawing')?.getAnimations()[0];
        if (holdInk) ink?.pause();
      });
    }""")
    rooms[0].tap()
    pen = rooms[0].locator(".selected-stroke.drawing")
    expect(pen).to_be_visible()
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
    rooms[1].tap()
    expect(pen).to_have_count(0)
    expect(rooms[1].locator(".selected-stroke.drawing")).to_be_visible()
    same = page.evaluate_handle("() => ink")
    rooms[1].tap()
    assert same.evaluate("animation => animation === ink")
    page.evaluate("() => ink.finish()")
    expect(drawer).to_be_hidden()
    expect(title).to_have_text(names[1])
    assert reads == [ids[1]], reads
    get("#body").fill("下書き")
    get("#body").blur()
    open_sidebar(page)
    # Selecting the current room still draws, but keeps the draft and feed.
    rooms[1].press("Enter")
    expect(rooms[1].locator(".selected-stroke.drawing")).to_be_visible()
    page.evaluate("() => ink.finish()")
    expect(drawer).to_be_hidden()
    expect(get("#body")).to_have_value("下書き")
    assert reads == [ids[1]], reads
    open_sidebar(page)
    rooms[2].tap()
    page.keyboard.press("Escape")
    expect(drawer).to_be_hidden()
    expect(title).to_have_text(names[1])
    expect(get(".selected-stroke.drawing")).to_have_count(0)
    page.evaluate("() => {window.holdInk = false}")
    open_sidebar(page)
    rooms[2].tap()
    expect(drawer).to_be_hidden()
    expect(title).to_have_text(names[2])
    page.emulate_media(reduced_motion="reduce")
    open_sidebar(page)
    rooms[0].tap()
    assert page.evaluate("() => !ink && !document.querySelector('#room-drawer').open")
    expect(title).to_have_text(names[0])
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "room selection")
