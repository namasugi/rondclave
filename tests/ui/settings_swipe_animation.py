#!/usr/bin/env python3
"""Exercise the settings back gesture and sample real rendered frames."""
import sys
import time

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    for i in range(4):
        room = e2e.post("chat_create_room", {
            "name": f"アーカイブ {i}", "visibility": "private", "client_room_id": f"motion-{i}",
        })
        version = next(r["room_version"] for r in e2e.post("chat_list_rooms") if r["id"] == room["id"])
        e2e.post("admin_archive_room", {
            "room_id": room["id"], "archived": True, "expected_version": version,
        })
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    page.emulate_media(reduced_motion="no-preference")
    get = page.locator
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)
    dialog, card = get("#management"), get("#manage-card")
    parent, child = get("#settings"), get("#settings-archive")
    title, back_trigger = get("#settings-title"), get("#open-settings-archive")

    def idle():
        card.evaluate("""node => Promise.allSettled(node.getAnimations({subtree:true}).map(a => a.finished))""")

    def open_child():
        back_trigger.tap()
        expect(dialog).to_have_accessible_name("アーカイブ")
        expect(child.locator(".archived-room")).to_have_count(4)
        expect(title).to_be_focused()
        idle()

    def start(node):
        box = node.bounding_box()
        x, y = box["x"] + box["width"] * .28, box["y"] + box["height"] * .5
        state = {"x": x, "y": y, "time": time.time()}
        touch(state, "Start")
        return state

    def touch(state, kind, dx=0, dy=0):
        x, y = state["x"] + dx, state["y"] + dy
        if cdp:
            cdp.send("Input.dispatchTouchEvent", {
                "type": "touch" + kind, "timestamp": state["time"],
                "touchPoints": [{"x": x, "y": y}] if kind in ("Start", "Move") else [],
            })
            state["time"] += .05
        else:
            # WebKit Playwright exposes no native touch-drag API. Replay the
            # touch stream at one target; sample real WebKit's rendered frames.
            page.evaluate("""([kind,x,y]) => {
                if (kind === 'Start') window.uiSwipeTarget = document.elementFromPoint(x,y);
                const e = new TouchEvent('touch' + kind.toLowerCase(), {bubbles:true,cancelable:true});
                const p = {clientX:x,clientY:y}, release = /End|Cancel/.test(kind);
                Object.defineProperties(e, {touches:{value:release?[]:[p]},changedTouches:{value:[p]}});
                window.uiSwipeTarget.dispatchEvent(e);
                if (release) delete window.uiSwipeTarget;
            }""", [kind, x, y])

    def track_settle(event):
        card.evaluate("""(node,kind) => {
            window.uiSwipeFrames = null;
            window.uiSwipeInk = [];
            node.addEventListener(kind, () => {
                const frames = [], page = document.querySelector('#settings-archive');
                const take = () => frames.push([page.hidden, page.getBoundingClientRect().left,
                    [...node.querySelectorAll('.settings-title-ink')].map(ink => ink.textContent),
                    node.querySelector('.settings-leading-ink use')?.getAttribute('href') ?? null]);
                const takeInk = () => {
                    const mark = node.querySelector('.settings-leading-ink > svg');
                    const label = [...node.querySelectorAll('.settings-title-ink')].find(n => n.textContent === '設定');
                    if (mark && label) {
                        window.uiSwipeInk.push([+getComputedStyle(mark).opacity, +getComputedStyle(label).opacity]);
                    }
                };
                take();
                const anims = node.getAnimations({subtree: true})
                    .filter(a => a.playState === 'running')
                    .map(a => ({a, end: Number(a.effect?.getComputedTiming().endTime)}))
                    .filter(({end}) => Number.isFinite(end) && end > 0);
                if (!anims.length) {
                    window.uiSwipeFrames = frames;
                    return;
                }
                for (const {a} of anims) {
                    a.pause();
                    a.currentTime = 0;
                }
                takeInk();
                const maxDur = Math.max(...anims.map(({end}) => end));
                const step = Math.min(8, maxDur / 20);
                for (let t = step; t < maxDur; t += step) {
                    for (const {a, end} of anims) a.currentTime = Math.min(t, end);
                    take();
                    takeInk();
                }
                for (const {a, end} of anims) a.currentTime = end;
                take();
                takeInk();
                for (const {a, end} of anims) {
                    a.currentTime = Math.max(0, end - 1);
                    a.play();
                }
                window.uiSwipeFrames = frames;
            }, {once:true});
        }""", event)

    def ordered_frames(previous_x, *, forward):
        page.wait_for_function("() => window.uiSwipeFrames")
        frames = page.evaluate("window.uiSwipeFrames")
        assert frames[0][0] is False, frames  # the outgoing child stays painted on release
        assert abs(frames[0][1] - previous_x) < 3, frames
        if forward:
            assert any(not hidden and x > previous_x + 2 for hidden, x, _, _ in frames[1:]), frames
            assert frames[0][2:] == [["アーカイブ", "設定"], "#options"], frames
        else:
            assert any(not hidden and x < previous_x - 2 for hidden, x, _, _ in frames[1:]), frames
            assert frames[0][2:] == [["アーカイブ", "設定"], "#options"], frames
        idle()
        ink = page.evaluate("window.uiSwipeInk")
        if forward:
            glyph_on = next(i for i, (g, t) in enumerate(ink) if g > .10)
            title_on = next(i for i, (g, t) in enumerate(ink) if t > .10)
            assert glyph_on < title_on and ink[title_on][0] >= .98, ink
        else:
            assert ink and all(g == t == 0 for g, t in ink), ink
        expect(title.locator(".settings-title-ink")).to_have_count(0)
        expect(get(".settings-leading-ink")).to_have_count(0)

    sidebar_tap(page, get("#sidebar-manage"))
    idle()
    open_child()
    origin = child.bounding_box()["x"]
    row = child.locator(".archive-view").first
    slide = start(row)
    def ink_state():
        return card.evaluate("""node => ['#manage-back .icon', '#settings-title-label + span',
            '.settings-leading-ink svg', '.settings-title-ink:last-child'].map(selector =>
                +getComputedStyle(node.querySelector(selector)).opacity)""")

    for dx in (24, 55, 108, 204, 274, 108):
        touch(slide, "Move", dx, 2)
        assert abs(child.bounding_box()["x"] - origin - dx) < 3
        assert parent.bounding_box()["x"] < origin
        assert parent.evaluate("n => n.inert && n.getAttribute('aria-hidden') === 'true'")
        expect(dialog).to_have_accessible_name("アーカイブ")
        expect(title).to_be_focused()
        progress = dx / child.bounding_box()["width"]
        back, old, icon, new = ink_state()
        assert abs(back - old) < .01 and abs(old - max(0, 1 - progress * 2.5)) < .03
        assert abs(icon - min(1, max(0, progress * 4 - 1.6))) < .03
        assert abs(new - max(0, (progress - .65) / .35)) < .03
    track_settle("touchend")
    touch(slide, "End", 108, 2)
    ordered_frames(origin + 108, forward=True)
    expect(dialog).to_have_accessible_name("設定")
    expect(child).to_be_hidden()
    expect(get("#archive-return")).to_be_hidden()
    expect(back_trigger).to_be_focused()
    assert parent.evaluate("n => !n.inert && !n.hasAttribute('aria-hidden')")

    for cancel in (False, True):
        open_child()
        slide = start(get("#manage-grip"))
        touch(slide, "Move", 92, 1)
        # Reversal tracks the finger back before deciding whether to navigate.
        touch(slide, "Move", 29, 2)
        assert abs(child.bounding_box()["x"] - origin - 29) < 3
        track_settle("touchcancel" if cancel else "touchend")
        touch(slide, "Cancel" if cancel else "End", 29, 2)
        ordered_frames(origin + 29, forward=False)
        expect(dialog).to_have_accessible_name("アーカイブ")
        expect(parent).to_be_hidden()
        expect(title).to_be_focused()
        assert abs(child.bounding_box()["x"] - origin) < 1
        get("#manage-back").tap()
        idle()

    page.emulate_media(reduced_motion="reduce")
    open_child()
    slide = start(get("#manage-grip"))
    touch(slide, "Move", 85, 1)
    assert abs(child.bounding_box()["x"] - origin) < 1
    expect(parent).to_be_hidden()
    touch(slide, "End", 85, 1)
    expect(parent).to_be_visible()
    assert not card.evaluate("node => node.getAnimations({subtree:true}).length")
    expect(back_trigger).to_be_focused()

    open_child()
    down = start(get("#manage-grip"))
    for dx, dy in [(2, 16), (4, 49), (6, 105)]:
        touch(down, "Move", dx, dy)
    touch(down, "End", 6, 105)
    expect(dialog).to_be_hidden()
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "settings back animation")
