#!/usr/bin/env python3
"""Real button origins and ink handoffs in browser and standalone-sized UI."""
from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import sidebar_tap


def exercise(page, session):
    page.set_default_timeout(7000)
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
      window.surfaceCheck = {};
      const pending = new WeakMap();
      const box = n => n ? [...['x','y','width','height'].map(k => n.getBoundingClientRect()[k])] : null;
      const color = n => n ? getComputedStyle(n).color : null;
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
          sample.first = box(card);
          sample.firstInk = box(copy);
          sample.simultaneous = !!copy && (visible(source) || visible(target));
          sample.animated = card?.getAnimations().length || 0;
          sample.focus = document.activeElement?.id;
          const at = performance.now();
          function read(now) {
            const elapsed = now - at;
            const subject = found === 'sidebar-search-toggle' ? source : copy;
            sample.frames.push({elapsed, ink:color(subject), box:box(subject),
              toolbar:box(document.getElementById('sidebar-tools')), visible:visible(subject)});
            if (elapsed < 550) return requestAnimationFrame(read);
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
    def check_carry(button):
        sidebar_tap(page, "#" + button)
        assert_carry(motion(button))
        assert not get(".surface-carry").count()

    check_carry("bell")
    expect(get("#close-inbox")).to_be_focused()
    get("#close-inbox").tap()
    expect(get("#notifications")).to_be_hidden()
    expect(get("#bell")).to_be_focused()

    check_carry("sidebar-manage")
    expect(get("#close-manage")).to_be_focused()
    get("#avatar-pick").tap()
    avatar = motion("avatar-pick")
    approximate(avatar["first"], avatar["origin"])
    expect(get("#avatar-use-photo")).to_be_focused()
    page.mouse.click(5, 5)
    expect(get("#avatar-menu")).to_be_hidden()
    expect(get("#management")).to_be_visible()
    expect(get("#avatar-pick")).to_be_focused()
    get("#close-manage").tap()
    expect(get("#management")).to_be_hidden()

    check_carry("add-room")
    expect(get("#create-title")).to_be_focused()
    get("#room-visibility + [role=combobox]").tap()
    select = motion("room-visibility-select")
    approximate(select["first"], select["origin"])
    final = get(".rclv-select-popup").bounding_box()
    assert final["x"] >= 0 and final["x"] + final["width"] <= 390, final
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
    assert attach["end"][1] + attach["end"][3] < attach["origin"][1], attach
    expect(field).to_be_focused()
    expect(field).to_have_value("キーボードを閉じない")
    page.keyboard.press("Escape")
    expect(get("#attach-menu")).to_be_hidden()

    page.emulate_media(reduced_motion="reduce")
    sidebar_tap(page, "#bell")
    direct = motion("bell")
    assert direct["animated"] == 0 and direct["firstInk"] is None, direct
    # The request can still fill in and resize the card without animating it.
    approximate(direct["first"][:3], direct["end"][:3])
    expect(get("#close-inbox")).to_be_focused()
    get("#close-inbox").tap()
    expect(get("#notifications")).to_be_hidden()
    expect(get("#bell")).to_be_focused()
    with page.context.browser.new_context(viewport={"width": 1120, "height": 780},
                                          locale="ja-JP", ignore_https_errors=True) as desktop:
        desktop.add_cookies([session])
        tab = desktop.new_page()
        tab.add_init_script(instrument)
        tab.on("pageerror", lambda error: errors.append(str(error)))
        tab.goto(e2e.origin + "/ui", wait_until="networkidle")
        for button, dialog, close in [("bell", "notifications", "close-inbox"),
                                      ("sidebar-manage", "management", "close-manage"),
                                      ("add-room", "create-dialog", "cancel-room")]:
            tab.locator("#" + button).click()
            assert_carry(motion(button, tab))
            tab.locator("#" + close).click()
            expect(tab.locator("#" + dialog)).to_be_hidden()
            expect(tab.locator("#" + button)).to_be_focused()

    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "button-origin overlays, ink handoff, and search toolbar")
