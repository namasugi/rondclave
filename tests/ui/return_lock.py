#!/usr/bin/env python3
"""Cache revalidation and passkey lock against disposable localhost or workerd."""

import base64
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.passkey_fixture import close_sidebar, owner_page, setup_owner, sidebar_tap  # noqa: E402


def check(page, token):
    errors = []
    page.on("pageerror", lambda err: errors.append(err.name))
    session = setup_owner(page, e2e.origin, token)
    e2e.use_session(session)
    room = e2e.post("chat_create_room", {"name": "写真室", "client_room_id": "photo"})["id"]
    e2e.post("chat_create_room", {"name": "作業室", "client_room_id": "other"})
    png = (e2e.ROOT / "web" / "favicon-32.png").read_bytes()
    message = e2e.post("chat_send", {
        "room_id": room, "client_msg_id": "fixture", "body": "テスト用の非公開本文",
        "attachments": [{"name": "写真.png", "mime": "image/png",
                         "data_base64": base64.b64encode(png).decode()}],
    })
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    page.set_default_timeout(6000)
    get = page.locator

    def enter(name):
        with page.expect_response("**/api/chat_read") as read:
            sidebar_tap(page, get(".room-link").filter(has_text=name))
        response = read.value
        assert "no-store" in response.headers["cache-control"]
        assert response.status == 200, response.status
        return response.json()

    def opened():
        expect(get("#messages")).to_contain_text("テスト用の非公開本文")

    def hide():
        page.evaluate("""() => {
            Object.defineProperty(document, 'hidden', { configurable: true, value: true });
            document.dispatchEvent(new Event('visibilitychange'));
        }""")

    def show():
        page.evaluate("""() => {
            delete document.hidden;
            document.dispatchEvent(new Event('visibilitychange'));
        }""")

    def locked():
        expect(get("#app")).to_be_hidden()
        expect(get("#passkey-login")).to_be_visible()
        expect(get("dialog[open]")).to_have_count(0)
        assert page.evaluate(r"""() => !/テスト用の非公開本文|写真室|写真\.png|未送信/.test(
            document.body.textContent + document.getElementById('body').value +
            JSON.stringify(localStorage) + JSON.stringify(sessionStorage))""")

    def unlock():
        with page.expect_response("**/auth/finish") as finish:
            page.tap("#passkey-login")
        result = finish.value
        assert result.status == 200 and "no-store" in result.headers["cache-control"]
        assert "screen_key" in result.json() and "session" not in result.json()
        expect(get("#app")).to_be_visible()

    def toggle(setting):
        with page.expect_response("**/api/session_lock") as response:
            get("#return-lock").select_option(setting)
        assert response.value.status == 200, response.value.status
        assert "no-store" in response.value.headers["cache-control"]
        expect(get("#return-lock")).to_be_enabled()
        expect(get("#return-lock")).to_have_value(setting)

    assert enter("写真室")["messages"]
    opened()
    hide()
    show()
    opened()
    enter("作業室")
    cached = enter("写真室")
    assert cached["not_modified"] and "messages" not in cached
    opened()
    for hit in (False, True):
        with page.expect_response("**/api/chat_attachment") as read:
            get(f"#msg-{message['seq']} .preview-file").tap()
        assert "no-store" in read.value.headers["cache-control"]
        data = read.value.json()
        assert bool(data.get("not_modified")) == hit and ("data_base64" in data) != hit
        page.tap("#media-close")
    # Even a warm file must not open during a grant change.
    page.route("**/api/chat_attachment", lambda route: route.fulfill(
        status=409, json={"error": {"code": "ACCESS_CHANGED"}}), times=1)
    get(f"#msg-{message['seq']} .preview-file").tap()
    expect(get("#messages")).to_be_empty()
    expect(get("#media-close")).to_be_hidden()
    assert enter("写真室")["messages"]
    opened()
    sidebar_tap(page, "#sidebar-manage")
    get("#open-settings-security").tap()
    expect(get("#return-lock")).to_have_value("off")
    page.evaluate("""() => { window.pk = window.PublicKeyCredential;
        Object.defineProperty(window, 'PublicKeyCredential', { configurable: true, value: undefined });
    }""")
    get("#return-lock").select_option("on")
    expect(get("#return-lock")).to_have_value("off")
    page.evaluate("() => Object.defineProperty(window, 'PublicKeyCredential', {value: window.pk})")
    # Unsent files must not block rekeying or silently follow a new session.
    draft = dict(viewer=e2e.post("chat_whoami"), room_id=room, client_msg_id="before-lock",
                   size=3, slot=0, part=0, data_base64="YWJj")
    before = e2e.post("chat_upload", draft)
    toggle("on")
    e2e.post("chat_read", {"room_id": room}, want=401)
    e2e.post("chat_attachment", {"id": message["attachments"][0]["id"]}, want=401)
    page.keyboard.press("Escape")
    expect(get("#settings")).to_be_visible()
    page.keyboard.press("Escape")
    expect(get("#management")).to_be_hidden()
    close_sidebar(page)
    opened()
    get("#body").fill("未送信")
    page.evaluate("window.dispatchEvent(new Event('blur'))")
    opened()
    get(f"#msg-{message['seq']} .preview-file").tap()
    expect(get("#media-close")).to_be_visible()
    hide()
    locked()
    show()
    locked()
    unlock()
    opened()
    expect(get("#room-drawer")).to_be_hidden()
    expect(get("#body")).to_have_value("未送信")
    # A settings sheet above the drawer must close, too, including with
    # reduced motion. Returning may not present either layer over chat.
    page.emulate_media(reduced_motion="reduce")
    sidebar_tap(page, "#sidebar-manage")
    get("#open-settings-security").tap()
    expect(get("#management")).to_be_visible()
    expect(get("#return-lock")).to_have_value("on")
    hide()
    locked()
    show()
    locked()
    unlock()
    opened()
    expect(get("#room-drawer")).to_be_hidden()
    expect(get("#body")).to_have_value("未送信")
    page.emulate_media(reduced_motion="no-preference")
    # A suspended history entry must not expose its previous window.
    page.evaluate("""() => {
        for (const event of ['pagehide', 'pageshow'])
          dispatchEvent(new PageTransitionEvent(event, {persisted: true}));
    }""")
    locked()
    unlock()
    opened()
    expect(get("#room-drawer")).to_be_hidden()
    expect(get("#body")).to_have_value("")
    pending = []
    page.route("**/api/chat_attachment", lambda route: pending.append(route), times=1)
    with page.expect_request("**/api/chat_attachment"):
        get(f"#msg-{message['seq']} .preview-file").tap()
    hide()
    locked()
    show()
    assert pending
    pending[0].fulfill(status=200, json={
        **message["attachments"][0], "data_base64": base64.b64encode(png).decode(),
    })
    locked()
    page.reload()
    locked()
    unlock()
    sidebar_tap(page, "#sidebar-manage")
    get("#open-settings-security").tap()
    toggle("off")
    e2e.use_session(next(c for c in page.context.cookies(e2e.origin) if c["name"] == session["name"]))
    resumed = e2e.post("chat_upload", draft)
    assert before["upload_id"] != resumed["upload_id"]
    send = dict(room_id=room, viewer=draft["viewer"], client_msg_id=draft["client_msg_id"],
                attachments=[dict(name="ok.txt", upload_id=before["upload_id"], sha256=before["sha256"])])
    assert e2e.post("chat_send", send, want=400)["error"]["code"] == "UPLOAD_EXPIRED"
    send["attachments"][0]["upload_id"] = resumed["upload_id"]
    assert e2e.post("chat_send", send)["attachments"][0]["size"] == 3
    hide()
    show()
    expect(get("#app")).to_be_visible()
    page.reload()
    expect(get("#app")).to_be_visible()
    sidebar_tap(page, "#sidebar-manage")
    get("#open-settings-security").tap()
    toggle("on")
    page.tap("#manage-back")
    page.tap("#logout")
    locked()
    page.reload()
    locked()
    assert not errors, errors


if __name__ == "__main__":
    cloud = "--cloud" in sys.argv
    with e2e.server(cloud) as setup, sync_playwright() as pw, owner_page(pw, cloud) as owner:
        check(owner, setup)
    print("PASS: authenticated cache, opt-in lock, WebAuthn, BFCACHE, delayed fetch, logout")
