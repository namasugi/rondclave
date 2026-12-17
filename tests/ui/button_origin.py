#!/usr/bin/env python3
"""Real button origins and ink handoffs in browser and standalone-sized UI."""
import os
from math import dist
from pathlib import Path

from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import sidebar_tap


def exercise(page, session):
    page.set_default_timeout(7000)
    page.set_viewport_size({"width": 420, "height": 780})
    captures = os.environ.get("RONDCLAVE_CAPTURE_SURFACES")
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    e2e.post("chat_create_room", {"name": "紙の部屋", "client_room_id": "ink-room"})
    page.context.add_cookies([session])
    instrument = """(() => {
      const specs = new Map([
        ['bell', ['#inbox-card', '#inbox-title .icon']],
        ['sidebar-manage', ['#manage-card', '#settings-mark']],
        ['add-room', ['#create', '#create-mark']],
        ['attach', ['#attach-menu']],
        ['avatar-pick', ['#avatar-menu-surface']],
        ['sidebar-search-toggle', [null]],
        ['room-visibility-select', ['.rclv-select-popup']],
      ]);
      const handoffs = {
        bell: ['#inbox-title-label', '#inbox-scroll', '#close-inbox'],
        'sidebar-manage': ['#settings-title-label', '#settings-pages', '#close-manage'],
        'add-room': ['#create-title', '#create label', null],
      };
      window.surfaceCheck = {};
      const pending = new WeakMap();
      const box = n => n ? [...['x','y','width','height'].map(k => n.getBoundingClientRect()[k])] : null;
      const ratio = (r, n) => r && [r[2] / n.offsetWidth, r[3] / n.offsetHeight];
      const color = n => n ? getComputedStyle(n).color : null;
      const opacity = n => n ? +getComputedStyle(n).opacity : null;
      const visible = n => n && getComputedStyle(n).visibility === 'visible';
      document.addEventListener('click', e => {
        const control = e.target.closest('button, [role=combobox]');
        const found = control?.previousElementSibling?.id === 'room-visibility' ?
          'room-visibility-select' : control?.id;
        if (!specs.has(found) || control.getAttribute('aria-expanded') === 'true') return;
        const [surface, endMark] = specs.get(found);
        const source = control.querySelector('.icon');
        const sample = surfaceCheck[found] = {
          origin:box(control), initialInk:box(source), ink:color(source),
          beforeSearch:box(document.getElementById('sidebar-tools')), frames:[]
        };
        pending.set(e, () => {
          const card = surface && document.querySelector(surface);
          const target = endMark && document.querySelector(endMark);
          const copy = card?.closest('dialog')?.querySelector('.surface-carry');
          const [label, body, close] = (handoffs[found] || []).map(s => s && document.querySelector(s));
          const appearance = () => !label ? null : {
            shell:opacity(card), title:opacity(label), body:opacity(body),
            visible:visible(body), close:opacity(close)
          };
          sample.opening = appearance();
          sample.first = box(card);
          sample.firstScale = ratio(sample.first, card);
          sample.firstInk = box(copy);
          sample.firstMark = box(target);
          sample.simultaneous = !!copy && (visible(source) || visible(target));
          sample.animated = card?.getAnimations().length || 0;
          const expansion = card?.getAnimations().find(a =>
            a.effect.getKeyframes().some(frame => 'scale' in frame));
          sample.expansion = expansion?.effect.getTiming().duration;
          sample.focus = document.activeElement?.id;
          const at = performance.now();
          function read(now) {
            const elapsed = now - at;
            const subject = found === 'sidebar-search-toggle' ? source : copy;
            const rect = box(card);
            sample.frames.push({elapsed, ink:color(subject), box:box(subject), mark:box(target),
              toolbar:box(document.getElementById('sidebar-tools')), visible:visible(subject),
              card:rect, scale:ratio(rect, card), sheetTime:expansion?.currentTime, appearance:appearance()});
            if (elapsed < 610) return requestAnimationFrame(read);
            sample.end = box(card);
            sample.endInk = box(target);
            sample.finishedInk = color(target || source);
            sample.out = !copy?.isConnected && (!target || visible(target)) && (!source || visible(source));
            sample.finished = true;
          }
          requestAnimationFrame(read);
        });
      }, true);
      document.addEventListener('click', e => pending.get(e)?.());
    })()"""
    page.add_init_script(instrument)
    get = page.locator
    page.goto(e2e.origin + "/ui", wait_until="networkidle")

    def motion(name, tab=page):
        tab.wait_for_function("n => surfaceCheck[n]?.finished", arg=name)
        return tab.evaluate("n => surfaceCheck[n]", name)

    def approximate(first, target, tolerance=2.5):
        assert first and target and all(abs(a - b) <= tolerance for a, b in zip(first, target)), (first, target)

    def assert_carry(sample):
        approximate(sample["first"], sample["origin"])
        approximate(sample["firstInk"], sample["initialInk"])
        assert not sample["simultaneous"] and sample["out"], sample
        frames = [f for f in sample["frames"] if f["visible"]]
        assert len(frames) > 4, sample
        assert any(f["ink"] == sample["ink"] and f["elapsed"] > 45 for f in frames), frames
        assert any(f["ink"] != sample["ink"] and f["elapsed"] > 220 for f in frames), frames
        approximate(frames[-1]["box"], sample["endInk"], 2)
    def staged(sample):
        opening = sample["opening"]
        assert .5 <= opening["shell"] < .9 and opening["title"] == opening["body"] == 0, opening
        assert not opening["visible"] and opening["close"] in (None, 1), opening
        frames = [f for f in sample["frames"] if f["ink"]]
        early = [f for f in frames if 60 < f["elapsed"] < 180]
        assert any(f["box"] != sample["initialInk"] and f["appearance"]["body"] == 0
                   and not f["appearance"]["visible"] and f["ink"] == sample["ink"] for f in early), early
        title = min(f["elapsed"] for f in frames if f["appearance"]["title"] > .05)
        body = min(f["elapsed"] for f in frames if f["appearance"]["body"] > .05)
        landing = min(f["elapsed"] for f in frames if f["ink"] != sample["ink"])
        duration = sample["expansion"]
        assert duration - 150 < title <= body - 10 and duration - 110 < body <= landing <= body + 115, (
            duration, title, body, landing)
        assert any(f["appearance"]["body"] == 1 and f["appearance"]["title"] == 1
                   and f["appearance"]["visible"] and f["elapsed"] < duration + 100
                   for f in sample["frames"]), sample["opening"]
        if captures:
            print(f"Handoff: title {title:.0f} ms, body {body:.0f} ms, glyph lands {landing:.0f} ms")

    def synchronized(sample, button):
        def center(box):
            return tuple(box[i] + box[i + 2] / 2 for i in range(2))

        duration = sample["expansion"]
        assert duration == (384 if button == "bell" else 432), (button, duration)
        source, target = center(sample["firstInk"]), center(sample["endInk"])
        folded_mark = center(sample["firstMark"])
        delta = [b - a for a, b in zip(source, target)]
        start_scale = sample["firstScale"]
        frames = [f for f in sample["frames"] if f.get("sheetTime") is not None and f["visible"]]

        def projection(point):
            return sum((c - a) * d for c, a, d in zip(point, source, delta)) / sum(d*d for d in delta)

        paper_progress = []
        for fraction in (.25, .5, .75):
            f = min(frames, key=lambda f: abs(f["sheetTime"] - duration * fraction))
            grown = [(s - s0) / (1 - s0) for s, s0 in zip(f["scale"], start_scale)]
            screen_mark = center(f["mark"])
            ideal = [v + (a - b) * (1 - p) for v, a, b, p in zip(screen_mark, source, folded_mark, grown)]
            ink = center(f["box"])
            assert abs(f["sheetTime"] / duration - fraction) < .08, (button, fraction, f)
            assert dist(ideal, ink) < 4, (button, fraction, ideal, ink, f["scale"])
            paper_progress.append(projection(ideal))
            if captures:
                print(f"{button} @{f['sheetTime'] / duration:.0%}: "
                      f"paper={paper_progress[-1]:.1%}, glyph={projection(ink):.1%}, "
                      f"error={dist(ideal, ink):.1f}px")
        a, b, c = paper_progress
        assert .12 < a < b < c < .998, (button, paper_progress)
        assert all(f["ink"] == sample["ink"] for f in frames if f["sheetTime"] < duration - .5), button
        recolor = next(f for f in frames if f["ink"] != sample["ink"])
        assert recolor["sheetTime"] >= duration - .5 and min(recolor["scale"]) > .99, (button, recolor)
        approximate(recolor["box"], recolor["mark"], 1.5)

    def layered(sample, direction):
        _, source_y, _, source_height = sample["origin"]
        _, y, _, height = sample["end"]
        offset = y - source_y if direction == "below" else y + height - source_y - source_height
        assert abs(offset) <= 2.5, (direction, sample["origin"], sample["end"])

    def leading(tab, icon, heading):
        mark = tab.locator(icon).bounding_box()
        title = tab.locator(heading).bounding_box()
        gap = title["x"] - mark["x"] - mark["width"]
        assert 4 < gap < 18 and abs(mark["y"] + mark["height"]/2 - title["y"] - title["height"]/2) < 2, (mark, title)

    def check_carry(button):
        sidebar_tap(page, "#" + button)
        sample = motion(button)
        assert_carry(sample)
        staged(sample)
        synchronized(sample, button)
        assert not get(".surface-carry").count()
        return sample

    layered(check_carry("bell"), "below")
    if captures:
        page.screenshot(path=Path(captures) / "notice-420.png")
    expect(get("#close-inbox")).to_be_focused()
    get("#close-inbox").tap()
    expect(get("#notifications")).to_be_hidden()
    expect(get("#bell")).to_be_focused()

    check_carry("sidebar-manage")
    leading(page, "#settings-mark", "#settings-title")
    if captures:
        page.screenshot(path=Path(captures) / "settings-420.png")
    expect(get("#close-manage")).to_be_focused()
    get("#open-settings-security").tap()
    expect(get("#settings-mark")).to_be_hidden()
    expect(get("#settings-title")).to_be_focused()
    get("#manage-back").tap()
    expect(get("#settings-mark")).to_be_visible()
    get("#avatar-pick").tap()
    avatar = motion("avatar-pick")
    approximate(avatar["first"], avatar["origin"])
    layered(avatar, "below")
    expect(get("#avatar-use-photo")).to_be_focused()
    page.mouse.click(5, 5)
    expect(get("#avatar-menu")).to_be_hidden()
    expect(get("#management")).to_be_visible()
    expect(get("#avatar-pick")).to_be_focused()
    get("#close-manage").tap()
    expect(get("#management")).to_be_hidden()

    check_carry("add-room")
    leading(page, "#create-mark", "#create-title")
    if captures:
        page.screenshot(path=Path(captures) / "create-420.png")
    expect(get("#create-title")).to_be_focused()
    get("#room-visibility + [role=combobox]").tap()
    select = motion("room-visibility-select")
    approximate(select["first"], select["origin"])
    layered(select, "below")
    final = get(".rclv-select-popup").bounding_box()
    assert final["x"] >= 0 and final["x"] + final["width"] <= 420, final
    assert final["y"] >= 0 and final["y"] + final["height"] <= 780, final
    get(".rclv-select-popup [role=option]").last.tap()
    expect(get("#room-visibility")).to_have_value("open")
    expect(get("#create-dialog")).to_be_visible()
    get("#cancel-room").tap()
    expect(get("#create-dialog")).to_be_hidden()

    sidebar_tap(page, "#sidebar-search-toggle")
    search = motion("sidebar-search-toggle")
    assert search["focus"] == "filter", search
    painted = [frame for frame in search["frames"] if frame["visible"]]
    assert painted[-1]["toolbar"][2] - search["beforeSearch"][2] > 100, painted
    assert painted[-1]["box"][0] < search["initialInk"][0] - 38, painted
    assert any(frame["ink"] == search["ink"] and frame["elapsed"] > 100 for frame in painted), painted
    assert painted[-1]["ink"] != search["ink"], painted
    get("#filter").fill("紙")
    get("#home").focus()
    expect(get("#filter")).to_be_visible()
    get("#filter").fill("")
    get("#home").focus()
    expect(get("#filter")).to_be_hidden()

    sidebar_tap(page, ".room-link")
    field = get("#body")
    field.fill("キーボードを閉じない")
    get("#attach").tap()
    attach = motion("attach")
    approximate(attach["first"], attach["origin"])
    layered(attach, "above")
    if captures:
        page.screenshot(path=Path(captures) / "attachments-420.png")
    expect(field).to_be_focused()
    expect(field).to_have_value("キーボードを閉じない")
    page.keyboard.press("Escape")
    expect(get("#attach-menu")).to_be_hidden()

    page.emulate_media(reduced_motion="reduce")
    sidebar_tap(page, "#bell")
    direct = motion("bell")
    assert direct["animated"] == 0 and direct["firstInk"] is None, direct
    assert direct["opening"]["title"] == direct["opening"]["body"] == 1 and direct["opening"]["visible"]
    # The request can still fill in and resize the card without animating it.
    approximate(direct["first"][:3], direct["end"][:3])
    expect(get("#close-inbox")).to_be_focused()
    get("#close-inbox").tap()
    expect(get("#notifications")).to_be_hidden()
    expect(get("#bell")).to_be_focused()
    with page.context.browser.new_context(viewport={"width": 1120, "height": 780},
                                          locale="ja-JP", ignore_https_errors=True) as desktop:
        tab = desktop.new_page()
        tab.add_init_script(instrument)
        tab.on("pageerror", lambda error: errors.append(str(error)))
        tab.goto(e2e.origin + "/ui", wait_until="networkidle")
        expect(tab.locator("#gate")).to_be_visible()
        expect(tab.locator("#app")).to_be_hidden()
        for layer in ("notifications", "management", "create-dialog", "avatar-menu"):
            expect(tab.locator("#" + layer)).to_be_hidden()
        desktop.add_cookies([session])
        tab.reload(wait_until="networkidle")
        for button, dialog, close in [("bell", "notifications", "close-inbox"),
                                      ("sidebar-manage", "management", "close-manage"),
                                      ("add-room", "create-dialog", "cancel-room")]:
            tab.locator("#" + button).click()
            sample = motion(button, tab)
            assert_carry(sample)
            staged(sample)
            synchronized(sample, button)
            if button == "bell":
                layered(sample, "below")
            elif button == "sidebar-manage":
                leading(tab, "#settings-mark", "#settings-title")
            else:
                leading(tab, "#create-mark", "#create-title")
            panel = {"bell": "inbox-card", "sidebar-manage": "manage-card", "add-room": "create"}[button]
            closing = tab.locator("#" + close).evaluate("""(button, panel) => {
              button.click();
              return document.getElementById(panel).getAnimations()
                .find(a => a.effect.getKeyframes().some(f => 'scale' in f))?.effect.getTiming().duration;
            }""", panel)
            assert closing == (190 if button == "bell" else 246), (button, closing)
            expect(tab.locator("#" + dialog)).to_be_hidden()
            expect(tab.locator("#" + button)).to_be_focused()

        # Keyboard activation and navigation never wait for painted text.
        opener = tab.locator("#add-room")
        opener.focus()
        tab.keyboard.press("Enter")
        sample = motion("add-room", tab)
        assert sample["opening"]["title"] == sample["opening"]["body"] == 1 and sample["opening"]["visible"]
        expect(tab.locator("#create-title")).to_be_focused()
        tab.keyboard.press("Tab")
        expect(tab.locator("#room-name")).to_be_focused()
        tab.keyboard.press("Escape")
        expect(tab.locator("#create-dialog")).to_be_hidden()

        # On a pointer opening the first Tab also reveals the controls,
        # before the browser computes its next focus target.
        opener.click()
        assert tab.evaluate("() => !surfaceCheck['add-room'].opening.visible")
        tab.keyboard.press("Tab")
        expect(tab.locator("#room-name")).to_be_focused()
        expect(tab.locator("#room-name")).to_be_visible()
        tab.keyboard.press("Escape")
        expect(tab.locator("#create-dialog")).to_be_hidden()

        # Opening and dismissing within one paint must not flash body
        # controls or leave the opener's glyph missing on the next open.
        reverse = tab.evaluate("""() => {
          document.documentElement.dataset.focusInput = 'mouse';
          const label = document.querySelector('#settings-title-label');
          const body = document.querySelector('#settings-pages');
          document.querySelector('#sidebar-manage').click();
          const before = getComputedStyle(body).opacity;
          document.querySelector('#close-manage').click();
          return [before, getComputedStyle(body).opacity, getComputedStyle(label).opacity];
        }""")
        assert reverse == ["0", "0", "0"], reverse
        expect(tab.locator("#management")).to_be_hidden()
        expect(tab.locator("#sidebar-manage")).to_be_focused()
        assert not tab.locator("[data-carry-hidden], .surface-carry").count()
        tab.locator("#sidebar-manage").click()
        staged(motion("sidebar-manage", tab))
        tab.locator("#close-manage").click()
        expect(tab.locator("#management")).to_be_hidden()

        # A route change during the handoff uses only child navigation timing.
        child = tab.evaluate("""() => {
          document.querySelector('#sidebar-manage').click();
          document.querySelector('#open-settings-security').click();
          return [document.querySelector('#settings-title-label').textContent,
            getComputedStyle(document.querySelector('#settings-pages')).opacity,
            !!document.querySelector('.surface-carry')];
        }""")
        assert child == ["パスキーとロック", "1", False], child
        expect(tab.locator("#settings-title")).to_be_focused()
        tab.locator("#close-manage").click()
        expect(tab.locator("#management")).to_be_hidden()

        # Force a real DOM press near the lower edge to exercise the reverse
        # expansion and ensure it stays inside the safe area, also on desktop.
        low = tab.locator("#bell")
        low.evaluate("""e => {
          Object.assign(e.closest('.sidebar-head').style, {position:'relative',zIndex:5});
          Object.assign(e.style, {position:'fixed',top:'auto',bottom:'9px',left:'10px',right:'auto'});
        }""")
        low.click(timeout=5000)
        sample = motion("bell", tab)
        assert_carry(sample)
        staged(sample)
        synchronized(sample, "bell")
        layered(sample, "above")
        rect = tab.locator("#inbox-card").bounding_box()
        assert rect["y"] >= 8 and rect["y"] + rect["height"] <= 772, rect
        tab.keyboard.press("Escape")
        expect(tab.locator("#notifications")).to_be_hidden()

    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "button-origin overlays, ink handoff, and search toolbar")
