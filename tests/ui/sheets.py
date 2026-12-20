#!/usr/bin/env python3
"""Owner overlays on a disposable Hub: sheets.py [--cloud] [--webkit]."""
import sys
import time

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import close_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    page.set_default_timeout(7000)
    errors, decisions = [], []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on("request", lambda req: decisions.append(req.url)
            if req.url.endswith(("/admin_approve", "/admin_cancel_invite")) else None)
    room = e2e.post("chat_create_room", {"name": "読書室", "client_room_id": "sheets"})["id"]
    for i in range(16):
        e2e.post("chat_send", {"room_id": room, "body": f"投稿 {i}", "client_msg_id": f"post-{i}"})
    page.context.add_cookies([session])
    page.add_init_script("""(() => {
        window.createInputs = [];
        window.starts = {};
        document.addEventListener('focusin', e => {
            if (e.target.matches('#create :is(input, textarea, select)')) createInputs.push(e.target.id);
        });
        // The first visible object is the round button, not the full paper.
        const presses = new WeakMap();
        function center(node) {
          const {x, y, width, height} = node.getBoundingClientRect();
          return [x + width/2, y + height/2];
        }
        document.addEventListener('click', e => {
          const button = e.target.closest('#sidebar-manage, #add-room');
          if (button) presses.set(e, [button.id, center(button.querySelector('.icon'))]);
        }, true);
        document.addEventListener('click', e => {
          const press = presses.get(e);
          if (!press) return;
          const [id, source] = press;
          const panel = document.querySelector(id === 'add-room' ? '#create' : '#manage-card');
          const plate = panel.closest('dialog').querySelector('.surface-launch');
          starts[id] = plate && {source, plate:center(plate), paper:getComputedStyle(panel).clipPath};
        });
    })()""")
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    inbox, card, bell = get("#notifications"), get("#inbox-card"), get("#bell")
    panel, field, feed = get("#room-info"), get("#body"), get("#feed")
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)

    def settled(node):
        expect(node.locator("xpath=self::*[@data-surface-launch or @data-search-motion]")).to_have_count(0)
        node.evaluate("""async n => {
          await new Promise(requestAnimationFrame);
          await Promise.all(n.getAnimations().map(a => a.finished.catch(() => {})));
          await new Promise(requestAnimationFrame);
        }""")

    def drag(selector, dy, dx=0, cancel=False, y_offset=14, points=None, step=.032):
        # Real touch, including native scroll arbitration, on Chromium. WebKit's
        # automation protocol lacks touch drags; replay the same DOM sequence.
        target = get(selector)
        x, y = target.evaluate("""(n, offset) => {
          const r = n.getBoundingClientRect();
          return [r.x + r.width * .42, r.y + offset];
        }""", y_offset)
        assert target.evaluate("(n,[x,y]) => n.contains(document.elementFromPoint(x,y))", [x, y])
        points = points or [[dx*i/5, dy*i/5] for i in range(1, 6)]
        if cdp:
            stamp = time.time()

            def dispatch(kind, positions):
                nonlocal stamp
                cdp.send("Input.dispatchTouchEvent", {"type": "touch" + kind, "touchPoints": positions,
                                                      "timestamp": stamp})
                stamp += step
            dispatch("Start", [{"x": x, "y": y}])
            for a, b in points:
                dispatch("Move", [{"x": x + a, "y": y + b}])
            dispatch("Cancel" if cancel else "End", [])
        else:
            page.evaluate("""([x,y,points,cancel,step]) => {
              const target = document.elementFromPoint(x,y);
              let stamp = performance.now(), last = {};
              function send(type, point) {
                const e = new Event(type, {bubbles:true, cancelable:true});
                Object.defineProperties(e, { touches:{value:point ? [point] : []},
                  changedTouches:{value:[point || last]}, timeStamp:{value:stamp} });
                stamp += step * 1000;
                target.dispatchEvent(e);
                if (point) last = point;
              }
              send('touchstart', {clientX:x,clientY:y});
              points.forEach(([a,b]) => send('touchmove', {clientX:x+a,clientY:y+b}));
              send(cancel ? 'touchcancel' : 'touchend', null);
            }""", [x, y, points, cancel, step])

    def from_button(button, source=None):
        first = page.evaluate("id => starts[id]", button)
        assert first and first["paper"] == "inset(50% round 50%)", first
        assert all(abs(a-b) < 2 for a,b in zip(first["source"],first["plate"])), first
        if source: # Before the inline search has time to move the anchored button.
            assert source["x"] < first["source"][0] < source["x"] + source["width"]
            assert source["y"] < first["source"][1] < source["y"] + source["height"]

    def anchored(panel, trigger):
        box, source = panel.bounding_box(), trigger.bounding_box()
        assert abs(box["y"] - source["y"]) <= 2, (box, source)
        assert box["x"] <= source["x"] + source["width"] / 2 <= box["x"] + box["width"], (box, source)

    def opened():
        sidebar_tap(page, bell)
        expect(page.get_by_role("dialog", name="お知らせ")).to_be_visible()
        settled(card)
        anchored(card, bell)
        expect(get("#close-inbox")).to_be_focused()
        assert inbox.evaluate("d => d.matches(':modal')")
        assert card.evaluate("""c => {
          const r = c.getBoundingClientRect();
          return r.left >= 0 && r.right <= innerWidth + 1 && r.top >= 0 &&
            r.bottom <= innerHeight + 1 && c.scrollWidth <= c.clientWidth;
        }""")

    def closed():
        expect(inbox).to_be_hidden()
        expect(bell).to_be_focused()
        expect(get("#pending-invites article")).to_have_count(0)
        expect(field).to_have_value("未送信")
        assert page.evaluate("[history.length,history.state]") == history
        close_sidebar(page)

    # Both management and creation are independent top layers. Swiping the
    # gripper, Escape and the close affordance each return to the sidebar.
    history = page.evaluate("[history.length,history.state]")
    for how in ("swipe", "escape", "button"):
        sidebar_tap(page, "#sidebar-manage")
        expect(get("#management")).to_be_visible()
        settled(get("#manage-card"))
        assert get("#management").evaluate("d=>d.matches(':modal')")
        if how == "swipe":
            from_button("sidebar-manage")
            drag("#manage-grip", 0, 55)
            expect(get("#management")).to_be_visible()
            drag("#manage-grip", 8, points=[[8,0],[12,18],[12,54],[12,8]])
            settled(get("#manage-card"))
            expect(get("#management")).to_be_visible()
            # The first x-motion is deliberate, but it isn't a permanent lock.
            drag("#manage-grip", 72, points=[[11,2],[12,14],[12,38],[12,72]], step=.065)
        elif how == "escape":
            page.keyboard.press("Escape")
        else:
            get("#manage-people").tap()
            expect(get("#agents")).to_be_visible()
            get("#manage-back").tap()
            expect(get("#settings")).to_be_visible()
            get("#close-manage").tap()
        expect(get("#management")).to_be_hidden()
        expect(get("#sidebar-manage")).to_be_focused()
    assert page.evaluate("[history.length,history.state]") == history

    # Hiding the create sheet must not discard its unfinished draft.
    sidebar_tap(page, "#add-room")
    settled(get("#create"))
    assert get("#create-dialog").evaluate("d=>d.matches(':modal')")
    from_button("add-room")
    expect(get("#create-title")).to_be_focused()
    assert not page.evaluate("createInputs"), "Do not focus the input even briefly on open"
    page.keyboard.press("Tab")
    expect(get("#room-name")).to_be_focused()
    get("#room-name").fill("あとで作る")
    drag("#create-grip", 32, points=[[7,0],[9,6],[10,16],[10,24],[10,32]], step=.009)
    expect(get("#create")).to_be_hidden()
    sidebar_tap(page, "#add-room")
    expect(get("#room-name")).to_have_value("あとで作る")
    get("#cancel-room").tap()
    expect(get("#create")).to_be_hidden()

    # Capture the tap before inline search collapses. Re-opening and closing
    # mid-flight must not leave a clipped or transparent card.
    get("#sidebar-search-toggle").tap()
    settled(get("#sidebar-tools"))
    source = get("#add-room").bounding_box()
    page.evaluate("createInputs.length = 0")
    get("#add-room").tap()
    settled(get("#create"))
    from_button("add-room", source)
    assert not page.evaluate("createInputs")
    expect(get("#create-title")).to_be_focused()
    expect(get("#filter")).to_be_hidden()
    page.keyboard.press("Escape")
    expect(get("#create-dialog")).to_be_hidden()
    expect(get("#add-room")).to_be_focused()
    page.evaluate("() => { document.getElementById('sidebar-manage').click(); document.getElementById('close-manage').click(); }")
    expect(get("#management")).to_be_hidden()
    page.emulate_media(reduced_motion="reduce")
    for trigger, panel_id, close in (("sidebar-manage", "manage-card", "close-manage"),
                                     ("add-room", "create", "cancel-room")):
        get("#" + trigger).tap()
        surface = get("#" + panel_id)
        expect(surface).to_be_visible()
        assert surface.evaluate("""node => !node.getAnimations().length && [...node.children].every(
          child => child.hidden || getComputedStyle(child).opacity === '1')""")
        get("#" + close).tap()
        expect(surface).to_be_hidden()
    page.emulate_media(reduced_motion="no-preference")

    sidebar_tap(page, ".room-link")
    expect(get("#messages article")).to_have_count(16)
    field.fill("未送信")
    field.blur()
    position = feed.evaluate("f => f.scrollTop = 60")
    opened()
    expect(get("#inbox-status")).to_have_text("参加申請はありません。")
    expect(get("#inbox-clear")).to_be_visible()
    assert card.bounding_box()["y"] < 150
    assert "未送信" not in page.evaluate("JSON.stringify(history.state)")
    drag("#inbox-grip", -15)
    settled(card)
    drag("#inbox-grip", -28, 78)
    settled(card)
    drag("#inbox-grip", -54, cancel=True)
    settled(card)
    expect(inbox).to_be_visible()
    drag("#inbox-grip", -62, points=[[8,-1],[9,-14],[10,-31],[10,-62]])
    closed()
    assert abs(feed.evaluate("f => f.scrollTop") - position) <= 1
    opened()
    page.keyboard.press("Escape")
    closed()
    opened()
    page.touchscreen.tap(60, 690)
    closed()
    opened()
    drag("#inbox-grip", 0, 120)
    get("#close-inbox").tap()
    closed()

    # A stale response after dismissal may not put identities or numbers back.
    gate = page.evaluate_handle("""() => {
        const fetch = window.fetch, gate = {};
        const release = new Promise(resolve => { gate.release = resolve; });
        window.fetch = async (...args) => {
            if (args[0] !== '/api/admin_access') return fetch(...args);
            window.fetch = fetch;
            await release;
            return Response.json({invites:[{id:'late', display_name:'遅延テスト', method:'code',
                status:'pending', permission:'read', expires:1900000000}]});
        };
        return gate;
    }""")
    opened()
    get("#close-inbox").tap()
    closed()
    gate.evaluate("g => g.release()")
    settled(card)
    expect(get("#pending-invites article")).to_have_count(0)
    expect(get("#pending-count")).to_be_hidden()

    # Populate a scrollable list without enrolling users. Actual approval,
    # rejection, refresh and provider verification run in auth_access/sso_invite.
    rows = [{"id": f"fixture-{i}", "method": "code", "permission": "read", "status": "pending",
             "display_name": f"参加者 {i}", "expires": 1900000000} for i in range(8)]
    page.route("**/api/admin_access", lambda route: route.fulfill(json={"invites": rows}))
    page.set_viewport_size({"width": 320, "height": 568})
    page.emulate_media(color_scheme="dark")
    opened()
    scroll = get("#inbox-scroll")
    expect(get(".approval-number")).to_have_count(8)
    expect(get("#inbox-clear")).to_be_hidden()
    get(".approval-number").first.fill("123")
    get("#refresh-inbox").tap()
    expect(get(".approval-number").first).to_have_value("123")
    assert scroll.evaluate("n => n.scrollWidth <= n.clientWidth && n.scrollHeight > n.clientHeight")
    # Soft keyboard and a panned visual viewport must leave the close button
    # and editable number visible in the same clipped sheet.
    number = get(".approval-number").first
    number.tap()
    expect(number).to_be_focused()
    page.evaluate("""() => {
      const vp = visualViewport;
      Object.defineProperties(vp, {
        height:{value:314, configurable:true}, offsetTop:{value:87, configurable:true}, scale:{value:1, configurable:true}
      });
      vp.dispatchEvent(new Event('resize'));
    }""")
    expect(get("html[data-typing]")).to_have_count(1)
    settled(card)
    for n in (number, get("#close-inbox")):
        rect = n.bounding_box()
        assert rect["y"] >= 87 and rect["y"] + rect["height"] <= 402, rect
    get("#close-inbox").focus()
    page.evaluate("""() => {
      delete visualViewport.height; delete visualViewport.offsetTop; delete visualViewport.scale;
      visualViewport.dispatchEvent(new Event('resize'));
    }""")
    expect(get("html[data-typing]")).to_have_count(0)
    scroll.evaluate("n => n.scrollTop = 237")
    drag("#inbox-scroll", 128, y_offset=46)
    expect(inbox).to_be_visible()
    if cdp:
        page.wait_for_function("document.querySelector('#inbox-scroll').scrollTop < 237")
    # End the first fling before starting a fresh gesture at the boundary.
    scroll.evaluate("""async n => {
        for (let prev, i=0, stable=0; stable<5 && i<90; i++) {
            await new Promise(requestAnimationFrame);
            stable = n.scrollTop === prev ? stable+1 : 0;
            prev = n.scrollTop;
        }
        n.scrollTop = 0;
        await new Promise(requestAnimationFrame);
    }""")
    drag("#invite-inbox-title", 108)
    expect(inbox).to_be_visible()
    drag("#inbox-grip", -63, step=.058)
    closed()
    page.unroute("**/api/admin_access")
    assert not decisions
    # Both surfaces can be in motion briefly; the anchor follows the bell.
    page.evaluate("""() => {
        document.getElementById('open-drawer').click();
        document.getElementById('bell').click();
    }""")
    expect(inbox).to_be_visible()
    settled(get("#sidebar"))
    settled(card)
    anchored(card, bell)
    page.keyboard.press("Escape")
    closed()

    # Information has its own full face, never an anchored inbox sheet.
    get("#peek-mobile").tap()
    settled(panel)
    expect(get("#close-info")).to_be_focused()
    assert panel.get_attribute("aria-modal") is None
    assert panel.bounding_box()["width"] == page.viewport_size["width"]
    expect(get("main")).to_have_js_property("inert", True)
    drag("#info-header", -55)
    expect(panel).to_be_visible()
    page.keyboard.press("Escape")
    expect(panel).to_be_hidden()
    expect(get("#peek-mobile")).to_be_focused()
    expect(field).to_have_value("未送信")

    # A swipe on the picker handle closes it without adding a reaction.
    get("#messages article").last.locator(".more").tap()
    get(".emoji-more").tap()
    picker = get("#emoji-dialog")
    settled(picker)
    drag(".emoji-grip", 137, y_offset=9)
    expect(picker).to_have_count(0)
    expect(get(".emoji-more")).to_be_focused()
    page.keyboard.press("Escape")

    page.set_viewport_size({"width": 1160, "height": 740})
    opened()
    rect = card.bounding_box()
    assert rect["y"] < 160
    page.keyboard.press("Escape")
    closed()
    page.emulate_media(color_scheme="light", reduced_motion="reduce")
    opened()
    assert not card.evaluate("c => c.getAnimations().length")
    get("#close-inbox").click()
    closed()
    page.set_viewport_size({"width": 1280, "height": 790})
    get("#peek-mobile").click()
    expect(panel).to_be_visible()
    expect(get("#sidebar")).to_be_visible()
    assert not panel.evaluate("n => n.getAnimations().length")
    get("#close-info").click()
    expect(panel).to_be_hidden()
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "notification sheet and room information")
