#!/usr/bin/env python3
"""Reply gestures and accessible fallback on the loopback hub, [--cloud] [--webkit]."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.client_probe import observe_client  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    page.set_default_timeout(8000)
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    room = e2e.post("chat_create_room", {"name": "返信", "client_room_id": "reply", "visibility": "open"})["id"]
    agent = e2e.post("admin_add", {"id": "echo", "display_name": "エコー"})["token"]
    epoch = e2e.post("chat_whoami", agent=agent)["epoch"]

    def send(i, body, token=None):
        args = {"room_id": room, "client_msg_id": str(i), "body": body}
        if token:
            args["epoch"] = epoch
        return e2e.post("chat_send", args, agent=token)["seq"]

    first = send(0, "最初の会話も入力欄の近くに揃えます。", agent)
    for i in range(1, 14):
        send(i, f"会話 {i} をスクロールして選べるようにします。", agent if i % 3 else None)
    own = send(14, "自分のメッセージ。左には削除の操作を残します。")
    tall = send(15, "長い投稿の末尾を確認します。" + "\n\n文。 " * 32, agent)
    last = send(16, "最後の会話はすぐに選べます。", agent)
    observe_client(page)
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    get = page.locator
    expect(get("#messages article")).to_have_count(17)
    field, label = get("#body"), get("#reply-label")
    tray, drawer = get("#replying"), get("#room-drawer")
    expect(drawer).to_be_hidden()
    field.fill("消さない下書き")
    field.blur()
    get("#pick").set_input_files({"name": "memo.txt", "mimeType": "text/plain", "buffer": b"keep draft"})
    expect(get("#draft-files")).to_contain_text("memo.txt")
    cdp = None if "--webkit" in sys.argv else page.context.new_cdp_session(page)
    # Real iOS input assistance requires the editable field to be focused
    # within the release event, not a later frame or a compatibility click.
    page.evaluate("""() => document.addEventListener('pointerup', e => {
        if (e.pointerType === 'touch') {
            window.replyRelease = {
                focused: document.activeElement === document.getElementById('body'),
                trusted: e.isTrusted,
            };
        }
    })""")

    def row(seq):
        return get(f"#msg-{seq}")

    def settle_feed():
        page.evaluate("""async () => {
            const frame = () => new Promise(requestAnimationFrame);
            if (document.fonts) await document.fonts.ready;
            const feed = document.getElementById('feed');
            const composer = document.getElementById('composer');
            const deadline = performance.now() + 5000;
            let prev = '', stable = 0;
            while (stable < 2) {
                if (performance.now() > deadline) {
                    const active = window.__clientProbe.active;
                    throw new Error(`Feed did not settle: ${prev}, active.box=${active?.box}, pending=${active?.pending}`);
                }
                await frame();
                const active = window.__clientProbe.active;
                const box = window.RondclaveUi.feedBox();
                const cur = `${box}:${composer.offsetHeight}:${feed.scrollTop}`;
                if (active?.loaded && !active.pending && active.box === box && cur === prev) {
                    stable++;
                } else {
                    stable = 0;
                    prev = cur;
                }
            }
        }""")

    def drag(seq, moves, *, cancel=False, duplicate=False, expect_ready=False):
        settle_feed()
        target = row(seq).locator(".bubble .text, .entry > .text")
        x, y = target.evaluate("""async n => {
            const frame = () => new Promise(requestAnimationFrame);
            await Promise.allSettled([...n.getAnimations(), ...n.closest('main').getAnimations()].map(a => a.finished));
            n.scrollIntoView({block:'center'});
            await frame();
            await frame();
            const r = n.getBoundingClientRect();
            const f = document.getElementById('feed').getBoundingClientRect();
            return [Math.max(32, r.x + Math.min(42, r.width*.38)),
                    Math.max(f.top+14, Math.min(f.bottom-14, r.y + r.height/2))];
        }""")
        assert target.evaluate("(n,[x,y]) => n.contains(document.elementFromPoint(x,y))", [x, y]), (seq, x, y)

        def dispatch(kind, dx=0, dy=0, second=False):
            if cdp:
                points = [] if kind in ("Cancel", "End") else [{"x": x+dx, "y": y+dy, "id": 1}]
                if second:
                    points.append({"x": x+dx+12, "y": y+dy+32, "id": 2})
                cdp.send("Input.dispatchTouchEvent", {"type": "touch" + kind, "touchPoints": points})
            else:
                target.evaluate("""(n, [kind,x,y,second]) => {
                    const names = {Start:'down', Move:'move', Cancel:'cancel', End:'up'};
                    n.dispatchEvent(new PointerEvent('pointer' + names[kind], {
                        bubbles:true, pointerType:'touch', pointerId:second?2:1, isPrimary:!second, clientX:x,clientY:y
                    }))
                }""", [kind, x+dx, y+dy, second])

        dispatch("Start")
        for index, (dx, dy) in enumerate(moves):
            dispatch("Move", dx, dy)
            if index == 0 and expect_ready:
                expect(row(seq).locator(".reply-gesture-cue[data-ready]")).to_be_visible()
                expect(tray).to_be_hidden()
                expect(drawer).to_be_hidden()
                expect(field).not_to_be_focused()
        if duplicate:
            dispatch("Start", dx, dy, True)
        dispatch("Cancel" if cancel else "End", dx, dy)
        expect(get(".reply-gesture-cue")).to_have_count(0)

    def aimed(seq):
        point = row(seq).evaluate("""async n => {
            await new Promise(requestAnimationFrame);
            await new Promise(requestAnimationFrame);
            const feed = document.getElementById('feed');
            const f = feed.getBoundingClientRect(), r = n.getBoundingClientRect();
            return [f.bottom-r.bottom, Math.min(f.bottom,r.bottom) > Math.max(f.top,r.top),
                    window.__clientProbe.replyAligned, feed.scrollTop];
        }""")
        assert abs(point[0]-6) <= 2 and point[1], point

    def clear():
        get("#cancel-reply").click()
        expect(tray).to_be_hidden()

    # Pull beyond the affordance, return before release, then try interruption.
    drag(first, [(67,0), (14,1)], expect_ready=True)
    expect(tray).to_be_hidden()
    drag(first, [(67,0)], cancel=True, expect_ready=True)
    expect(tray).to_be_hidden()
    drag(first, [(67,0)], duplicate=True, expect_ready=True)
    expect(tray).to_be_hidden()
    drag(first, [(8,22),(20,86)])
    expect(tray).to_be_hidden()
    expect(field).not_to_be_focused()

    drag(first, [(64,0),(80,1)], expect_ready=True)
    expect(label).to_contain_text("最初の会話")
    expect(field).to_be_focused()
    assert page.evaluate("window.replyRelease") == {"focused": True, "trusted": cdp is not None}
    expect(field).to_have_value("消さない下書き")
    expect(get("#draft-files")).to_contain_text("memo.txt")
    aimed(first)
    # Re-run alignment against the resized composer viewport (e.g. keyboard).
    page.set_viewport_size({"width":390, "height":490})
    aimed(first)
    clear()

    page.set_viewport_size({"width":390, "height":780})
    drag(last, [(61,0), (76,0)], expect_ready=True)
    expect(label).to_contain_text("最後の会話")
    aimed(last)
    expect(get("#latest")).to_be_hidden()
    next_seq = send(17, "返信の操作中に届いた新着です。", agent)
    expect(get("#latest")).to_be_visible()
    expect(row(next_seq)).to_have_count(0)
    aimed(last)
    get("#latest").press("Enter")
    expect(row(next_seq)).to_be_visible()
    expect(get("#latest")).to_be_hidden()
    expect(label).to_contain_text("最後の会話")
    expect(field).to_have_value("消さない下書き")
    clear()

    page.set_viewport_size({"width":320, "height":600})
    page.emulate_media(reduced_motion="reduce")
    drag(tall, [(56,0),(74,0)], expect_ready=True)
    expect(label).to_contain_text("長い投稿")
    aimed(tall)
    clear()
    drag(own, [(-28,0),(-69,1)])
    expect(get(".swipe-delete")).to_be_visible()
    expect(tray).to_be_hidden()
    page.keyboard.press("Escape")
    expect(get(".swipe-delete")).to_have_count(0)

    # The same direct reply works from the accessible menu on a desktop.
    page.set_viewport_size({"width":1280, "height":800})
    expect(get("#messages .reply")).to_have_count(0)
    row(last).locator(".more").press("Enter")
    reply = row(last).get_by_role("button", name="返信", exact=True)
    expect(reply).to_be_visible()
    reply.press("Enter")
    expect(label).to_contain_text("最後の会話")
    expect(field).to_be_focused()
    aimed(last)
    with page.expect_response("**/api/chat_send") as posted:
        get("#send").click()
    assert posted.value.status == 200 and posted.value.request.post_data_json["reply_to"] == last
    expect(tray).to_be_hidden()
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "swipe reply and accessible direct reply")
