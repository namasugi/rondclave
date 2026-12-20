#!/usr/bin/env python3
"""The surface edge, neck and bead point along the real button flight."""
from math import acos, degrees, hypot

from playwright.sync_api import expect
from chat_features import e2e, run
from ui.passkey_fixture import sidebar_tap


CLOCK = """(() => {
  const origNow = performance.now.bind(performance);
  const origRAF = window.requestAnimationFrame.bind(window);
  const origCAF = window.cancelAnimationFrame.bind(window);
  let mode = 'native', maxStep = 16, pumpStep = 12;
  let lastReal = origNow(), vNow = lastReal;
  let nextId = 1, queue = new Map(), nativeId = 0, pumpTimer = 0, token = 0;
  function syncNow() {
    const real = origNow();
    const dt = Math.max(0, real - lastReal);
    lastReal = real;
    if (mode === 'native') vNow += dt;
    else if (mode === 'capped') vNow += Math.min(maxStep, dt);
    return vNow;
  }
  function schedule() {
    if (!queue.size) return;
    if (mode === 'pump') {
      if (!pumpTimer) pumpTimer = setTimeout(flushPump, 0);
    } else if (!nativeId) {
      nativeId = origRAF(flushNative);
    }
  }
  function runBatch(ts) {
    for (const id of [...queue.keys()]) {
      const cb = queue.get(id);
      if (!cb) continue;
      queue.delete(id);
      cb(ts);
    }
  }
  function flushNative() {
    nativeId = 0;
    runBatch(syncNow());
    schedule();
  }
  function flushPump() {
    pumpTimer = 0;
    if (mode !== 'pump') return;
    lastReal = origNow();
    vNow += pumpStep;
    runBatch(vNow);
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
    if (!queue.size) {
      if (nativeId) { origCAF(nativeId); nativeId = 0; }
      if (pumpTimer) { clearTimeout(pumpTimer); pumpTimer = 0; }
    }
  };
  window.__rafClock = {
    begin(cap = 16) {
      syncNow();
      maxStep = cap;
      mode = 'capped';
      if (pumpTimer) { clearTimeout(pumpTimer); pumpTimer = 0; }
      schedule();
      return ++token;
    },
    pump(step = 12) {
      syncNow();
      pumpStep = step;
      mode = 'pump';
      if (nativeId) { origCAF(nativeId); nativeId = 0; }
      schedule();
    },
    end(t) {
      if (t !== undefined && t !== token) return;
      mode = 'native';
      syncNow();
      if (pumpTimer) { clearTimeout(pumpTimer); pumpTimer = 0; }
      schedule();
    },
  };
})();"""


SAMPLER = """([control, dialog, returning]) => {
  const footer = document.querySelector('.sidebar-footer');
  const host = dialog ? document.getElementById(dialog) : footer;
  const tool = document.getElementById('sidebar-tools');
  const trigger = document.getElementById(control).querySelector('.icon').getBoundingClientRect();
  const home = [trigger.x+trigger.width/2,trigger.y+trigger.height/2];
  const frames = [];
  let at = performance.now();
  const token = window.__rafClock.begin(16);
  let resolve;
  window.directionFrames = new Promise(done => resolve=done);
  function sample(now) {
    const plate = host.querySelector('.surface-launch');
    if (plate && getComputedStyle(plate).visibility==='visible') {
      if (!frames.length) {
        at = now;
        window.__rafClock.pump(12);
      }
      const p=plate.getBoundingClientRect();
      const svg=host.querySelector('.lift-liquid[data-lift-pulling]');
      const b=svg?.getBoundingClientRect();
      const lip=svg?.querySelector('path')?.getAttribute('d')?.match(/-?[0-9.]+/g)?.map(Number);
      const shape=new DOMMatrix(getComputedStyle(plate,'::before').transform);
      frames.push({at:now-at,center:[p.x+p.width/2,p.y+p.height/2],
        local:[shape.a,shape.b], width:(dialog ? tool : host.querySelector(".search-paper")).getBoundingClientRect().width,
        pulling:!!svg, linked:svg?.hasAttribute('data-lift-linked')||false,
        pointer:b ? getComputedStyle(svg).pointerEvents : null,
        tone:svg?.querySelector('linearGradient stop')?.style.stopColor || null,
        root:lip ? [b.x+(lip[0]+lip.at(-2))/2,b.y+(lip[1]+lip.at(-1))/2] : null,
        crest:lip ? [b.x+lip[6],b.y+lip[7]] : null});
    }
    const still=dialog ? host.open : tool.hasAttribute('data-search-motion');
    if ((frames.length && !still) || now-at>790) {
      window.__rafClock.end(token);
      resolve({home,returning,frames});
    } else requestAnimationFrame(sample);
  }
  requestAnimationFrame(sample);
}"""


def minus(a, b):
    return [a[0]-b[0], a[1]-b[1]]


def angle(a, b):
    denom = hypot(*a)*hypot(*b)
    assert denom > 0, (a, b)
    return degrees(acos(max(-1, min(1, sum(a[i]*b[i] for i in range(2))/denom))))


def analysis(sample, name):
    frames = sample["frames"]
    reverse = sample["returning"]
    lobe = []
    stretching = [i for i, fr in enumerate(frames) if fr["pulling"]]
    assert len(stretching) >= 3, (name, reverse, frames)
    assert any(frames[i]["linked"] for i in stretching), (name, reverse, frames)
    assert any(not frames[i]["linked"] for i in stretching), (name, reverse, frames)
    assert all(frames[i]["pointer"] == "none" for i in stretching), name
    if reverse:
        widths = [f["width"] for f in frames]
        home = frames[-1]["center"]
        first_growth = next(i for i, w in enumerate(widths) if w > widths[0] + 1)
        assert hypot(*minus(frames[first_growth]["center"], home)) < 7, (name, widths)
        assert widths[-1] - widths[0] > 48, (name, widths)
        travel = [f["center"][1] - home[1] for f in frames[first_growth-1:]]
        assert max(travel) > 3 and min(travel) < -1, (name, travel)
        assert travel.index(max(travel)) < travel.index(min(travel)), (name, travel)
    if name == "search":
        assert not any(frames[i]["tone"] for i in stretching), name
    else:
        # Grouped sheet has a real scrim; the lip root matches its same tint.
        # No hard white seam on the darker toolbar (the search has no scrim).
        assert all("color-mix" in (frames[i]["tone"] or "") for i in stretching), (name, frames)
    for i in stretching:
        current = frames[i]
        if hypot(*current["local"]) < 1.10 or not (0 < i < len(frames)-1):
            continue
        before, after = frames[i-1], frames[i+1]
        velocity = minus(after["center"], before["center"])
        if reverse:
            velocity = [-v for v in velocity]
        if hypot(*velocity) < 2:
            continue
        lip = minus(current["crest"], current["root"])
        if hypot(*lip) > 12:
            lobe.append((angle(lip, velocity), angle(current["local"], velocity), current))
    assert len(lobe) >= 2, (name, reverse, frames)
    lip_angles, bead_angles, _ = zip(*lobe)
    assert max(lip_angles) < 58 and max(bead_angles) < 30, (name, reverse, lip_angles, bead_angles)
    key = max(lobe, key=lambda row: hypot(*row[2]["local"]))[2]
    basis = minus(key["crest"], key["root"])
    axis = key["local"]
    assert basis[0] < -3 and axis[0] < -.05, (name, reverse, basis, axis)
    if name != "search":
        assert basis[1] < -4 and axis[1] < -.16, (name, reverse, basis, axis)
    # The edge starts moving while the drop is still near its original slot,
    # not solely after a connector happens to appear across a visible gap.
    launch_frame=frames[stretching[-1 if reverse else 0]]
    home=frames[-1 if reverse else 0]["center"]
    assert hypot(*minus(launch_frame["center"],home)) < 22, (name, reverse, launch_frame, home)
    assert not frames[0 if reverse else -1]["pulling"], (name, reverse, frames[0 if reverse else -1])
    print(f"  {name:8}{' merge' if reverse else ' peel '} lip=({basis[0]:.1f},{basis[1]:.1f}) "
          f"lip error {max(lip_angles):.1f}°, bead error {max(bead_angles):.1f}°, "
          f"linked {sum(frames[i]['linked'] for i in stretching)}/{len(stretching)} frames", flush=True)


def exercise(page, session):
    e2e.post("chat_create_room", {"name":"Liquid direction fixture","client_room_id":"current-demo"})
    page.context.add_cookies([session])
    page.set_viewport_size({"width":420,"height":912})
    page.add_init_script(CLOCK)
    page.goto(e2e.origin+"/ui",wait_until="networkidle")
    q=page.locator
    errors=[]
    page.on("pageerror",lambda err:errors.append(str(err)))
    for name,button,dialog,close in [
        ("search","sidebar-search-toggle",None,None),
        ("settings","sidebar-manage","management","close-manage"),
        ("add","add-room","create-dialog","cancel-room"),
    ]:
        page.evaluate(SAMPLER,[button,dialog,False])
        sidebar_tap(page,"#"+button)
        if name=="search":
            expect(q("#filter")).to_be_focused()
        analysis(page.evaluate('directionFrames'),name)
        page.evaluate(SAMPLER,[button,dialog,True])
        if close:
            q("#"+close).tap()
            expect(q("#"+dialog)).to_be_hidden()
        else:
            q("#home").focus()
            expect(q("#filter")).to_be_hidden()
        analysis(page.evaluate('directionFrames'),name)
        expect(q(".lift-liquid, .surface-launch, [data-toolbar-lift]")).to_have_count(0)
        if close:
            expect(q("#"+button)).to_be_focused()
    # The bell has its own floating button, outside the footer toolbar.
    sidebar_tap(page, "#bell")
    expect(q("#notifications")).to_be_visible()
    expect(q("#inbox-card[data-surface-launch]")).to_have_count(0)
    page.evaluate(SAMPLER, ["bell", "notifications", True])
    q("#close-inbox").tap()
    sample = page.evaluate("directionFrames")
    frames = sample["frames"]
    assert sum(f["linked"] for f in frames) >= 2, frames
    assert hypot(*minus(frames[-1]["center"], sample["home"])) < 3, frames[-1]
    expect(q("#bell")).to_be_focused()
    expect(q(".lift-liquid, .surface-launch")).to_have_count(0)

    # Mixed rollout: the preceding CSS supported the water bridge but did
    # not signal that it could paint the new pull. Focus stays synchronous
    # with that cached stylesheet, and the source still restores normally.
    q("#sidebar-tools").evaluate("e => e.style.setProperty('--toolbar-directional-drop','0')")
    sidebar_tap(page,"#sidebar-search-toggle")
    expect(q("#filter")).to_be_focused()
    expect(q("[data-lift-pulling]")).to_have_count(0)
    page.keyboard.press("Escape")
    expect(q("#filter")).to_be_hidden()
    sidebar_tap(page,"#sidebar-manage")
    expect(q("#management")).to_be_visible()
    expect(q("[data-lift-pulling]")).to_have_count(0)
    q("#close-manage").tap()
    expect(q("#management")).to_be_hidden()
    expect(q("#sidebar-manage")).to_be_focused()
    expect(q(".lift-liquid, .surface-launch, [data-toolbar-lift]")).to_have_count(0)
    assert not errors,errors


if __name__ == "__main__":
    run(exercise,"directional toolbar lip, elastic drop and measured reverse path")
