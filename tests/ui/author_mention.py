#!/usr/bin/env python3
"""Author-ID taps on a disposable Hub. Run with [--cloud] [--webkit]."""

import sys

from playwright.sync_api import expect, sync_playwright

from chat_features import e2e
from ui.auth_access import authenticate, device, post
from ui.passkey_fixture import chromium, setup_owner, sidebar_tap
from ui.user_profile import open_editor, save


def exercise(page, session, guest, seqs, identity):
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.set_default_timeout(8000)
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    sidebar_tap(page, get(".room-link").filter(has_text="談話室"))

    def row(key):
        return get("#msg-" + str(seqs[key]))

    field = get("#body")
    mine = row("own").locator(".meta bdi")
    expect(mine).to_be_visible()
    expect(row("own").locator(".author-mention")).to_have_count(0)
    mine.tap()
    expect(field).to_have_value("")
    bot = row("bot").get_by_role("button", name="@pilot をメンション")
    peer = row("peer").get_by_role("button", name="@human-peer をメンション")
    expect(row("continued").locator(".author-mention")).to_have_attribute("tabindex", "-1")

    def visible(target):
        target.evaluate("""async n => {
            n.scrollIntoView({block:'center', behavior:'instant'});
            await new Promise(requestAnimationFrame);
            // Intentional tap after scroll has stopped.
            await new Promise(resolve => setTimeout(resolve, 150));
        }""")

    def tap(target):
        visible(target)
        target.tap()

    tap(bot)
    expect(field).to_have_value("@pilot ")
    expect(field).to_be_focused()
    tap(bot)
    expect(field).to_have_value("@pilot ")
    field.fill("書きかけの下書き")
    field.blur()
    visible(peer)

    # Use the real Chromium touch input path and the same pointer handlers
    # through WebKit, with a DOM compatibility click after each invalid input.
    if "--webkit" not in sys.argv:
        cdp = page.context.new_cdp_session(page)

        def swipe(dx, dy):
            box = peer.bounding_box()
            x, y = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
            cdp.send("Input.dispatchTouchEvent", {"type": "touchStart",
                     "touchPoints": [{"x": x, "y": y, "id": 1}]})
            for i in range(1, 5):
                cdp.send("Input.dispatchTouchEvent", {"type": "touchMove", "touchPoints":
                         [{"x": x + dx * i / 4, "y": y + dy * i / 4, "id": 1}]})
            cdp.send("Input.dispatchTouchEvent", {"type": "touchEnd", "touchPoints": []})

        for dx, dy in ((22, 0), (-22, 0), (0, -120)):
            visible(peer)
            swipe(dx, dy)
            expect(field).to_have_value("書きかけの下書き")

    for failure in ("right", "left", "vertical", "cancel", "multi", "scroll"):
        visible(peer)
        peer.evaluate("""async (n, fail) => {
            const runGesture = () => {
                const r = n.getBoundingClientRect(), x = r.x + r.width / 2, y = r.y + r.height / 2;
                const p = (kind, dx=0, dy=0, id=1) => n.dispatchEvent(new PointerEvent('pointer' + kind, {
                    pointerType:'touch', pointerId:id, isPrimary:id===1, clientX:x+dx, clientY:y+dy, bubbles:true
                }));
                p('down');
                if (fail === 'right' || fail === 'left') p('move', fail === 'right' ? 24 : -24);
                if (fail === 'vertical') p('move', 0, -24);
                if (fail === 'cancel') p('cancel');
                if (fail === 'multi') p('down', 12, 12, 2);
                p('up'); // A drag that ended back inside the ID is still not a tap.
                n.dispatchEvent(new MouseEvent('click', {bubbles:true, detail:1}));
            };
            if (fail === 'scroll') {
                const feed = document.querySelector('#feed');
                const before = feed.scrollTop;
                await new Promise((resolve, reject) => {
                    const timer = setTimeout(() => reject(new Error('feed scroll did not fire')), 2000);
                    feed.addEventListener('scroll', () => {
                        clearTimeout(timer);
                        // Dispatch immediately after the app's scroll listener
                        // so the touch stays inside the scroll quiet window.
                        runGesture();
                        resolve();
                    }, { once: true });
                    feed.scrollTop -= 12;
                });
                if (feed.scrollTop === before) throw new Error('feed did not scroll');
            } else {
                runGesture();
            }
        }""", failure)
        expect(field).to_have_value("書きかけの下書き")

    # Prepend to an existing markdown block without changing its formatting.
    field.fill("## 下書き\n本文")
    field.blur()
    visible(peer)
    peer.press("Enter")
    expect(field).to_have_value("@human-peer\n\n## 下書き\n本文")
    expect(field).to_be_focused()

    field.fill("書きかけの下書き")
    field.blur()
    visible(row("peer").locator(".more"))
    row("peer").locator(".more").tap()
    row("peer").locator(".reply-action").tap()
    expect(get("#replying")).to_be_visible()
    get("#pick").set_input_files({"name": "memo.txt", "mimeType": "text/plain", "buffer": b"draft"})
    expect(get("#draft-files")).to_contain_text("memo.txt")
    tap(peer)
    expect(field).to_have_value("@human-peer 書きかけの下書き")
    expect(get("#replying")).to_be_visible()
    expect(get("#draft-files")).to_contain_text("memo.txt")
    with page.expect_response("**/api/chat_send") as event:
        get("#send").tap()
    sent = event.value.json()
    assert event.value.ok and sent["mentions"] == [identity], sent
    assert sent["reply_to"] == seqs["peer"] and sent["attachments"][0]["name"] == "memo.txt", sent

    tap(bot)
    with page.expect_response("**/api/chat_send") as event:
        get("#send").tap()
    sent = event.value.json()
    assert event.value.ok and sent["mentions"] == ["pilot"], sent
    expect(get("#msg-" + str(sent["seq"]) + ' .mention[data-id="pilot"]')).to_be_attached()

    # Rename after composing. The tapped address must not silently send as
    # raw text or misdirect the semantic mention during the final lookup.
    expect(field).to_have_value("")
    visible(peer)
    peer.press("Enter")
    expect(field).to_have_value("@human-peer ")
    expect(get("#send")).to_be_enabled()
    open_editor(guest)
    save(guest, "人間側", "human-new")
    page.bring_to_front()
    writes = []
    page.on("request", lambda req: writes.append(req) if req.url.endswith("/api/chat_send") else None)
    with page.expect_response("**/api/chat_participants"):
        get("#send").tap()
    expect(get("#alert")).to_contain_text("宛先を選び直してください")
    expect(field).to_have_value("@human-peer ")
    assert not writes and not errors, errors


def run():
    cloud = "--cloud" in sys.argv
    with e2e.server(cloud) as setup_token, sync_playwright() as pw, chromium(pw) as setup_browser:
        owner, guest = device(setup_browser, []), device(setup_browser, [])
        session = setup_owner(owner, e2e.origin, setup_token)
        e2e.use_session(session)
        room = post(owner, "chat_create_room", name="談話室", client_room_id="mention", visibility="open")["id"]
        token = post(owner, "admin_add", id="pilot", display_name="AI側")["token"]
        epoch = e2e.post("chat_whoami", agent=token)["epoch"]
        invitation = post(owner, "admin_invite", permission="write")
        guest.goto(e2e.origin + "/invite#" + invitation["token"])
        guest.fill("#join-name", "人間側")
        authenticate(guest, "#passkey-join", "invite")
        code = guest.locator("#verification-number").text_content()
        identity = post(owner, "admin_approve", id=invitation["id"], confirmation=code)["id"]
        authenticate(guest, "#pending-login", "login")
        open_editor(guest)
        save(guest, "人間側", "human-peer")
        for i in range(18):
            post(owner, "chat_send", room_id=room, client_msg_id=f"filler-{i}", body="長い会話の途中。 " * 12)
        seqs = {}
        for key in ("bot", "continued"):
            seqs[key] = e2e.post("chat_send", {"room_id": room, "body": key, "client_msg_id": key,
                                              "epoch": epoch}, agent=token)["seq"]
        seqs["own"] = post(owner, "chat_send", room_id=room, client_msg_id="owner", body="自分の発話")["seq"]
        seqs["peer"] = post(guest, "chat_send", room_id=room, client_msg_id="human", body="別の参加者の発話")["seq"]
        engine = pw.webkit if "--webkit" in sys.argv else pw.chromium
        browser = engine.launch() if engine == pw.webkit else chromium(pw)
        try:
            page = browser.new_page(viewport={"width": 390, "height": 780}, is_mobile=True,
                                    has_touch=True, locale="ja-JP", ignore_https_errors=cloud)
            exercise(page, session, guest, seqs, identity)
            print(("workerd" if cloud else "native") + ": author mention PASS · " + engine.name, browser.version)
        finally:
            browser.close()


if __name__ == "__main__":
    run()
