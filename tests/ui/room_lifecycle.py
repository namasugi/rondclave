#!/usr/bin/env python3
"""Owner room actions and strict hold-to-delete in a disposable Hub."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from confirmation import open_confirmation  # noqa: E402
from toolbar_focus import key_frame, no_frame  # noqa: E402
from ui.passkey_fixture import open_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    errors, deletes = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("request", lambda req: deletes.append(req.post_data_json)
            if req.url.endswith("/api/admin_delete_room") else None)

    def create(key, name):
        return e2e.post("chat_create_room", {
            "client_room_id": key, "name": name, "visibility": "open"})["id"]

    first = create("first", "作業台")
    second = create("second", "紙の棚")
    discard = create("remove", "旅のメモ")
    e2e.post("chat_send", {"room_id": second, "client_msg_id": "note", "body": "次の予定"})
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    page.set_default_timeout(8000)
    get = page.locator
    actions, confirm = get("#room-actions"), get("#room-confirm")

    def tile(room):
        return get(f'#rooms [data-room-id="{room}"]')

    def choose(op):
        actions.locator(f'[data-room-op="{op}"]').click()

    def menu(room):
        open_sidebar(page)
        tile(room).locator(".room-more").press("Enter")
        expect(actions).to_be_visible()

    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)

    def touches(target, edge=None):
        target.scroll_into_view_if_needed()
        rect = target.bounding_box()
        x = rect["x"] + {"left": 5, "right": rect["width"] - 4}.get(edge, rect["width"] / 2)
        y = rect["y"] + rect["height"] / 2

        def send(kind, dx=0, dy=0):
            if cdp:
                points = [] if kind in ("up", "cancel") else [{"x": x + dx, "y": y + dy, "id": 1}]
                type_ = {"down": "touchStart", "move": "touchMove", "up": "touchEnd", "cancel": "touchCancel"}[kind]
                cdp.send("Input.dispatchTouchEvent", {"type": type_, "touchPoints": points})
            else:
                target.evaluate("""(n, [kind,x,y]) => {
                    n.dispatchEvent(new PointerEvent('pointer' + kind, {
                        pointerType:'touch', isPrimary:true, pointerId:1, button:0,
                        clientX:x, clientY:y, bubbles:true
                    }));
                }""", [kind, x + dx, y + dy])
        return send

    # A plain room tap still opens it. A long press shows actions without
    # navigating, even after lifting the finger on the room name.
    sidebar_tap(page, tile(second).locator(".room-link"))
    expect(get("#title")).to_have_text("紙の棚")
    get("#body").fill("作業中の下書き")
    get("#body").blur()
    open_sidebar(page)
    name = tile(first).locator(".room-name")
    drag = touches(name)
    drag("down")
    drag("move", 2, 32)
    drag("up")
    expect(actions).to_be_hidden()
    drag = touches(name)
    drag("down")
    expect(actions).to_be_visible()
    heading = actions.locator("#room-actions-title")
    no_frame(heading, "long-press room heading")
    drag("up")
    expect(actions).to_be_visible()
    expect(heading).to_have_css("outline-style", "none")
    assert not deletes
    expect(actions.locator(".room-op")).to_have_text(["名前を変更", "ピン留め", "アーカイブ", "削除"])
    expect(actions.locator(".room-op svg")).to_have_count(4)
    actions.evaluate("e=>Promise.allSettled(e.getAnimations().map(a=>a.finished))")
    row, menu_box = tile(first).bounding_box(), actions.bounding_box()
    assert abs(menu_box["y"] - row["y"] - row["height"] - 4) < 2, (row, menu_box)
    expect(get("#title")).to_have_text("紙の棚")
    expect(get("#body")).to_have_value("作業中の下書き")

    # WebKit can keep :focus-visible when closing back onto the room row.
    actions.locator(".room-cancel").tap()
    expect(actions).to_be_hidden()
    link = tile(first).locator(".room-link")
    no_frame(link, "touch return to an open room without a lock icon")
    link.press("Shift+F10")
    expect(actions).to_be_visible()
    key_frame(heading)
    page.keyboard.press("Escape")
    expect(actions).to_be_hidden()
    key_frame(link)

    menu(first)
    with page.expect_response("**/api/chat_pin_room") as pinned:
        choose("pin")
    assert pinned.value.status == 200
    expect(actions).to_be_hidden()
    expect(get(".room-tile").first).to_have_attribute("data-room-id", first)
    expect(tile(first).locator(".room-link")).to_have_attribute("data-pinned", "")

    # Accessible menu entry works from the room names as well as their ellipsis.
    tile(second).locator(".room-link").press("Shift+F10")
    expect(actions).to_be_visible()
    choose("rename")
    get("#rename-room-name").fill("調べもの")
    get("#rename-room-save").press("Enter")
    expect(actions).to_be_hidden()
    expect(get("#title")).to_have_text("調べもの")
    expect(get("#body")).to_have_value("作業中の下書き")

    menu(discard)
    choose("archive")
    expect(actions).to_be_hidden()
    expect(tile(discard)).to_have_count(0)
    sidebar_tap(page, "#sidebar-manage")
    get("#open-settings-archive").tap()
    archived = get('#archived-rooms .archived-room').filter(has_text="旅のメモ")
    expect(archived).to_be_visible()
    archived.locator(".room-more").tap()
    expect(actions.locator('[data-room-op="rename"]')).to_have_count(0)
    open_confirmation(actions.locator('[data-room-op="delete"]'), confirm)
    expect(actions).to_be_hidden()
    expect(confirm).to_have_accessible_name("テーブルを削除")
    expect(confirm).to_have_accessible_description("旅のメモ 会話と添付を開けなくなります。元には戻せません。")
    no_frame(confirm.locator(".room-cancel"), "touch opens the room confirmation")
    hold = get("#hold-room-delete")
    expect(hold).to_have_css("border-top-width", "0px")
    assert not deletes
    hold.tap()
    hold.dispatch_event("click", {"detail": 0})
    assert not deletes
    expect(confirm).to_be_visible()

    drag = touches(hold)
    drag("down")
    drag("move", -24, 1)
    drag("up", -24, 1)
    expect(hold).not_to_have_attribute("data-holding", "")
    drag = touches(hold)
    drag("down")
    expect(hold).to_have_attribute("data-held", "")
    drag("cancel")
    expect(hold).not_to_have_attribute("data-held", "")
    drag = touches(hold, edge="right")
    drag("down")
    expect(hold).to_have_attribute("data-held", "")
    drag("move", 8, 0)
    drag("up", 8, 0)
    expect(hold).not_to_have_attribute("data-held", "")
    assert not deletes
    expect(confirm).to_be_visible()

    hold.focus()
    page.keyboard.down("Space")
    expect(hold).to_have_attribute("data-held", "")
    key_frame(hold)
    with page.expect_response("**/api/admin_delete_room") as deleted:
        page.keyboard.up("Space")
    assert deleted.value.status == 200 and len(deletes) == 1
    assert deletes[0]["room_id"] == deletes[0]["confirm_room_id"] == discard
    assert isinstance(deletes[0]["expected_version"], int)
    expect(confirm).to_be_hidden()
    expect(archived).to_have_count(0)

    open_sidebar(page)
    page.set_viewport_size({"width": 1300, "height": 850})
    expect(get("#room-drawer")).to_be_hidden()
    tile(first).locator(".room-name").click(button="right")
    expect(actions).to_be_visible()
    # Keyboard press does not wait for stability as a pointer click does.
    # Let the menu finish so the two precision samples see the same bounds.
    actions.evaluate("e=>Promise.allSettled(e.getAnimations().map(a=>a.finished))")
    delete = actions.locator('[data-room-op="delete"]')
    open_confirmation(delete, confirm, lambda: delete.press("Enter"))
    key_frame(confirm.locator(".room-cancel"))
    page.keyboard.press("Escape")
    expect(confirm).to_be_hidden()
    expect(tile(first)).to_be_visible()
    assert len(deletes) == 1

    page.set_viewport_size({"width": 390, "height": 780})
    page.emulate_media(color_scheme="dark", reduced_motion="reduce")
    menu(first)
    open_confirmation(actions.locator('[data-room-op="delete"]'), confirm, motion=False)
    no_frame(confirm.locator(".room-cancel"), "touch with reduced motion")
    # The ready label must not shrink/move the target out from under a
    # stationary finger that started near the button's left border.
    left = hold.bounding_box()["x"]
    drag = touches(hold, edge="left")
    drag("down")
    expect(hold).to_have_attribute("data-held", "")
    assert abs(left - hold.bounding_box()["x"]) <= 1
    with page.expect_response("**/api/admin_delete_room") as removed:
        drag("up")
    assert removed.value.status == 200 and deletes[-1]["room_id"] == first
    expect(confirm).to_be_hidden()
    expect(tile(first)).to_have_count(0)
    assert len(deletes) == 2 and not errors, errors


if __name__ == "__main__":
    run(exercise, "owner room lifecycle and strict hold-to-delete")
