#!/usr/bin/env python3
"""Touch navigation on a disposable loopback hub. Run with [--cloud] [--webkit]."""
import re
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from ui.passkey_fixture import close_sidebar, open_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    page.set_default_timeout(7000)
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    token = e2e.post("admin_add", {"id": "peer", "display_name": "エコー"})["token"]
    epoch = e2e.post("chat_whoami", agent=token)["epoch"]
    room = e2e.post("chat_create_room", {
        "name": "談話室", "client_room_id": "touch", "visibility": "open"})["id"]
    e2e.post("chat_create_room", {"name": "別室", "client_room_id": "other"})
    for n in range(12):
        e2e.post("chat_send", {"room_id": room, "client_msg_id": str(n), "body": "投稿 " + str(n)})
    e2e.post("chat_send", {"room_id": room, "client_msg_id": "wide", "body": "```\n" + "wide " * 42 + "\n```"})
    e2e.post("chat_send", {"room_id": room, "client_msg_id": "own", "body": "自分のメッセージ"})
    e2e.post("chat_send", {"room_id": room, "client_msg_id": "reply", "body": "他の人のメッセージ",
                          "epoch": epoch}, agent=token)
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    split, drawer, panel = get("#split"), get("#room-drawer"), get("#sidebar")
    home = get(".room-link").filter(has_text="談話室")
    mine = get("#messages .text").filter(has_text="自分のメッセージ")
    other = get("#messages .text").filter(has_text="他の人のメッセージ")
    expect(get("#welcome h1")).to_have_accessible_name("Rondclave")
    expect(panel).to_be_visible()
    close_sidebar(page)
    expect(get("#room .back, #close-drawer")).to_have_count(0)
    get("#open-drawer").focus()
    page.keyboard.press("Enter")
    expect(drawer).to_be_visible()
    expect(get("#room-drawer #home")).to_be_visible()
    expect(get("#room-drawer #control")).to_be_visible()
    expect(get("#drawer-fold")).to_have_accessible_name("サイドバーを閉じる")
    close_sidebar(page)
    expect(get("#open-drawer")).to_be_focused()
    sidebar_tap(page, home)
    expect(other).to_be_visible()
    page.fill("#body", "未送信の下書き")
    get("#body").blur()
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)

    def touch(kind, *points):
        if cdp:
            cdp.send("Input.dispatchTouchEvent", {
                "type": "touch" + kind,
                "touchPoints": [{"id": i, "x": x, "y": y} for i, (x, y) in enumerate(points)]
                if kind in ("Start", "Move") else []})
        else:
            # WebKit has no CDP; use the same pointer handlers without claiming
            # to exercise the OS's own edge gesture or native scrolling.
            event = {"Start": "down", "Move": "move", "End": "up", "Cancel": "cancel"}[kind]
            page.evaluate("""([event, points]) => points.forEach(([x,y], i) => {
                const target = document.elementFromPoint(x,y) || document.body;
                target.dispatchEvent(new PointerEvent('pointer' + event, {
                    bubbles:true, pointerType:'touch', pointerId:i+1, isPrimary:!i, clientX:x, clientY:y
                }));
            })""", [event, points])

    def swipe(target, dx=135, dy=0, *, cancel=False, preview=False, turn=False, retract=False, gutter=False):
        target.scroll_into_view_if_needed()
        box = target.bounding_box()
        x = box["x"] + box["width"] * (.65 if dx < 0 else .25)
        y = box["y"] + box["height"] / 2
        if gutter:
            x = box["x"] + box["width"] * .32
            assert target.evaluate("(n, [x,y]) => document.elementFromPoint(x,y) === n", [x, y])
        touch("Start", (x, y))
        for i in range(1, 6):
            touch("Move", (x + dx * i / 5, y + dy * i / 5))
        if preview:
            assert page.evaluate("""async () => {
                await new Promise(requestAnimationFrame);
                const r = document.querySelector('#sidebar').getBoundingClientRect();
                return r.left < -10 && r.right > 30;
            }""")
            assert drawer.evaluate("el => el.matches(':modal')")
            # The two facets meet at the finger while the draft stays mounted.
            under = get("main").bounding_box()
            front = panel.bounding_box()
            assert abs(front["x"] + front["width"] - under["x"]) < 2, (front, under)
            assert 28 < under["x"] < 360
            assert panel.evaluate("el => getComputedStyle(el).transform.startsWith('matrix3d')")
        if turn:
            edge = get("main").bounding_box()
            info = get("#room-info").bounding_box()
            assert abs(edge["x"] + edge["width"] - info["x"]) < 2, (edge, info)
            assert 28 < info["x"] < 360
            assert get("#room-info").evaluate("el => getComputedStyle(el).transform.startsWith('matrix3d')")
        if retract:
            dx = dx / 10
            touch("Move", (x + dx, y + dy))
        touch("Cancel" if cancel else "End", (x + dx, y + dy))
        get("#room-info").evaluate("n => Promise.allSettled(n.getAnimations().map(a => a.finished))")
        panel.evaluate("""async el => {
            await new Promise(requestAnimationFrame);
            await Promise.all(el.getAnimations().map(anim => anim.finished.catch(() => {})));
            await new Promise(requestAnimationFrame);
        }""")

    def still_here():
        expect(split).to_have_attribute("data-page", "room")
        expect(get("#body")).to_have_value("未送信の下書き")
        expect(drawer).to_be_hidden()
        expect(get("#room-info")).to_be_hidden()
        expect(panel).to_be_hidden()
        expect(get("#replying")).to_be_hidden()
        assert get("main").bounding_box()["x"] == 0

    swipe(mine, dx=29)
    still_here()
    swipe(get("#title"), preview=True, cancel=True)
    still_here()
    swipe(get("#body"))
    still_here()
    pre = get("#messages pre")
    pre.evaluate("el => el.scrollLeft = 150")
    swipe(pre)
    still_here()
    if cdp:
        assert pre.evaluate("el => el.scrollLeft < 150")
    swipe(mine, dx=-112, retract=True)
    still_here()
    expect(get(".swipe-delete")).to_have_count(0)
    swipe(mine, dx=-115)
    expect(get(".swipe-delete")).to_be_visible()
    expect(get("#room-info")).to_be_hidden()
    swipe(mine)  # Close the exposed action, don't leave the room.
    expect(get(".swipe-delete")).to_have_count(0)
    still_here()

    # The empty part of our row and its timestamp still turn to room info.
    short = get("article.deletable").filter(has=get(".text", has_text=re.compile(r"^\s*投稿 11\s*$")))
    for target, gutter in [(short.locator(".message-line"), True), (short.locator("time"), False)]:
        swipe(target, dx=-112, gutter=gutter)
        expect(get(".swipe-delete")).to_have_count(0)
        expect(get("#room-info")).to_be_visible()
        swipe(get("#info-header"), turn=True)
        still_here()

    # An expanding pinch cancels even a right-moving primary pointer.
    touch("Start", (240, 290), (155, 290))
    for i in range(1, 9):
        touch("Move", (240 + i * 15, 290), (155 - i * 15, 290))
    touch("End", (360, 290), (35, 290))
    still_here()
    assert page.evaluate("visualViewport.scale") == 1
    assert page.evaluate("getComputedStyle(document.documentElement).overscrollBehaviorX") == "none"
    before = get("#feed").evaluate("el => el.scrollTop")
    swipe(get("#feed"), dx=100, dy=145)
    still_here()
    if cdp:
        assert get("#feed").evaluate("el => el.scrollTop") < before

    # A left swipe rotates to information; a reversal or a cancelled contact
    # must leave the same conversation and draft in place.
    # The title is pointer-transparent. Move deletable rows away from the
    # start coordinate before exercising the bare conversation surface.
    get("#feed").evaluate("n => {n.scrollTop = 0}")
    page.wait_for_function("() => document.getElementById('feed').scrollTop === 0")
    swipe(get("#title"), dx=-127, turn=True, retract=True)
    still_here()
    swipe(get("#title"), dx=-118, turn=True, cancel=True)
    still_here()
    swipe(get("#title"), dx=-134, turn=True)
    expect(get("#room-info")).to_be_visible()
    expect(get("#context-name")).to_have_text("談話室")
    expect(drawer).to_be_hidden()
    swipe(get("#info-header"), turn=True, retract=True)
    expect(get("#room-info")).to_be_visible()
    swipe(get("#info-header"), turn=True)
    still_here()
    page.click("#peek-mobile")
    expect(get("#room-info")).to_be_visible()
    page.click("#close-info")
    expect(get("#room-info")).to_be_hidden()
    sidebar_tap(page, "#bell", method="click")
    swipe(get("#inbox-grip"))
    expect(get("#notifications")).to_be_visible()
    page.click("#close-inbox")
    expect(get("#notifications")).to_be_hidden()
    expect(get("#bell")).to_be_focused()
    close_sidebar(page)
    still_here()
    previous = page.evaluate("[history.length, history.state]")
    other.scroll_into_view_if_needed()
    position = get("#feed").evaluate("el => el.scrollTop")
    original = other.element_handle()
    # The fading title must not consume touches over the transcript.
    header = get("#title").bounding_box()
    toolbar = get("#peek-mobile").bounding_box()
    expect(get("#title")).to_have_css("opacity", "0", timeout=6500)
    assert get("#title").bounding_box() == header
    assert get("#peek-mobile").bounding_box() == toolbar
    swipe(get("#title"), preview=True)
    expect(get("#sidebar .sidebar-head")).to_be_focused()
    expect(home).to_have_attribute("aria-current", "page")
    assert abs(panel.bounding_box()["width"] - page.evaluate("innerWidth")) < 1
    swipe(home, dx=-44)
    expect(drawer).to_be_visible()
    swipe(home, dx=-122, cancel=True)
    expect(drawer).to_be_visible()
    swipe(get(".room-link").filter(has_text="別室"), dx=-125, preview=True)
    still_here()
    page.tap("#open-drawer")
    home.tap()
    still_here()
    page.tap("#open-drawer")
    page.keyboard.press("Escape")
    still_here()
    page.tap("#open-drawer")
    get("#drawer-fold").tap()
    still_here()
    assert abs(get("#feed").evaluate("el => el.scrollTop") - position) <= 1
    assert original.evaluate("el => el.isConnected")
    assert page.evaluate("[history.length, history.state]") == previous
    page.emulate_media(reduced_motion="reduce")
    layout(page, 320, 568)
    swipe(get("#title"))
    expect(drawer).to_be_visible()
    assert panel.evaluate("el => !el.getAnimations().length && el.scrollWidth === el.clientWidth")
    get(".room-link").filter(has_text="別室").tap()
    expect(drawer).to_be_hidden()
    expect(get("#title")).to_have_text("別室")
    expect(get("#title")).to_have_css("opacity", "1")
    expect(get("#body")).to_have_value("")
    swipe(get("#feed"), dx=-123)
    expect(get("#room-info")).to_be_visible()
    expect(get("#context-name")).to_have_text("別室")
    assert get("#room-info").evaluate("n => !n.getAnimations().length")
    swipe(get("#info-header"))
    expect(get("#room-info")).to_be_hidden()
    swipe(get("#feed"))
    home.tap()
    still_here()
    swipe(get("#title"))
    layout(page, 1280, 800)  # Rotation restores the standard sidebar.
    expect(drawer).to_be_hidden()
    expect(get("#split > #sidebar")).to_be_visible()
    swipe(get("#title"))
    expect(drawer).to_be_hidden()
    expect(split).to_have_attribute("data-page", "room")
    layout(page, 390, 780)
    sidebar_tap(page, "#home")
    expect(split).to_have_attribute("data-page", "welcome")
    expect(get("#welcome h1")).to_have_accessible_name("Rondclave")
    expect(get("main .room-link, main .back")).to_have_count(0)
    swipe(get("#welcome"))
    expect(drawer).to_be_visible()
    close_sidebar(page)
    assert page.url == e2e.origin + "/ui"
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "room navigation")
