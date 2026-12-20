#!/usr/bin/env python3
"""Settings hierarchy, archive loading, and swipe arbitration on the real Hub."""
import sys
import time

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    for i in range(20):
        created = e2e.post("chat_create_room", {
            "name": f"保管の記録 {i:02}", "visibility": "private", "client_room_id": f"archived-{i}",
        })
        version = next(room["room_version"] for room in e2e.post("chat_list_rooms") if room["id"] == created["id"])
        e2e.post("admin_archive_room", {
            "room_id": created["id"], "archived": True, "expected_version": version,
        })

    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    page.emulate_media(reduced_motion="reduce")
    get = page.locator
    requests, errors = [], []
    page.on("request", lambda req: requests.append(req.url.rsplit("/", 1)[-1]))
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)
    dialog = get("#management")
    root = get("#settings")
    archive = get("#settings-archive")
    archive_button = get("#open-settings-archive")
    open_button = get("#sidebar-manage")
    history = page.evaluate("[history.state,history.length]")

    def swipe(selector, path, canceled=False, y_offset=17):
        node = get(selector) if isinstance(selector, str) else selector
        x, y = node.evaluate("""(node,offset) => {
          const r = node.getBoundingClientRect();
          return [r.left + r.width * .34, r.top + offset];
        }""", y_offset)
        if cdp:
            stamp = time.time()
            for kind, points in [("Start", [[0, 0]]), *[("Move", [p]) for p in path],
                                 ("Cancel" if canceled else "End", [])]:
                cdp.send("Input.dispatchTouchEvent", {
                    "type": "touch" + kind, "timestamp": stamp,
                    "touchPoints": [{"x": x+dx, "y": y+dy} for dx, dy in points],
                })
                stamp += .040
        else:
            # Playwright has no WebKit touch-drag API. Replay the same DOM path
            # against the true panel, while Chromium exercises native arbitration.
            page.evaluate("""([x,y,points,cancel]) => {
              const target = document.elementFromPoint(x,y);
              const send = (type, x, y, released = false) => {
                const p = {clientX:x,clientY:y}, e = new TouchEvent(type,{bubbles:true,cancelable:true});
                Object.defineProperties(e,{touches:{value:released?[]:[p]},changedTouches:{value:[p]}});
                target.dispatchEvent(e);
              };
              send('touchstart',x,y);
              for(const [dx,dy] of points) send('touchmove',x+dx,y+dy);
              const [dx,dy] = points.at(-1);
              send(cancel?'touchcancel':'touchend',x+dx,y+dy,true);
            }""", [x, y, path, canceled])

    expect(open_button).to_have_accessible_name("設定")
    sidebar_tap(page, open_button)
    expect(dialog).to_have_accessible_name("設定")
    expect(root).to_be_visible()
    expect(get("#app-release")).to_be_visible()
    expect(get("#copy-layout-check")).to_be_visible()
    expect(archive).to_be_hidden()
    assert "admin_archived_rooms" not in requests and "my_passkeys" not in requests

    archive_button.tap()
    expect(dialog).to_have_accessible_name("アーカイブ")
    expect(get("#settings-title")).to_be_focused()
    expect(get("#archived-rooms .archived-room")).to_have_count(20)
    expect(root).to_be_hidden()
    assert archive.locator(".content").evaluate("n => n.scrollHeight > n.clientHeight")
    archive.locator(".content").evaluate("n => n.scrollTop = 160")
    swipe("#settings-archive .content", [[3, 10], [5, 27], [7, 76]], y_offset=75)
    expect(archive).to_be_visible()  # scrolling a long list is not dismissal
    assert archive.locator(".content").evaluate("n => n.scrollTop > 0")
    swipe("#manage-grip", [[20, 1], [55, 3], [110, 2]], canceled=True)
    expect(archive).to_be_visible()
    swipe("#manage-grip", [[21, 2], [80, 2], [10, 2]])
    expect(archive).to_be_visible()
    swipe("#manage-grip", [[-18, 1], [-48, 3], [-82, 2]])
    expect(archive).to_be_visible()

    # A right swipe that starts on either button must not open archived
    # history or perform a restore. Commit scroll position to the compositor
    # before sending Chrome's touch events.
    for control in (".archive-view", ".archive-restore"):
        row = archive.locator(control).nth(7)
        row.evaluate("""async n => {
            n.scrollIntoView({block:'center'});
            await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        }""")
        assert row.evaluate("""n => {
            const r = n.getBoundingClientRect();
            return n.contains(document.elementFromPoint(r.x + r.width * .34, r.y + 17));
        }""")
        swipe(row, [[18, 1], [48, 3], [85, 2]])
        expect(get("#archive-return")).to_be_hidden()
        expect(dialog).to_have_accessible_name("設定")
        expect(archive_button).to_be_focused()
        expect(get("#archived-rooms .archived-room")).to_have_count(0)
        assert "admin_archive_room" not in requests
        if control == ".archive-view":
            archive_button.tap()
            expect(get("#archived-rooms .archived-room")).to_have_count(20)

    get("#open-settings-security").tap()
    expect(dialog).to_have_accessible_name("パスキーとロック")
    expect(get("#keys .key-row")).to_have_count(1)
    page.keyboard.press("Escape")
    expect(root).to_be_visible()
    expect(get("#open-settings-security")).to_be_focused()
    get("#open-settings-data").tap()
    expect(dialog).to_have_accessible_name("ログとAI投稿")
    expect(get("#export")).to_be_visible()
    get("#manage-back").tap()
    expect(get("#open-settings-data")).to_be_focused()
    get("#manage-people").tap()
    expect(dialog).to_have_accessible_name("参加者")
    expect(get("#people-invite-open")).to_be_visible()
    get("#manage-back").tap()

    archive_button.tap()
    expect(archive).to_be_visible()
    swipe("#manage-grip", [[0, 14], [4, 44], [6, 92]])
    expect(dialog).to_be_hidden()
    expect(open_button).to_be_focused()
    sidebar_tap(page, open_button)
    expect(dialog).to_have_accessible_name("設定")
    expect(archive).to_be_hidden()
    assert page.evaluate("[history.state,history.length]") == history
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "settings hierarchy")
