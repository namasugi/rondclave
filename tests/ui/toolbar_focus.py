#!/usr/bin/env python3
"""Touch the real overlays, preserving DOM focus without a toolbar frame."""

from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import sidebar_tap


def style(button):
    return button.evaluate("""b => {
        const c = getComputedStyle(b);
        return {focused:document.activeElement === b, visible:b.matches(':focus-visible'),
                outline:c.outlineStyle, width:parseFloat(c.outlineWidth)};
    }""")


def no_frame(button, scene):
    mark = style(button)
    assert mark["focused"], (scene, mark)
    assert mark["outline"] == "none" or mark["width"] == 0, (scene, mark)


def key_frame(button):
    mark = style(button)
    assert mark["focused"] and mark["outline"] != "none" and mark["width"] >= 2, mark


def exercise(page, session):
    room = e2e.post("chat_create_room", {"name": "紙見本", "client_room_id": "toolbar"})["id"]
    e2e.post("chat_send", {"room_id": room, "body": "検証用の会話", "client_msg_id": "paper"})
    page.context.add_cookies([session])
    click = page.locator
    bell = click("#bell")
    inbox = click("#notifications")
    close_bell = click("#close-inbox")
    opener = click("#open-drawer")
    drawer = click("#room-drawer")

    def first_and_return(mode):
        page.goto(e2e.origin + "/ui", wait_until="networkidle")
        expect(drawer).to_be_visible()
        # An app moving focus with no preceding input should also be safe.
        bell.focus()
        no_frame(bell, mode + " fresh programmatic focus")
        sidebar_tap(page, "#bell")
        expect(inbox).to_be_visible()
        no_frame(close_bell, mode + " native autofocus")
        close_bell.tap()
        expect(inbox).to_be_hidden()
        expect(bell).to_be_focused()
        no_frame(bell, mode + " actual tap restores the bell")

    first_and_return("browser")
    page.add_init_script("Object.defineProperty(navigator,'standalone',{value:true})")
    first_and_return("home screen")

    # A stale keyboard focus heuristic can survive programmatic focus
    # restoration in Safari. The next real touch chooses the visual mode.
    bell.press("Enter")
    expect(inbox).to_be_visible()
    key_frame(close_bell)
    close_bell.tap()
    expect(inbox).to_be_hidden()
    expect(bell).to_be_focused()
    no_frame(bell, "hardware activation then touch close")
    for control in ("#refresh", "#drawer-fold", "#sidebar-search-toggle", "#sidebar-manage", "#add-room"):
        target = click(control)
        target.focus()
        no_frame(target, control + " touch-mode focus")

    # Keyboard input immediately gets the normal indicator back, even
    # when display-mode is standalone and primary pointer is coarse.
    bell.press("Enter")
    expect(inbox).to_be_visible()
    key_frame(close_bell)
    page.keyboard.press("Tab")
    expect(click("html")).to_have_attribute("data-focus-input", "keyboard")
    # WebKit's default tab order can skip buttons, depending on the
    # platform keyboard setting. Move focus as the app normally does.
    close_bell.focus()
    key_frame(close_bell)
    page.keyboard.press("Escape")
    expect(inbox).to_be_hidden()
    key_frame(bell)

    click("#drawer-fold").tap()
    expect(drawer).to_be_hidden()
    no_frame(opener, "return to floating opener")
    sidebar_tap(page, ".room-link")
    click("#peek-mobile").tap()
    expect(click("#room-info")).to_be_visible()
    click("#close-info").tap()
    expect(click("#room-info")).to_be_hidden()
    no_frame(click("#peek-mobile"), "return to room info trigger")

    page.emulate_media(color_scheme="dark", reduced_motion="reduce")
    sidebar_tap(page, "#bell")
    expect(inbox).to_be_visible()
    close_bell.tap()
    expect(inbox).to_be_hidden()
    no_frame(bell, "dark, reduced motion, bell")

    page.set_viewport_size({"width": 820, "height": 1000})
    expect(drawer).to_be_hidden()
    bell.press("Enter")
    expect(inbox).to_be_visible()
    key_frame(close_bell)
    page.keyboard.press("Escape")
    expect(inbox).to_be_hidden()
    key_frame(bell)

    browser = page.context.browser
    with browser.new_context(viewport={"width": 1120, "height": 760},
                             ignore_https_errors=True, has_touch=False) as desktop:
        desktop.add_cookies([session])
        tab = desktop.new_page()
        tab.goto(e2e.origin + "/ui", wait_until="networkidle")
        toolbar = tab.locator("#bell")
        toolbar.press("Enter")
        expect(tab.locator("#notifications")).to_be_visible()
        key_frame(tab.locator("#close-inbox"))
        tab.keyboard.press("Escape")
        expect(tab.locator("#notifications")).to_be_hidden()
        key_frame(toolbar)


if __name__ == "__main__":
    run(exercise, "toolbar focus and native overlay focus return")
