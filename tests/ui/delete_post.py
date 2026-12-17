#!/usr/bin/env python3
"""Own-post deletion on a disposable Hub. Run with [--cloud] [--webkit]."""

import base64
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, run  # noqa: E402
from confirmation import open_confirmation  # noqa: E402
from toolbar_focus import key_frame, no_frame  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    page.set_default_timeout(8000)
    errors, writes, dialogs = [], [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("request", lambda req: writes.append(req.post_data_json)
            if req.url.endswith("/api/chat_delete") else None)
    page.add_init_script("""const revoke = URL.revokeObjectURL;
        window.revoked = [];
        URL.revokeObjectURL = url => { revoked.push(url); revoke(url); };""")
    def unexpected(dialog):
        dialogs.append(dialog.type)
        dialog.dismiss()

    page.on("dialog", unexpected)
    get = page.locator
    confirm = get("#post-confirm")
    back = confirm.get_by_role("button", name="キャンセル")
    discard = confirm.get_by_role("button", name="削除", exact=True)
    room = e2e.post("chat_create_room", {
        "client_room_id": "deletion", "name": "談話室", "visibility": "open"})["id"]
    token = e2e.post("admin_add", {"id": "peer", "display_name": "エコー"})["token"]
    epoch = e2e.post("chat_whoami", agent=token)["epoch"]

    def send(key, body, peer=False, **extra):
        args = {"client_msg_id": key, "room_id": room, "body": body, **extra}
        if peer:
            args["epoch"] = epoch
        return e2e.post("chat_send", args, agent=token if peer else None)["seq"]

    original = send("old", "前のページの一文")
    for i in range(50):
        send(str(i), "メモ " + str(i))
    quoted = send("quote", "", quote_of=original)
    raw = base64.b64encode((e2e.ROOT / "web/favicon-32.png").read_bytes()).decode()
    image = {"mime": "image/png", "data_base64": raw}
    photo = send("photo", "散歩の写真", attachments=[{**image, "name": "散歩.png", "thumbnail": image}])
    e2e.post("chat_react", {"seq": photo, "emoji": "👍", "active": True})
    reply = send("reply", "いいですね", peer=True, reply_to=photo)
    note = send("note", "手元のメモ\n\n```\n" + "hello " * 40 + "\n```")
    own = send("mine", "宛先を間違えました")
    search = send("find", "検索に残さない言葉")
    stale = send("remote", "別の端末で消す目印")
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    layout(page, 320, 635)

    def row(seq):
        return get(f"#msg-{seq}")

    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)

    def drag(target, dx=-98, dy=0, edge=False, cancel=False):
        # Chromium sends genuine touch input, including native axis selection
        # and cancellation. WebKit has no CDP, so exercise its pointer handlers.
        x, y = target.evaluate("""async (node, edge) => {
          node.scrollIntoView({block: 'center'});
          const row = node.closest('article');
          const frame = () => new Promise(requestAnimationFrame);
          await frame();
          await Promise.all(row.getAnimations({subtree:true}).map(anim => anim.finished.catch(() => {})));
          for (let last, stable = 0, i = 0; stable < 4 && i < 90; i++) {
            await frame();
            const y = node.getBoundingClientRect().top;
            stable = last === y ? stable + 1 : 0;
            last = y;
          }
          // A native vertical fling may have travelled past this row.
          node.scrollIntoView({block: 'center'});
          await frame();
          await frame();
          const b = node.getBoundingClientRect();
          return [edge ? innerWidth - 20 : b.left + b.width * .65, b.top + b.height / 2];
        }""", edge)
        assert target.evaluate("""(node, [x,y,edge]) =>
            (edge ? node.closest('article') : node).contains(document.elementFromPoint(x,y))
        """, [x, y, edge])
        if cdp:
            def dispatch(kind, points):
                cdp.send("Input.dispatchTouchEvent", {"type": "touch" + kind, "touchPoints": points})
            dispatch("Start", [{"x": x, "y": y}])
            for i in range(1, 6):
                dispatch("Move", [{"x": x + dx*i/5, "y": y + dy*i/5}])
            dispatch("Cancel" if cancel else "End", [])
        else:
            target.evaluate("""(node, [x,y,dx,dy,cancel]) => {
              const point = (kind,k) => node.dispatchEvent(new PointerEvent('pointer' + kind, {
                clientX:x + k*dx, clientY:y + k*dy, pointerType:'touch', pointerId:7,
                bubbles:true, isPrimary:true
              }));
              point('down',0); point('move',1); point(cancel ? 'cancel' : 'up',1);
            }""", [x, y, dx, dy, cancel])

    action = get(".swipe-delete")
    expect(row(original)).to_have_count(0)
    expect(row(own).locator(".text")).to_be_visible()
    # The opposite lane starts nearer the left edge. Keep this gesture in
    # the app while exceeding the distance required for a deletion gesture.
    drag(row(reply).locator(".text"), dx=-64)
    expect(action).to_have_count(0)
    row(reply).locator(".more").tap()
    expect(row(reply).locator(".quote-action")).to_be_visible()
    expect(get(".delete-action")).to_have_count(0)
    row(reply).locator(".more").tap()
    drag(row(note).locator("pre"))
    expect(action).to_have_count(0)
    if cdp:
        expect(row(note).locator("pre")).not_to_have_js_property("scrollLeft", 0)
    text = row(own).locator(".text")
    # Starting in the right gutter and crossing the bubble is navigation.
    drag(text, edge=True)
    expect(action).to_have_count(0)
    expect(get("#room-info")).to_be_visible()
    get("#close-info").tap()
    expect(get("#room-info")).to_be_hidden()
    for options in ({"dx": 55}, {"dx": -25}, {"cancel": True}, {"dx": -27, "dy": 90}):
        drag(text, **options)
        expect(action).to_have_count(0)
    drag(text)
    expect(action).to_be_visible()
    assert text.bounding_box()["x"] > 0
    assert not writes and not dialogs
    page.keyboard.press("Escape")
    expect(action).to_have_count(0)
    drag(text)
    open_confirmation(action, confirm)
    expect(action).to_have_count(0)
    expect(confirm).to_have_accessible_name("投稿を削除")
    expect(confirm).to_have_accessible_description("宛先を間違えました 元には戻せません。")
    no_frame(back, "touch opens the post confirmation")
    assert not writes
    back.tap()
    expect(confirm).to_be_hidden()
    no_frame(row(own).locator(".more"), "touch cancel restores the message action")
    assert not writes
    expect(text).to_have_text("宛先を間違えました")
    page.route("**/api/chat_delete", lambda r: r.fulfill(
        status=403, json={"error": {"code": "FORBIDDEN"}}), times=1)
    drag(text)
    open_confirmation(action, confirm)
    discard.tap()
    expect(get("#alert")).to_contain_text("許可されていません")
    expect(text).to_have_text("宛先を間違えました")
    page.route("**/api/chat_delete", e2e.lose_ack, times=1)
    drag(text)
    open_confirmation(action, confirm)
    discard.tap()
    expect(row(own).locator(".deleted-label")).to_be_visible()
    expect(row(own).locator("button, .text")).to_have_count(0)
    assert writes == [{"seq": own}, {"seq": own}]

    # Live deletion while review is open must close it without another write.
    page.emulate_media(color_scheme="dark", reduced_motion="reduce")
    row(stale).locator(".more").tap()
    open_confirmation(row(stale).locator(".delete-action"), confirm, motion=False)
    no_frame(back, "touch cancel with reduced motion")
    e2e.post("chat_delete", {"seq": stale})
    expect(confirm).to_be_hidden()
    expect(confirm.locator(".delete-subject")).to_have_text("")
    expect(row(stale).locator(".deleted-label")).to_be_visible()
    assert writes == [{"seq": own}, {"seq": own}]
    page.emulate_media(reduced_motion="no-preference")

    # A separate device removes a source without a new message/sequence.
    # The draft itself survives. Blob URLs, reactions and the excerpt do not.
    row(photo).locator(".more").tap()
    open_confirmation(row(photo).locator(".delete-action"), confirm)
    expect(confirm).to_have_accessible_description("散歩の写真 添付ファイルも削除されます。元には戻せません。")
    page.keyboard.press("Escape")
    expect(confirm).to_be_hidden()
    key_frame(row(photo).locator(".more"))
    row(photo).locator(".more").tap()
    row(photo).locator(".reply-action").tap()
    page.fill("#body", "下書きの続き")
    preview = row(photo).locator(".thumbnail img")
    preview.scroll_into_view_if_needed()
    expect(preview).to_be_visible()
    thumb = preview.get_attribute("src")
    preview.tap()
    expect(get("#media-viewer")).to_be_visible()
    original_url = get("#media-image").get_attribute("src")
    e2e.post("chat_delete", {"seq": photo})
    expect(get("#media-viewer")).to_have_count(0)
    assert {thumb, original_url} <= set(page.evaluate("revoked"))
    expect(row(photo).locator(".attachments, .reaction, button")).to_have_count(0)
    expect(row(reply).locator(".quote")).to_contain_text("削除された投稿")
    expect(get("#replying")).to_be_hidden()
    expect(get("#body")).to_have_value("下書きの続き")
    expect(get("#messages")).not_to_contain_text("散歩")
    expect(row(quoted).locator(".quote")).to_contain_text("前のページ")
    e2e.post("chat_delete", {"seq": original})
    expect(row(quoted).locator(".quote")).to_contain_text("削除された投稿")
    row(quoted).locator(".quote").tap()
    expect(row(original).locator(".deleted-label")).to_be_visible()
    page.tap("#latest")
    expect(row(photo).locator(".deleted-label")).to_be_visible()
    row(quoted).locator(".more").tap()
    row(quoted).locator(".emoji-more").tap()
    expect(get("#emoji-dialog")).to_be_visible()
    e2e.post("chat_delete", {"seq": quoted})
    expect(get("#emoji-dialog")).to_have_count(0)
    expect(row(quoted).locator(".deleted-label")).to_be_visible()

    # The same action is reachable through the menu with just a keyboard.
    layout(page, 1280, 850)
    row(note).locator(".more").press("Enter")
    menu_delete = row(note).locator(".delete-action")
    expect(menu_delete).to_be_visible()
    for _ in range(12):
        page.keyboard.press("Tab")
        if menu_delete.evaluate("b => b === document.activeElement"):
            break
    expect(menu_delete).to_be_focused()
    open_confirmation(menu_delete, confirm, lambda: page.keyboard.press("Enter"))
    key_frame(back)
    assert writes == [{"seq": own}, {"seq": own}]
    page.keyboard.press("Tab")
    key_frame(discard)
    page.keyboard.press("Enter")
    expect(row(note).locator(".deleted-label")).to_be_visible()
    assert writes == [{"seq": own}, {"seq": own}, {"seq": note}] and not dialogs
    sidebar_tap(page, "#sidebar-search-toggle", method="click")
    page.fill("#filter", "検索に残さない")
    get("#filter").press("Enter")
    expect(get(".sidebar-hit")).to_have_count(1)
    e2e.post("chat_delete", {"seq": search})
    expect(get(".sidebar-hit")).to_have_count(0)
    expect(get(".sidebar-search-status")).to_contain_text("ありません")
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "own-post deletion")
