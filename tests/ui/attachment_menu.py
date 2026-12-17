#!/usr/bin/env python3
"""Custom composer attachment choices in an authenticated loopback room."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    get = page.locator
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    room = e2e.post("chat_create_room", {"name": "添付メニュー", "client_room_id": "attach-menu"})["id"]
    e2e.post("chat_create_room", {"name": "別室", "client_room_id": "another-room"})
    e2e.post("chat_send", {"room_id": room, "body": "端末内のファイルで確認", "client_msg_id": "seed"})
    page.context.add_cookies([session])
    page.set_viewport_size({"width": 320, "height": 680})
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    def open_room(name):
        sidebar_tap(page, get(".room-link").filter(has_text=name))
        expect(get("#title")).to_have_text(name)

    open_room("添付メニュー")

    field, trigger, menu = map(get, ("#body", "#attach", "#attach-menu"))
    photo, camera, file = map(get, ("#attach-media", "#attach-camera", "#attach-file"))
    native_pickers = []
    page.on("filechooser", lambda chooser: native_pickers.append(chooser.element.get_attribute("id")))
    expect(field).to_be_visible()

    # No focusing of the composer (and therefore no unexpected keyboard)
    # when the user opens the menu before typing.
    trigger.tap()
    expect(menu).to_be_visible()
    expect(trigger).to_have_attribute("aria-expanded", "true")
    expect(field).not_to_be_focused()
    expect(photo).to_have_text("写真・動画")
    expect(camera).to_have_text("カメラ")
    expect(file).to_have_text("ファイル")
    assert not native_pickers
    expect(photo).to_have_css("border-top-width", "0px")
    expect(camera).to_have_css("border-top-width", "0px")
    expect(file).to_have_css("border-top-width", "0px")
    # The open paper now covers the button, so dismiss outside it.
    page.touchscreen.tap(250, 230)
    expect(menu).to_be_hidden()

    field.tap()
    field.fill("下書きは残す")
    page.evaluate("""() => {
        const box = document.querySelector('#body')
        box.setSelectionRange(1, 4)
        box.dataset.testBlurs = '0'
        box.addEventListener('blur', () => box.dataset.testBlurs = String(+box.dataset.testBlurs + 1))
        // Playwright does not open an iOS keyboard. Replay a
        // visualViewport change without moving actual DOM focus.
        const vp = window.visualViewport
        Object.defineProperty(vp, 'height', {value: 350, configurable: true})
        vp.dispatchEvent(new Event('resize'))
    }""")
    expect(get("html")).to_have_attribute("data-typing", "")
    page.emulate_media(color_scheme="dark")
    trigger.tap()
    expect(menu).to_be_visible()
    expect(field).to_be_focused()
    assert field.evaluate("el => [el.selectionStart, el.selectionEnd, el.dataset.testBlurs]") == [1, 4, "0"]
    page.wait_for_function("""() => {
        const menu = document.querySelector('#attach-menu')
        const a = document.querySelector('#attach').getBoundingClientRect()
        const b = menu.getBoundingClientRect()
        return !menu.getAnimations().length && b.width > 0 && b.left >= 0 && b.right <= innerWidth &&
          b.top < a.top && Math.abs(b.bottom - Math.min(a.bottom, visualViewport.height + visualViewport.offsetTop - 8)) < 2 &&
          a.bottom <= visualViewport.height + visualViewport.offsetTop + 1
    }""")
    page.keyboard.press("Escape")
    expect(menu).to_be_hidden()
    expect(field).to_be_focused()
    assert field.evaluate("el => el.dataset.testBlurs") == "0"
    assert not native_pickers
    trigger.tap()
    with page.expect_file_chooser() as capture:
        camera.tap()
    assert capture.value.element.get_attribute("id") == "pick-camera"
    assert capture.value.element.get_attribute("accept") == "image/*"
    assert capture.value.element.get_attribute("capture") == "environment"
    assert not capture.value.is_multiple()
    capture.value.set_files({"name": "撮影.png", "mimeType": "image/png",
                             "buffer": (e2e.ROOT / "web" / "favicon-32.png").read_bytes()})
    expect(menu).to_be_hidden()
    expect(get("#draft-files .file")).to_contain_text("撮影.png")
    expect(field).to_have_value("下書きは残す")
    expect(get("#messages article")).to_have_count(1)
    get("#draft-files .remove-file").tap()
    expect(get("#draft-files .file")).to_have_count(0)
    field.tap()
    page.emulate_media(reduced_motion="reduce", color_scheme="light")
    trigger.tap()
    assert menu.evaluate("e => e.getAnimations().length") == 0
    with page.expect_file_chooser() as photo_dialog:
        photo.tap()
    assert photo_dialog.value.element.get_attribute("id") == "pick-media"
    assert photo_dialog.value.element.get_attribute("accept") == "image/*,video/*"
    assert photo_dialog.value.element.get_attribute("capture") is None
    photo_dialog.value.set_files(e2e.ROOT / "web" / "favicon-32.png")
    expect(menu).to_be_hidden()
    expect(get("#draft-files .file")).to_have_count(1)
    expect(field).to_have_value("下書きは残す")

    # Restore the normal viewport and verify hardware keyboard navigation.
    field.blur()
    page.evaluate("""() => {
        delete visualViewport.height
        visualViewport.dispatchEvent(new Event('resize'))
    }""")
    trigger.focus()
    trigger.press("Enter")
    expect(photo).to_be_focused()
    page.keyboard.press("ArrowDown")
    expect(camera).to_be_focused()
    page.keyboard.press("End")
    expect(file).to_be_focused()
    page.keyboard.press("ArrowDown")
    expect(photo).to_be_focused()
    page.keyboard.press("ArrowUp")
    expect(file).to_be_focused()
    page.keyboard.press("Escape")
    expect(menu).to_be_hidden()
    expect(trigger).to_be_focused()
    trigger.press("ArrowUp")
    expect(file).to_be_focused()
    with page.expect_file_chooser() as file_dialog:
        page.keyboard.press("Enter")
    assert file_dialog.value.element.get_attribute("id") == "pick"
    assert file_dialog.value.element.get_attribute("accept") is None
    file_dialog.value.set_files({"name": "メモ.txt", "mimeType": "text/plain", "buffer": b"fixture"})
    expect(get("#draft-files .file")).to_have_count(2)
    expect(field).to_have_value("下書きは残す")
    trigger.tap()
    # The menu overlaps the attachment control, not the right side of the input.
    field.tap(position={"x": field.bounding_box()["width"] - 12, "y": 15})
    expect(menu).to_be_hidden()
    expect(field).to_be_focused()

    # An outstanding platform chooser must never stage its file in a room
    # opened after the chooser was launched.
    trigger.tap()
    with page.expect_file_chooser() as delayed:
        file.tap()
    open_room("別室")
    delayed.value.set_files({"name": "あとから.txt", "mimeType": "text/plain", "buffer": b"fixture"})
    expect(get("#draft-files .file")).to_have_count(0)
    open_room("添付メニュー")
    expect(get("#draft-files .file")).to_have_count(2)
    assert native_pickers == ["pick-camera", "pick-media", "pick", "pick"]
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "attachment menu")
