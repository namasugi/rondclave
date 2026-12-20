#!/usr/bin/env python3
"""Jump-to-latest behavior against a disposable Hub. Pass --cloud or --webkit."""

import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.client_probe import observe_client  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    errors, reads, marks = [], [], []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on("request", lambda req: reads.append(req.post_data_json)
            if req.url.endswith("/api/chat_read") else marks.append(req.post_data_json)
            if req.url.endswith("/api/owner_mark") else None)
    token = e2e.post("admin_add", {"id": "speaker", "display_name": "話者"})["token"]
    epoch = e2e.post("chat_whoami", agent=token)["epoch"]
    room = e2e.post("chat_create_room", {
        "name": "長い会話", "client_room_id": "long", "visibility": "open"})["id"]
    short = e2e.post("chat_create_room", {
        "name": "短い会話", "client_room_id": "short", "visibility": "open"})["id"]

    def send(key, text, dest=room):
        return e2e.post("chat_send", {"room_id": dest, "client_msg_id": f"{dest}:{key}",
                                    "body": text, "epoch": epoch}, agent=token)["seq"]

    oldest = send(0, "特別な最初の投稿")
    for n in range(1, 55):
        send(n, "会話の記録 " + str(n))
    send(1, "一件目", short)
    observe_client(page)
    page.context.add_cookies([session])
    page.emulate_media(reduced_motion="reduce")
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    feed, latest, messages, read_all = map(get, ("#feed", "#latest", "#messages", "#read-all"))
    sidebar_tap(page, get(".room-link").filter(has_text="長い会話"))
    expect(messages).to_contain_text("会話の記録 54")
    expect(latest).to_be_hidden()
    def settle_feed():
        page.evaluate("""async () => {
            const frame = () => new Promise(requestAnimationFrame);
            if (document.fonts) await document.fonts.ready;
            const feed = document.getElementById('feed'), composer = document.getElementById('composer');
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

    expect(read_all).to_be_visible()
    assert not marks
    settle_feed()
    # The last post can be visible while the explicit mark-all control below
    # it is not. Its height isn't evidence of another unseen post.
    feed.evaluate("""f => f.scrollTop -= f.clientHeight + f.getBoundingClientRect().top -
                  document.querySelector('#messages article:last-of-type').getBoundingClientRect().bottom - 2""")
    expect(latest).to_be_hidden()

    before = feed.bounding_box()
    feed.evaluate("f => f.scrollTop = 0")
    expect(latest).to_be_visible()
    expect(latest).to_have_accessible_name("最新のメッセージへ")
    expect(latest).to_have_text("")
    expect(latest.locator("svg")).to_have_count(1)
    assert feed.bounding_box() == before
    assert latest.bounding_box()["y"] + latest.bounding_box()["height"] <= get("#composer").bounding_box()["y"]
    before_reads = len(reads)
    view = get("#messages article").last.element_handle()
    latest.press("Enter")
    expect(latest).to_be_hidden()
    expect(feed).to_be_focused()
    assert len(reads) == before_reads and view.evaluate("el => el.isConnected")
    assert not marks

    settle_feed()
    feed.evaluate("f => f.scrollTop = 0")
    expect(latest).to_be_visible()
    get("#body").fill("編集中の下書き")
    get("#pick").set_input_files({"name": "note.txt", "mimeType": "text/plain", "buffer": b"fixture"})
    expect(get("#draft-files")).to_contain_text("note.txt")
    get("#body").blur()
    page.set_viewport_size({"width": 360, "height": 615})
    expect(latest).to_be_visible()
    assert feed.evaluate("f => f.scrollTop") < 20
    send("new-1", "画面外の新しい投稿")
    expect(get("#newer")).to_be_visible()
    expect(messages).not_to_contain_text("画面外の新しい投稿")
    expect(latest).to_be_visible()
    latest.tap()
    expect(messages).to_contain_text("画面外の新しい投稿")
    expect(get("#body")).to_have_value("編集中の下書き")
    expect(get("#draft-files")).to_contain_text("note.txt")
    expect(latest).to_be_hidden()
    assert not marks
    read_all.click()
    expect(read_all).to_be_hidden()
    send("new-2", "末尾での自動更新")
    expect(messages).to_contain_text("末尾での自動更新")
    expect(latest).to_be_hidden()

    sidebar_tap(page, "#sidebar-search-toggle")
    get("#filter").fill("特別な最初の投稿")
    get("#filter").press("Enter")
    get(".sidebar-hit").filter(has_text="特別な最初の投稿").click()
    expect(get(f"#msg-{oldest}")).to_be_visible()
    expect(latest).to_be_visible()  # Historical window is short but outdated.
    latest.tap()
    expect(messages).to_contain_text("末尾での自動更新")
    expect(latest).to_be_hidden()
    expect(get("#body")).to_have_value("編集中の下書き")

    sidebar_tap(page, get(".room-link").filter(has_text="短い会話"))
    expect(messages).to_contain_text("一件目")
    expect(latest).to_be_hidden()
    send(2, "二件目", short)
    expect(messages).to_contain_text("二件目")
    expect(latest).to_be_hidden()
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "jump to latest")
