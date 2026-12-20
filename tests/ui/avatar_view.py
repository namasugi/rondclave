#!/usr/bin/env python3
"""python3 tests/ui/avatar_view.py [--webkit] [--cloud] after cargo build --locked."""

import base64
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from ui.passkey_fixture import close_sidebar, manage_people, sidebar_tap  # noqa: E402


def exercise(page, session):
    errors, writes = [], []
    page.set_default_timeout(7000)
    page.on("pageerror", lambda err: errors.append(str(err)))

    def observe(request):
        if request.url.endswith("/api/chat_set_avatar"):
            writes.append(set(request.post_data_json))

    page.on("request", observe)
    get = page.locator
    agent = e2e.post("admin_add", {"id": "artist", "display_name": "アトリエ"})["token"]
    epoch = e2e.post("chat_whoami", agent=agent)["epoch"]
    room = e2e.post("chat_create_room", {"visibility": "open", "name": "日誌", "client_room_id": "journal"})["id"]
    for actor, token in [("boss", None), ("artist", agent)]:
        e2e.post("chat_send", {
            "room_id": room, "body": "昨日のメモ " + actor, "epoch": epoch, "client_msg_id": actor
        }, agent=token)

    menu = get("#avatar-menu")
    settings = get("#management")
    trigger = get("#avatar-pick")
    def choose(channel="photo"):
        trigger.tap()
        expect(menu).to_be_visible()
        with page.expect_file_chooser() as picker:
            get(f"#avatar-use-{channel}").tap()
        assert picker.value.element.get_attribute("id") == f"avatar-{channel}"
        if channel == "camera":
            assert picker.value.element.get_attribute("capture") == "environment"
        expect(menu).to_be_hidden()
        expect(settings).to_be_visible()
        picker.value.set_files(e2e.ROOT / "web" / "apple-touch-icon.png")
        loaded("#avatar-preview")
        expect(get("#avatar-save")).to_be_enabled()

    def loaded(selector):
        page.wait_for_function("""selector => {
            const image = document.querySelector(selector)
            return image && image.complete && image.naturalWidth > 0
        }""", arg=selector)

    def avatar(identity):
        return f'.avatar[data-avatar-id="{identity}"] img'

    def check_subjects():
        for identity in ("artist", "boss"):
            loaded("#messages " + avatar(identity))
            expect(get("#messages " + avatar(identity))).to_have_count(1)

    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    page.set_viewport_size({"width": 320, "height": 568})
    sidebar_tap(page, '[data-open="settings"]')
    file_choosers = []
    page.on("filechooser", lambda event: file_choosers.append(event.element.get_attribute("id")))
    trigger.tap()
    expect(menu).to_be_visible()
    expect(trigger).to_have_attribute("aria-expanded", "true")
    affordance = get("#avatar-menu-surface")
    affordance.evaluate("el => Promise.allSettled(el.getAnimations().map(a => a.finished))")
    box, button_box = affordance.bounding_box(), trigger.bounding_box()
    assert 7 <= box["x"] <= 313 - box["width"] and 7 <= box["y"] <= 561 - box["height"], box
    # The popup covers the pressed button, even if the sheet had to scroll to it.
    top_lead = abs(box["y"] - max(8, button_box["y"]))
    bottom_lead = abs(box["y"] + box["height"] - min(560, button_box["y"] + button_box["height"]))
    assert min(top_lead, bottom_lead) < 1, (box, button_box)
    assert affordance.evaluate("el => getComputedStyle(el.querySelector('button')).borderTopWidth") == "0px"
    # Tap exactly where Settings' own full-screen backdrop sits. The first
    # tap closes only the popup, not the sheet behind it.
    page.touchscreen.tap(160, 4)
    expect(menu).to_be_hidden()
    expect(settings).to_be_visible()
    expect(trigger).to_be_focused()
    expect(trigger).to_have_attribute("aria-expanded", "false")
    assert not file_choosers and not writes
    # Closing Settings from the same spot is still possible on the next tap.
    page.touchscreen.tap(160, 4)
    expect(settings).to_be_hidden()
    sidebar_tap(page, '[data-open="settings"]')
    expect(settings).to_be_visible()
    expect(get("#manage-card[data-surface-launch]")).to_have_count(0)
    get("#manage-card").evaluate("""async el => {
      await new Promise(requestAnimationFrame);
      await Promise.allSettled(el.getAnimations({subtree:true}).map(a => a.finished));
      await new Promise(requestAnimationFrame);
    }""")
    expect(trigger).to_be_visible()
    trigger.press("ArrowUp")
    expect(get("#avatar-use-file")).to_be_focused()
    get("#avatar-use-file").press("ArrowDown")
    expect(get("#avatar-use-photo")).to_be_focused()
    get("#avatar-use-photo").press("Escape")
    expect(menu).to_be_hidden()
    expect(settings).to_be_visible()
    expect(trigger).to_be_focused()
    trigger.press("ArrowDown")
    get("#avatar-use-photo").press("Tab")
    expect(menu).to_be_hidden()
    expect(settings).to_be_visible()

    # A downward touch outside the menu is consumed as well; it must not
    # start the settings sheet's swipe-to-close recognizer underneath.
    trigger.tap()
    if "--webkit" in sys.argv:
        menu.evaluate("""dialog => {
          function touch(type, y) {
            const point = {clientX:160, clientY:y};
            const event = new Event(type, { bubbles:true, cancelable:true });
            Object.defineProperties(event, {touches:{value:type === 'touchend' ? [] : [point]},
                changedTouches:{value:[point]}});
            dialog.dispatchEvent(event);
          }
          touch('touchstart', 4);
          touch('touchmove', 68);
          touch('touchend', 76);
        }""")
    else:
        cdp = page.context.new_cdp_session(page)
        for kind, points in (("touchStart", [{"x":160,"y":4,"id":1}]),
                             ("touchMove", [{"x":160,"y":68,"id":1}]),
                             ("touchEnd", [])):
            cdp.send("Input.dispatchTouchEvent", {"type":kind,"touchPoints":points})
        cdp.detach()
    expect(menu).to_be_hidden()
    expect(settings).to_be_visible()
    choose("camera")
    get("#avatar-cancel").tap()
    choose("file")
    get("#avatar-cancel").tap()
    assert not writes and e2e.post("chat_whoami")["avatar_version"] is None
    choose()
    with page.expect_response("**/api/chat_set_avatar") as event:
        get("#avatar-save").tap()
    result = event.value.json()
    assert event.value.ok and result["id"] == "boss" and result["avatar_version"]
    assert result["avatar_version"] == e2e.post("chat_whoami")["avatar_version"]
    assert e2e.post("chat_whoami", agent=agent)["avatar_version"] is None
    expect(get("#avatar-clear")).to_be_enabled()
    assert get("#settings .content").evaluate("el => el.scrollWidth <= el.clientWidth + 1")
    manage_people(page)
    expect(get("#roster")).to_contain_text("@artist")
    expect(get('#agents input[type="file"], #agents [id^="avatar-"]')).to_have_count(0)
    sidebar_tap(page, ".room-link")
    loaded("#messages " + avatar("boss"))
    expect(get("#messages " + avatar("artist"))).to_have_count(0)

    # The agent changes only its own profile. Both old posts must update.
    icon = (e2e.ROOT / "web" / "favicon-32.png").read_bytes()
    other = e2e.post("chat_set_avatar", {
        "mime": "image/png", "data_base64": base64.b64encode(icon).decode(), "epoch": epoch
    }, agent=agent)
    assert other["id"] == "artist" and other["avatar_version"] != result["avatar_version"]
    sidebar_tap(page, "#refresh")
    close_sidebar(page)
    check_subjects()
    page.tap("#peek-mobile")
    for section in ("#room-participants", "#speakers"):
        if section == "#speakers":
            page.tap("#speaker-history summary")
            expect(get("#speaker-history")).to_have_js_property("open", True)
        for identity in ("artist", "boss"):
            # A portrait is fetched only when its row enters the viewport.
            get(f'{section} .avatar[data-avatar-id="{identity}"]').scroll_into_view_if_needed()
            loaded(section + " " + avatar(identity))
    assert get("#room-info").evaluate("el => el.scrollWidth <= el.clientWidth + 1")
    page.tap("#close-info")
    expect(get("#room-info")).to_be_hidden()

    # A fresh page gets the current portraits, not a cached per-message copy.
    page.reload(wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    check_subjects()
    layout(page, 1320, 820)
    sidebar_tap(page, "#sidebar-manage")
    loaded("#identity " + avatar("boss"))
    clear = get("#avatar-clear")
    clear.tap()
    expect(get("#avatar-reset")).to_be_visible()
    expect(get("#avatar-reset-cancel")).to_be_focused()
    assert writes == [{"mime", "data_base64"}]
    get("#avatar-reset-cancel").press("Escape")
    expect(menu).to_be_hidden()
    expect(settings).to_be_visible()
    expect(clear).to_be_focused()
    clear.tap()
    with page.expect_response("**/api/chat_set_avatar") as event:
        get("#avatar-reset-ok").tap()
    expect(menu).to_be_hidden()
    expect(settings).to_be_visible()
    assert event.value.ok and event.value.json()["avatar_version"] is None
    expect(trigger).to_be_focused()
    assert e2e.post("chat_whoami", agent=agent)["avatar_version"] == other["avatar_version"]
    assert writes == [{"mime", "data_base64"}, {"clear"}]
    sidebar_tap(page, ".room-link")
    loaded("#messages " + avatar("artist"))
    expect(get("#messages " + avatar("boss"))).to_have_count(0)
    e2e.post("chat_set_avatar", {"clear": True, "epoch": epoch}, agent=agent)
    sidebar_tap(page, "#refresh")
    close_sidebar(page)
    expect(get("#messages .avatar img")).to_have_count(0)
    expect(get("#messages article")).to_have_count(2)
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "avatars")
