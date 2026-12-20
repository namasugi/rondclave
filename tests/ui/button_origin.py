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
      const origNow = performance.now.bind(performance);
      const origRAF = window.requestAnimationFrame.bind(window);
      const origCAF = window.cancelAnimationFrame.bind(window);
      let mode = 'native', maxStep = 16, lastReal = origNow(), vNow = lastReal;
      let nextId = 1, queue = new Map(), nativeId = 0, clockToken = 0;
      function syncNow() {
        const real = origNow();
        const dt = Math.max(0, real - lastReal);
        lastReal = real;
        vNow += mode === 'capped' ? Math.min(maxStep, dt) : dt;
        return vNow;
      }
      function schedule() {
        if (queue.size && !nativeId) nativeId = origRAF(flushNative);
      }
      function flushNative() {
        nativeId = 0;
        const ts = syncNow();
        for (const id of [...queue.keys()]) {
          const cb = queue.get(id);
          if (!cb) continue;
          queue.delete(id);
          cb(ts);
        }
        schedule();
      }
      performance.now = () => syncNow();
      window.requestAnimationFrame = cb => {
        const id = nextId++;
        queue.set(id, cb);
        schedule();
        return id;
      };
      window.cancelAnimationFrame = id => {
        queue.delete(id);
        if (!queue.size && nativeId) { origCAF(nativeId); nativeId = 0; }
      };
      const clock = window.__rafClock = {
        begin(cap = 16) {
          syncNow();
          maxStep = cap;
          mode = 'capped';
          schedule();
          return ++clockToken;
        },
        end(t) {
          if (t !== undefined && t !== clockToken) return;
          mode = 'native';
          syncNow();
          schedule();
        },
      };
      const trackedAnims = new Map();
      function syncAnimations(ts) {
        const live = document.getAnimations({subtree: true});
        const seen = new Set(live);
        for (const anim of [...trackedAnims.keys()]) {
          if (!seen.has(anim)) trackedAnims.delete(anim);
        }
        for (const anim of live) {
          if (anim.playState === 'finished' || anim.playState === 'idle') {
            trackedAnims.delete(anim);
            continue;
          }
          if (!trackedAnims.has(anim)) {
            const end = Number(anim.effect?.getComputedTiming().endTime);
            const already = Number(anim.currentTime) || 0;
            anim.pause();
            const start = ts - already;
            if (Number.isFinite(end) && already >= end) {
              anim.finish();
            } else {
              trackedAnims.set(anim, {start, end});
              anim.currentTime = Math.max(0, already);
            }
          } else {
            const {start, end} = trackedAnims.get(anim);
            const elapsed = Math.max(0, ts - start);
            if (Number.isFinite(end) && elapsed >= end) {
              trackedAnims.delete(anim);
              anim.finish();
            } else {
              anim.currentTime = elapsed;
            }
          }
        }
      }
      function releaseAnimations() {
        for (const [anim, {end}] of trackedAnims) {
          if (anim.playState !== 'paused') continue;
          if (Number.isFinite(end) && (Number(anim.currentTime) || 0) >= end) {
            anim.finish();
          } else {
            anim.play();
          }
        }
        trackedAnims.clear();
      }
      let activeToken = 0;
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
      const paper = n => {
        if (!n) return null;
        const [x,y,w,h] = box(n);
        const rule = getComputedStyle(n).clipPath;
        if (rule === 'none') return [x,y,w,h,null];
        const [insets, rounded] = rule.slice(6,-1).split(/ +round +/);
        const lengths = insets.split(/ +/);
        const [t,r,b,l] = [lengths[0], lengths[1] ?? lengths[0], lengths[2] ?? lengths[0],
          lengths[3] ?? lengths[1] ?? lengths[0]].map((v,i) =>
            parseFloat(v) * (v.endsWith('%') ? (i % 2 ? w : h) / 100 : 1));
        return [x+l,y+t,w-l-r,h-t-b,parseFloat(rounded)];
      };
      const color = n => n ? getComputedStyle(n).color : null;
      const opacity = n => n ? +getComputedStyle(n).opacity : null;
      const visible = n => n && getComputedStyle(n).visibility === 'visible';
      document.addEventListener('click', e => {
        const control = e.target.closest('button, [role=combobox]');
        const found = control?.previousElementSibling?.id === 'room-visibility' ?
          'room-visibility-select' : control?.id;
        if (!specs.has(found) || control.getAttribute('aria-expanded') === 'true') return;
        releaseAnimations();
        const token = clock.begin(16);
        activeToken = token;
        const [surface, endMark] = specs.get(found);
        const search = found === 'sidebar-search-toggle';
        const tools = document.getElementById('sidebar-tools');
        const searchTray = document.getElementById('sidebar-search');
        const actions = ['sidebar-manage', 'add-room'];
        const source = control.querySelector('.icon');
        const sample = surfaceCheck[found] = {
          origin:box(control), initialInk:box(source), ink:color(source),
          beforeSearch:box(tools), beforeActions:actions.map(id => box(document.getElementById(id))), frames:[]
        };
        pending.set(e, () => {
          const card = surface && document.querySelector(surface);
          const target = endMark && document.querySelector(endMark);
          const copy = search ? tools.parentElement.querySelector('.search-round .surface-carry')
            : card?.closest('dialog')?.querySelector('.surface-carry');
          const plate = copy?.closest('.surface-launch');
          const [label, body, close] = (handoffs[found] || []).map(s => s && document.querySelector(s));
          const appearance = () => !label ? null : {
            shell:opacity(card), title:opacity(label), body:opacity(body),
            visible:visible(body), close:opacity(close)
          };
          sample.opening = appearance();
          sample.first = box(card);
          sample.firstInk = box(copy);
          sample.firstPlate = box(plate);
          sample.firstPaper = paper(card);
          sample.firstMark = box(target);
          sample.simultaneous = !!copy && (visible(source) || visible(target));
          sample.focusableSearch = search && !searchTray.inert && visible(searchTray);
          sample.fieldOpening = search && opacity(searchTray);
          sample.animated = card?.getAnimations().length || 0;
          sample.focus = document.activeElement?.id;
          const at = performance.now();
          syncAnimations(at);
          function read(now) {
            if (surfaceCheck[found] !== sample) return;
            syncAnimations(now);
            const elapsed = now - at;
            const subject = search && !copy?.isConnected ? source : copy;
            const rect = box(card);
            sample.frames.push({elapsed, ink:color(subject), box:box(subject), mark:box(target),
              toolbar:box(tools), visible:visible(subject), searchField:search && opacity(searchTray),
              buttons:search && actions.map(id => box(document.getElementById(id))),
              strip:search && [...tools.parentElement.querySelectorAll('.search-paper')].map(node => [box(node),opacity(node)]),
              water:[...(search ? tools.parentElement : card?.closest('dialog') ?? document)
                .querySelectorAll('.lift-liquid[data-lift-linked]')].map(node=>[box(node),getComputedStyle(node).pointerEvents]),
              plate:box(plate), round:plate && getComputedStyle(plate).borderRadius,
              phase:search ? tools.dataset.searchMotion : card?.dataset.surfaceLaunch,
              paper:paper(card), card:rect, appearance:appearance()});
            if (elapsed < 760) return requestAnimationFrame(read);
            sample.end = box(card);
            sample.endInk = box(target);
            sample.finishedInk = color(target || source);
            sample.out = !copy?.isConnected && (!target || visible(target)) &&
              (!source || visible(source) || control.hasAttribute('data-toolbar-lifted'));
            sample.finished = true;
            if (activeToken === token) {
              releaseAnimations();
              clock.end(token);
            }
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
        tab.wait_for_function("n => surfaceCheck[n]?.finished", arg=name, timeout=15000)
        return tab.evaluate("n => surfaceCheck[n]", name)

    def approximate(first, target, tolerance=2.5):
        assert first and target and all(abs(a - b) <= tolerance for a, b in zip(first, target)), (first, target)

    def phased(sample, button):
        def center(box):
            return tuple(box[i] + box[i+2]/2 for i in range(2))

        approximate(sample["firstInk"],sample["initialInk"])
        approximate(center(sample["firstPlate"]),center(sample["initialInk"]))
        assert sample["firstPaper"][2:4] == [0,0]
        assert not sample["simultaneous"] and sample["out"],sample
        opening = sample["opening"]
        assert opening["title"] == opening["body"] == 0 and not opening["visible"]
        travel = [f for f in sample["frames"] if f.get("phase") == "travel"]
        expand = [f for f in sample["frames"] if f.get("phase") == "expand"]
        assert len(travel) > 4 and len(expand) > 6
        assert all(f["round"] == "50%" and abs(f["plate"][2]-f["plate"][3]) < .2
                   and f["paper"][2:4] == [0,0] and f["ink"] == sample["ink"]
                   and f["appearance"]["title"] == f["appearance"]["body"] == 0
                   for f in travel), (sample["ink"],travel[:2])
        source = center(sample["firstInk"])
        end = center(sample["endInk"])
        distance = dist(source,end)
        assert distance > 12 and any(distance * .20 < dist(center(f["box"]),source) < distance * .80
                   for f in travel), (button,distance,travel)
        # A frame sampler may not see the final few milliseconds of eased
        # travel; the first expansion frame must itself be pixel-aligned.
        assert dist(center(travel[-1]["box"]),end) < max(12,distance * .07)
        first = expand[0]
        assert 180 < first["elapsed"] < 330
        approximate(center(first["box"]),center(first["paper"]),18)
        approximate(center(first["box"]),end,2.5)
        assert abs(first["paper"][2] - first["paper"][3]) <= 38
        assert 30 <= first["paper"][2] < first["card"][2] * .40
        assert all(dist(center(f["mark"]),end)<=3 for f in expand), (button,expand)
        assert any(.35 < f["paper"][2]/f["card"][2] < .82 for f in expand)
        assert any(f["paper"][2]/f["card"][2] > .95 for f in expand)
        recolor = min(f["elapsed"] for f in expand if f["ink"] and f["ink"] != sample["ink"])
        title = min(f["elapsed"] for f in expand if f["appearance"]["title"] > .05)
        body = min(f["elapsed"] for f in expand if f["appearance"]["body"] > .05)
        assert first["elapsed"] <= recolor < title - 90 <= body - 100
        assert 60 < body - first["elapsed"] < 360
        if button in ("sidebar-manage","add-room"):
            widths=[f["toolbar"][2] for f in travel]
            assert any(117 < w < 157 for w in widths), widths
            assert abs(sample["beforeSearch"][2] - sample["frames"][-1]["toolbar"][2] - 51) <= 2
            wetted = [f for f in travel if f["water"]]
            assert len(wetted) >= 2 and not expand[0]["water"], (button,widths,[f["elapsed"] for f in wetted])
            assert all(x[0][2] < 100 and x[0][3] < 100 and x[1]=="none"
                       for f in wetted for x in f["water"])
        else:
            assert abs(sample["beforeSearch"][2] - sample["frames"][-1]["toolbar"][2]) <= 1, (
                sample["beforeSearch"],sample["frames"][-1]["toolbar"])
            assert all(not f["water"] for f in travel)
        assert sample["frames"][-1]["appearance"]["body"] == 1 and sample["frames"][-1]["appearance"]["title"] == 1
        assert not sample["frames"][-1].get("phase") and sample["frames"][-1]["paper"][4] is None
        if captures:
            if button in ("sidebar-manage","add-room"):
                print(f"{button}: source {sample['beforeSearch'][2]:.0f}→{sample['frames'][-1]['toolbar'][2]:.0f}px; "
                      f"liquid joined across {wetted[-1]['elapsed']-wetted[0]['elapsed']:.0f} ms")
            print(f"{button}: circle landed {first['elapsed']:.0f} ms; title {title:.0f} ms; body {body:.0f} ms; paper settled {expand[-1]['elapsed']:.0f} ms")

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
        phased(sample, button)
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
    page.evaluate("""() => Promise.allSettled(
        document.getAnimations({subtree: true})
            .filter(a => Number.isFinite(Number(a.effect?.getComputedTiming().endTime)))
            .map(a => a.finished)
    )""")
    get("#avatar-pick").evaluate("""el => new Promise(resolve => {
        el.scrollIntoView({block: 'center'});
        requestAnimationFrame(() => requestAnimationFrame(resolve));
    })""")
    get("#avatar-pick").tap()
    avatar = motion("avatar-pick")
    approximate(avatar["first"], avatar["origin"])
    safe = page.evaluate("""() => {
        const vp = window.visualViewport;
        const css = getComputedStyle(document.documentElement);
        const inset = key => parseFloat(css.getPropertyValue(key)) || 0;
        const x = vp && vp.offsetLeft && !Number.isNaN(vp.offsetLeft) ? vp.offsetLeft : 0;
        const y = vp && vp.offsetTop && !Number.isNaN(vp.offsetTop) ? vp.offsetTop : 0;
        const vw = vp && vp.width && !Number.isNaN(vp.width) ? vp.width : window.innerWidth;
        const vh = vp && vp.height && !Number.isNaN(vp.height) ? vp.height : window.innerHeight;
        const rect = document.getElementById('avatar-menu').getBoundingClientRect();
        const gap = 8;
        return {
            x, y, vw, vh,
            left: Math.max(rect.left, x + inset('--panel-safe-left')) + gap,
            right: Math.min(rect.right, x + vw - inset('--panel-safe-right')) - gap,
            top: Math.max(rect.top, y + inset('--safe-top')) + gap,
            bottom: Math.min(rect.bottom, y + vh - inset('--bottom')) - gap,
        };
    }""")
    _, source_y, _, source_h = avatar["origin"]
    end_x, end_y, end_w, end_h = avatar["end"]
    start = min(max(source_y, safe["top"]), safe["bottom"])
    end = min(max(source_y + source_h, safe["top"]), safe["bottom"])
    room_below = max(0, safe["bottom"] - start)
    room_above = max(0, end - safe["top"])
    direction = "above" if room_below < end_h and room_above > room_below else "below"
    layered(avatar, direction)
    assert safe["x"] <= end_x and end_x + end_w <= safe["x"] + safe["vw"], (avatar["end"], safe)
    assert safe["y"] <= end_y and end_y + end_h <= safe["y"] + safe["vh"], (avatar["end"], safe)
    assert safe["left"] - 1 <= end_x and end_x + end_w <= safe["right"] + 1, (avatar["end"], safe)
    assert safe["top"] - 1 <= end_y and end_y + end_h <= safe["bottom"] + 1, (avatar["end"], safe)
    expect(get("#avatar-use-photo")).to_be_focused()
    page.mouse.click(5, 5)
    expect(get("#avatar-menu")).to_be_hidden()
    expect(get("#management")).to_be_visible()
    expect(get("#avatar-pick")).to_be_focused()
    get("#close-manage").tap()
    expect(get("#management")).to_be_hidden()
    assert abs(get("#sidebar-tools").bounding_box()["width"] - 164) < 2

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
    assert search["focus"] == "filter" and search["focusableSearch"] and search["fieldOpening"] == 0
    assert search["out"] and not search["simultaneous"]
    approximate(search["firstInk"], search["initialInk"])
    moved = [frame for frame in search["frames"] if frame.get("phase") == "flight"]
    growing = [frame for frame in search["frames"] if frame.get("phase") == "spread"]
    assert len(moved) > 4 and len(growing) > 7
    assert all(f["searchField"] == 0 and f["strip"][1][1] == 0 and f["round"] == "50%"
               and f["ink"] == search["ink"] and f["strip"][0][0][2] < 166 for f in moved)
    widths=[f["strip"][0][0][2] for f in moved]
    assert max(widths) > 159 and min(widths) < 116, widths
    assert any(f["water"] for f in moved) and not growing[0]["water"]
    assert all(w[1]=="none" and max(w[0][2:]) < 100 for f in moved for w in f["water"])
    for actual, old in zip(moved[-1]["buttons"], search["beforeActions"]):
        approximate(actual,[old[0]-25.5,*old[1:]],3)
    assert min(f["box"][0] for f in moved) < search["initialInk"][0] - 36
    assert min(f["box"][1] for f in moved) < search["initialInk"][1] - 4
    end_glyph = search["frames"][-1]["box"]
    assert all(abs(f["box"][0] - end_glyph[0]) < 3 for f in growing)
    landing = growing[0]
    assert 185 < landing["elapsed"] < 310 and landing["searchField"] == 0
    sx,sy,sw,sh = landing["strip"][1][0]
    cx,cy,cw,ch = landing["plate"]
    assert abs(sx-cx) < 4 and abs(sy-cy) < 3 and 36 <= sw < 58 and 36 <= sh < 48, landing
    assert any(f["searchField"] > .25 and 64 < f["strip"][1][0][2] < f["toolbar"][2]-12
               for f in growing)
    assert growing[-1]["strip"][1][0][2] - search["beforeSearch"][2] > 100
    assert growing[-1]["buttons"][-1][0] - search["beforeActions"][-1][0] > 35
    assert search["frames"][-1]["searchField"] == 1 and search["frames"][-1]["ink"] != search["ink"]
    if captures:
        print(f"search: circle traveled {search['initialInk'][0] - end_glyph[0]:.0f}px; "
              f"landed {landing['elapsed']:.0f} ms; toolbar settled {growing[-1]['elapsed']:.0f} ms")
    get("#filter").fill("紙")
    get("#home").focus()
    expect(get("#filter")).to_be_visible()
    expect(get("#sidebar-tools[data-search-motion]")).to_have_count(0)
    get("#filter").fill("")
    close_token = page.evaluate("() => window.__rafClock.begin(16)")
    try:
        get("#home").focus()
        expect(get('#sidebar-tools[data-search-motion="spread"]')).to_be_attached()
        expect(get('#sidebar-tools[data-search-motion="flight"]')).to_be_attached()
    finally:
        page.evaluate("t => window.__rafClock.end(t)", close_token)
    expect(get("#filter")).to_be_hidden()
    expect(get(".search-round, .search-paper")).to_have_count(0)

    # Retarget promptly from actual in-flight coordinates; never create a
    # second plate when a blurred/toggled search is opened again.
    reversal = page.evaluate("""() => {
      const toggle = document.querySelector('#sidebar-search-toggle');
      document.documentElement.dataset.focusInput = 'mouse';
      toggle.click(); toggle.click(); toggle.click();
      return [document.querySelectorAll('.search-round').length, document.activeElement.id];
    }""")
    assert reversal == [1, "filter"],reversal
    expect(get("#sidebar-tools[data-search-motion]")).to_have_count(0)
    expect(get("#filter")).to_be_visible()
    page.keyboard.press("Escape")
    expect(get("#filter")).to_be_hidden()

    # Width changes can interrupt the decoration without closing or refocusing
    # the real field. Keyboard and reduced-motion entry must skip the wait.
    sidebar_tap(page,"#sidebar-search-toggle")
    expect(get('#sidebar-tools[data-search-motion="flight"]')).to_be_attached()
    page.set_viewport_size({"width": 390, "height": 780})
    expect(get("#sidebar-tools[data-search-motion]")).to_have_count(0)
    expect(get("#filter")).to_be_focused()
    page.keyboard.press("Escape")
    expect(get("#filter")).to_be_hidden()
    page.set_viewport_size({"width": 420, "height": 780})
    page.keyboard.press("Control+k")
    expect(get("#filter")).to_be_focused()
    assert not get(".search-round, .search-paper").count()
    page.keyboard.press("Escape")
    expect(get("#filter")).to_be_hidden()
    page.emulate_media(reduced_motion="reduce")
    sidebar_tap(page,"#sidebar-search-toggle")
    expect(get("#filter")).to_be_focused()
    expect(get("#filter")).to_be_visible()
    assert not get(".search-round, .search-paper").count()
    page.keyboard.press("Escape")
    expect(get("#filter")).to_be_hidden()
    page.emulate_media(reduced_motion="no-preference")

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

    # The narrow phone surface stays reachable if dismissed mid-unfold
    # rather than waiting for the headline/body or revealing them on exit.
    page.set_viewport_size({"width": 320, "height": 568})
    sidebar_tap(page, "#bell")
    expect(get('#inbox-card[data-surface-launch="expand"]')).to_be_attached()
    page.keyboard.press("Escape")
    expect(get("#notifications")).to_be_hidden()
    expect(get("#bell")).to_be_focused()
    assert not get(".surface-launch, [data-carry-hidden], [data-surface-launch]").count()
    page.set_viewport_size({"width": 420, "height": 780})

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
            phased(sample, button)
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
                .find(a => a.effect.getKeyframes().some(f => 'scale' in f || 'clipPath' in f))?.effect.getTiming().duration;
            }""", panel)
            assert closing == (190 if button == "bell" else 148), (button, closing)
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
          const plate = document.querySelector('#management .surface-launch');
          const back = plate?.getAnimations().find(a => a.effect.getKeyframes().some(f => 'transform' in f));
          return [before, getComputedStyle(body).opacity, getComputedStyle(label).opacity, back?.effect.getTiming().duration];
        }""")
        assert reverse == ["0", "0", "0", 185], reverse
        expect(tab.locator("#management")).to_be_hidden()
        expect(tab.locator("#sidebar-manage")).to_be_focused()
        assert not tab.locator("[data-carry-hidden], .surface-carry").count()
        tab.locator("#sidebar-manage").click()
        phased(motion("sidebar-manage", tab), "sidebar-manage")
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
        phased(sample, "bell")
        layered(sample, "above")
        rect = tab.locator("#inbox-card").bounding_box()
        assert rect["y"] >= 8 and rect["y"] + rect["height"] <= 772, rect
        tab.keyboard.press("Escape")
        expect(tab.locator("#notifications")).to_be_hidden()

    # The previous classic app calls this unconditionally during rollout.
    assert page.evaluate("typeof RondclaveSurface.carry") == "function"
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "button-origin overlays, ink handoff, and search toolbar")
