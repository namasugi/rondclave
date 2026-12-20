#!/usr/bin/env python3
"""Owner chat acceptance tests on a disposable loopback hub.

After cargo build --locked: python3 tests/ui/chat_features.py [--webkit] [--cloud]
Requires Playwright Chromium plus WebKit for --webkit. --cloud uses local workerd.
"""

import base64
import re
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.passkey_fixture import chromium, close_sidebar, open_sidebar, owner_page, setup_owner, sidebar_tap  # noqa: E402


def layout(page, width, height):
    page.set_viewport_size({"width": width, "height": height})
    page.wait_for_function("""() => {
        const rect = id => document.getElementById(id).getBoundingClientRect()
        const fits = id => {
            const r = rect(id)
            return r.width > 0 && r.left >= -1 && r.right <= innerWidth + 1 &&
                r.top >= -1 && r.bottom <= innerHeight + 1
        }
        const send = rect('send')
        const hit = document.elementFromPoint(send.left + send.width / 2, send.top + send.height / 2)
        const header = matchMedia('(max-width: 760px)').matches ? 'open-drawer' : 'control'
        return [header,'body','send'].every(fits) && document.getElementById('send').contains(hit) &&
            document.documentElement.scrollWidth <= innerWidth &&
            rect('feed').height > 0 && rect(header).bottom < rect('body').top
    }""")


def paste(field, file=None):
    # Exercise ClipboardEvent + DataTransfer in both engines, without reading
    # the system clipboard. A text-only paste must retain its native behavior.
    return field.evaluate("""(el, file) => {
        const data = new DataTransfer()
        data.setData('text/plain', 'メモ')
        if (file) {
            const bytes = Uint8Array.from(atob(file.data), c => c.charCodeAt(0))
            data.items.add(new File([bytes], file.name, {type: file.type}))
        }
        return el.dispatchEvent(new ClipboardEvent('paste', {
            bubbles:true, cancelable:true, clipboardData:data
        }))
    }""", file)


def exercise(page, session):
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.set_default_timeout(7000)
    get = page.locator
    field = get("#body")
    token = e2e.post("admin_add", {"id": "qa-echo", "display_name": "エコー"})["token"]
    epoch = e2e.post("chat_whoami", agent=token)["epoch"]
    room = e2e.post("chat_create_room", {"visibility": "open", "name": "作業室", "client_room_id": "room-a"})["id"]
    e2e.post("chat_create_room", {"visibility": "open", "name": "別室", "client_room_id": "room-b"})
    for n in range(16):
        source = e2e.post("chat_send", {
            "room_id": room, "client_msg_id": "note-" + str(n), "epoch": epoch,
            "body": "表示を確認します。" + str(n + 1)
        }, agent=token)
    seq = source["seq"]
    original = get("#msg-" + str(seq))

    def open_room(name="作業室"):
        sidebar_tap(page, get(".room-link").filter(has_text=name))
        expect(field).to_be_visible()
        expect(get("#title")).to_have_text(name)

    def send():
        with page.expect_response("**/api/chat_send") as event:
            get("#send").tap()
        assert event.value.ok
        message = event.value.json()
        expect(get("#msg-" + str(message["seq"]))).to_be_attached()
        expect(field).to_have_value("")
        return message

    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    open_room()
    expect(original).to_be_attached()
    layout(page, 320, 568)
    field.fill("確定前")
    field.dispatch_event("compositionstart")
    field.dispatch_event("keydown", {"key": "Enter", "ctrlKey": True, "isComposing": True})
    field.dispatch_event("compositionend")
    expect(field).to_have_value("確定前")
    expect(get("#messages article")).to_have_count(16)
    assert paste(field)

    # Choose a real participant, not the @-part of an email address.
    original.locator(".more").tap()
    original.locator(".reply-action").tap()
    field.fill("確認 @qa-e")
    get('#mention-options .mention-option[data-id="qa-echo"]').tap()
    expect(field).to_be_focused()
    text = field.input_value()
    assert "@qa-echo" in text
    page.keyboard.insert_text(" 宛先 mail@qa-echo.example")
    reply = send()
    assert reply["reply_to"] == seq and reply["quote_of"] is None
    assert reply["mentions"] == ["qa-echo"]
    item = get("#msg-" + str(reply["seq"]))
    expect(item.locator('.mention[data-id="qa-echo"]')).to_have_count(1)
    expect(item.locator(".quote")).to_contain_text(source["body"])
    item.locator(".quote").tap()
    expect(original).to_have_class(re.compile(r"\bfocused\b"))

    # A standalone quote is not a reply.
    original.locator(".more").tap()
    original.locator(".quote-action").tap()
    expect(get("#replying")).to_be_visible()
    quote = send()
    assert quote["quote_of"] == seq and quote["reply_to"] is None
    expect(get("#msg-" + str(quote["seq"]) + " .quote.explicit")).to_contain_text(source["body"])

    # A second participant's reaction changes without adding a new message.
    chip = original.locator('.reaction[data-emoji="👍"]')
    original.locator(".more").tap()
    page.route("**/api/chat_react", e2e.lose_ack, times=1)
    original.locator('.emoji[data-emoji="👍"]').tap()
    expect(chip).to_contain_text("1")

    def peer_react(active):
        e2e.post("chat_react", {"seq": seq, "emoji": "👍", "active": active, "epoch": epoch}, agent=token)
        sidebar_tap(page, "#refresh")
        close_sidebar(page)

    peer_react(True)
    expect(chip).to_contain_text("2")
    expect(chip).to_have_attribute("aria-pressed", "true")
    original.locator(".more").tap()
    who = original.locator(".react-who")
    expect(who).to_contain_text("@owner")
    expect(who).to_contain_text("@qa-echo")
    original.locator(".more").tap()
    chip.tap()
    expect(chip).to_have_attribute("aria-pressed", "false")
    expect(chip).to_contain_text("1")
    peer_react(False)
    expect(chip).to_have_count(0)
    expect(get("#messages article")).to_have_count(18)

    # Retain a file-only draft in its original room, then recover from a lost ACK.
    data = "試験データ\n".encode()
    notes = {"name": "確認.txt", "mimeType": "text/plain", "buffer": data}
    get("#attach").tap()
    with page.expect_file_chooser() as picker:
        get("#attach-file").tap()
    picker.value.set_files(notes)
    files = get("#draft-files .file")
    expect(files).to_have_count(1)
    open_room("別室")
    expect(files).to_have_count(0)
    open_room()
    expect(files).to_have_count(1)
    files.locator(".remove-file").tap()
    expect(files).to_have_count(0)
    expect(get("#send")).to_be_disabled()

    image = (e2e.ROOT / "web" / "favicon-32.png").read_bytes()
    field.focus()
    assert not paste(field, {"name": "図.png", "type": "image/png", "data": base64.b64encode(image).decode()})
    expect(files).to_have_count(1)
    expect(field).to_have_value("")
    get("#pick").set_input_files(notes)
    expect(files).to_have_count(2)
    # The send control and the first suggestion fit even with the tray open.
    original.locator(".more").tap()
    original.locator(".reply-action").tap()
    field.fill("一行目\n二行目\n三行目\n@qa")
    expect(get("#mention-options")).to_be_visible()
    layout(page, 320, 350)
    page.wait_for_function("""() => {
        const rect = id => document.getElementById(id).getBoundingClientRect()
        return rect('mention-options').top >= rect('split').top - 1 &&
            rect('mention-options').height >= 44 && rect('send').bottom <= innerHeight
    }""")
    field.fill("")
    get("#cancel-reply").tap()
    layout(page, 320, 410)
    page.route("**/api/chat_send", e2e.lose_ack, times=1)
    with page.expect_request("**/api/chat_send") as first:
        get("#send").tap()
    expect(get("#send-error")).to_be_visible()
    expect(files).to_have_count(2)
    with page.expect_request("**/api/chat_send") as retry:
        sent = send()
    assert retry.value.post_data_json == first.value.post_data_json
    expect(files).to_have_count(0)
    expect(get("#messages article")).to_have_count(19)
    assert not sent["body"] and len(sent["attachments"]) == 2
    assert all("data_base64" not in meta for meta in sent["attachments"])
    post = get("#msg-" + str(sent["seq"]))
    tile = post.locator(".attachments .attachment")
    expect(tile).to_have_count(2)
    expect(tile.filter(has_text=notes["name"]).locator(".preview-file")).to_have_count(0)
    with page.expect_request(lambda req: req.url.endswith("/api/chat_attachment") and
                             req.post_data_json.get("variant") != "thumbnail") as fetch:
        tile.filter(has_text="図.png").locator(".preview-file").tap()
    assert fetch.value.method == "POST" and fetch.value.post_data_json["id"] == sent["attachments"][0]["id"]
    expect(get("#media-viewer")).to_be_visible()
    page.wait_for_function("() => document.getElementById('media-image').naturalWidth === 32")
    page.tap("#media-close")
    expect(get("#media-viewer")).to_be_hidden()
    with page.expect_download() as event:
        tile.filter(has_text="確認.txt").locator(".download-file").tap()
    download = event.value
    assert download.suggested_filename == notes["name"]
    assert Path(download.path()).read_bytes() == data
    for width, height in [(390, 844), (844, 390), (1440, 900), (320, 568)]:
        layout(page, width, height)

    # Reject an oversized selection without discarding text or a valid attachment.
    get("#feed").evaluate("""async el => {
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))
        el.scrollTop = 100
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))
    }""")
    field.fill("下書き")
    get("#pick").set_input_files(notes)
    expect(files).to_have_count(1)
    get("#pick").evaluate("""el => {
        const files = new DataTransfer()
        files.items.add(new File([new Uint8Array(20 * 1024 * 1024 + 1)], 'large.txt'))
        el.files = files.files
        el.dispatchEvent(new Event('change', {bubbles: true}))
    }""")
    expect(get("#file-error")).to_be_visible()
    expect(files).to_have_count(1)
    expect(field).to_have_value("下書き")
    assert get("#feed").evaluate("el => el.scrollTop < 200")
    open_sidebar(page)
    expect(get("#refresh")).to_be_visible()
    expect(get("#refresh")).to_be_enabled()
    expect(get("#gate")).to_be_hidden()
    page.context.clear_cookies()
    # Background sync may already reveal #gate before the manual refresh click.
    page.evaluate('() => { if (document.getElementById("gate").hidden) document.getElementById("refresh").click(); }')
    expect(get("#gate")).to_be_visible()
    expect(get("#app")).to_be_hidden()
    expect(files).to_have_count(0)
    expect(field).to_have_value("")
    expect(get("#messages article")).to_have_count(0)
    assert not errors, errors


def run(scenario, label):
    cloud = "--cloud" in sys.argv
    webkit = "--webkit" in sys.argv
    with e2e.server(cloud) as setup_token, sync_playwright() as p:
        # WebKit lacks Chromium's virtual authenticator. Seed both engines with
        # the same short-lived session obtained through the production setup UI.
        with owner_page(p, cloud) as owner:
            session = setup_owner(owner, e2e.origin, setup_token)
            e2e.use_session(session)
        engine = p.webkit if webkit else p.chromium
        browser = engine.launch() if webkit else chromium(p)
        try:
            context = browser.new_context(viewport={"width": 390, "height": 780}, is_mobile=True,
                                          has_touch=True, locale="ja-JP", ignore_https_errors=cloud)
            scenario(context.new_page(), session)
            print(("workerd" if cloud else "native") + ": " + label + " PASS · " + engine.name, browser.version)
        finally:
            browser.close()


if __name__ == "__main__":
    run(exercise, "chat features")
