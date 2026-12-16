#!/usr/bin/env python3
"""python3 tests/ui/large_attachments.py [--cloud] [--webkit] on disposable local data."""
import base64
import hashlib
import json
from pathlib import Path
import struct
import sys
import zlib

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, paste, run  # noqa: E402
from ui.auth_access import device, post  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402
from ui.room_participants import join  # noqa: E402

MIB = 2 ** 20
LIMIT = 20 * MIB
PART = 768 * 1024


def picture(size):
    # Valid ancillary PNG data. Split IEND across two parts.
    original = (e2e.ROOT / "web/favicon-32.png").read_bytes()
    pad = b"npAD" + bytes(size - len(original) - 12)
    chunk = struct.pack(">I", len(pad) - 4) + pad + struct.pack(">I", zlib.crc32(pad))
    return original[:-12] + chunk + original[-12:]


def choose(page, size):
    page.locator("#pick").evaluate("""(el, size) => {
        const files = new DataTransfer();
        files.items.add(new File([new Uint8Array(size).fill(42)], 'data.bin'));
        el.files = files.files;
        el.dispatchEvent(new Event('change', { bubbles:true }));
    }""", size)


def check_access(page, guest, room, actor, agent, image, msg):
    def grant(permission):
        post(page, "admin_grant", room_id=room, id=actor, permission=permission)

    def guest_part(part, status=200):
        return post(guest, "chat_attachment", id=image["id"], part=part, status=status)

    data = base64.b64encode(bytes(PART)).decode()
    view = post(guest, "chat_whoami")
    draft = dict(client_msg_id="guest", room_id=room, viewer=view, slot=0, size=PART+1)
    ack = post(guest, "chat_upload", **draft, part=0, data_base64=data)
    assert guest_part(0)["part"] == 0
    grant("none")
    guest_part(1, 404)
    post(guest, "chat_attachment", id=image["id"], variant="thumbnail", status=404)
    final = dict(part=1, upload_id=ack["upload_id"], data_base64="AQ==")
    post(guest, "chat_upload", **draft, **final, status=409)
    grant("write")
    guest_part(1, 404)
    draft["viewer"] = post(guest, "chat_whoami")
    post(guest, "chat_upload", **draft, **final, status=400)
    post(page, "admin_grant", room_id=room, id="fetcher", permission="none")
    e2e.post("chat_attachment", {"id": image["id"], "part": 1}, agent=agent, want=404)
    # Pre-join history and all body/thumbnail reads remain closed.
    assert all(m["seq"] != msg["seq"] for m in post(guest, "chat_read", room_id=room)["messages"])


def exercise(page, session):
    page.set_default_timeout(30000)
    errors = []
    page.on("pageerror", lambda e: errors.append(e.name))
    room = e2e.post("chat_create_room", {"client_room_id": "private", "name": "資料"})["id"]
    agent = e2e.post("admin_add", {"id": "fetcher", "display_name": "AI"})["token"]
    e2e.post("admin_grant", {"room_id": room, "id": "fetcher", "permission": "read"})
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    guest = None
    if "--webkit" not in sys.argv:
        guest = device(page.context.browser, errors)
        actor = join(page, guest)
        post(page, "admin_grant", room_id=room, id=actor, permission="write")

    sidebar_tap(page, ".room-link")
    layout(page, 390, 844)
    get = page.locator
    expect(get("#attach")).to_have_attribute("title", "画像・ファイルを添付（原本のまま合計20 MiBまで、最大4個）")
    # The previous unsegmented representation must remain byte-for-byte readable.
    old = base64.b64encode(b"O" * MIB).decode()
    legacy = e2e.post("chat_send", {"client_msg_id": "inline", "room_id": room,
        "attachments": [{"name": "old.dat", "data_base64": old}]})["attachments"][0]
    assert "part_bytes" not in legacy
    assert e2e.post("chat_attachment", {"id": legacy["id"]})["data_base64"] == old

    view = e2e.post("chat_whoami")
    chunk = dict(viewer=view, room_id=room, client_msg_id="bound", slot=0, size=LIMIT+1,
                 part=0, data_base64=base64.b64encode(bytes(PART)).decode())
    assert e2e.post("chat_upload", chunk, want=400)["error"]["code"] == "TOO_LONG"
    e2e.post("chat_upload", {**chunk, "size": LIMIT, "data_base64": "a" * (1040 * 1024)}, want=413)
    e2e.post("chat_upload", chunk, agent=agent, want=403)
    e2e.post("chat_upload", {**chunk, "size": LIMIT})
    e2e.post("chat_upload", {**chunk, "slot": 1, "size": 1, "data_base64": "AQ=="}, want=400)
    assert e2e.post("chat_cancel_upload", {"client_msg_id": "bound"})["cancelled"] == 1
    e2e.post("chat_upload", {**chunk, "size": LIMIT, "part": 1}, want=400)
    # Stage a real image by paste, then attach a second file just below the limit.
    image = picture(2 * PART + 1)
    assert not paste(get("#body"), {"data": base64.b64encode(image).decode(), "name": "資料.png", "type": "image/png"})
    expect(get("#draft-files .file-thumb")).to_be_visible()
    choose(page, LIMIT - len(image) - 1)
    choose(page, 2)
    expect(get("#file-error")).to_contain_text("20 MiB")
    expect(get("#draft-files .file")).to_have_count(2)

    # Lost part and final acknowledgements are retried against the same content.
    page.route("**/api/chat_upload", e2e.lose_ack, times=1)
    page.route("**/api/chat_send", e2e.lose_ack, times=1)
    sizes = []
    page.on("request", lambda req: sizes.append(len(req.post_data_buffer)) if req.url.endswith("/api/chat_upload") else None)
    page.tap("#send")
    expect(get("#send-error")).to_be_visible(timeout=90000)
    with page.expect_response("**/api/chat_send") as event:
        page.tap("#send")
    assert event.value.ok
    msg = event.value.json()
    assert len(sizes) == 1 + 3 + (LIMIT-len(image)-1+PART-1)//PART and max(sizes) < 1040 * 1024
    assert len(e2e.post("chat_read", {"room_id": room})["messages"]) == 2
    first, second = msg["attachments"]
    assert first["part_bytes"] == PART and first["sha256"] == hashlib.sha256(image).hexdigest()
    assert first["thumbnail"]["size"] <= 32768 and first["previewable"]
    assert first["size"] + second["size"] == LIMIT - 1
    assert "data_base64" not in json.dumps(e2e.post("admin_export"))
    expect(get("#messages .image-preview")).to_be_visible()
    page.tap("#messages .preview-file")
    expect(get("#media-viewer")).to_be_visible()
    page.tap("#media-close")
    e2e.post("chat_attachment", {"id": first["id"]}, want=400)
    e2e.post("chat_attachment", {"id": first["id"], "part": 3}, want=400)
    assert e2e.post("chat_attachment", {"id": first["id"], "part": 0}, agent=agent)["part"] == 0
    if guest:
        check_access(page, guest, room, actor, agent, first, msg)

    # The final response can also be lost *before* the send commits. Expire
    # the pending slot before retry and verify the original operation key.
    lost = []

    def discard(route):
        key = route.request.post_data_json["client_msg_id"]
        lost.append((key, route.request.post_data_json["attachments"][0]["upload_id"]))
        assert e2e.post("chat_cancel_upload", {"client_msg_id": key})["cancelled"] == 1
        route.abort()

    choose(page, MIB + 1)
    page.route("**/api/chat_send", discard, times=1)
    page.tap("#send")
    expect(get("#send-error")).to_be_visible(timeout=30000)
    with page.expect_response(lambda res: res.ok and res.url.endswith("/api/chat_send")) as retry:
        page.tap("#send")
    resend = retry.value.request.post_data_json
    assert resend["client_msg_id"] == lost[0][0]
    assert resend["attachments"][0]["upload_id"] != lost[0][1]
    expect(get("#draft-files .file")).to_have_count(0)

    # Exactly 20 MiB: use the browser's actual download, not just metadata.
    choose(page, LIMIT)
    with page.expect_response("**/api/chat_send", timeout=90000) as event:
        page.tap("#send")
    sent = event.value.json()
    file = sent["attachments"][0]
    assert file["size"] == LIMIT and file["sha256"] == hashlib.sha256(b"*" * LIMIT).hexdigest()
    with page.expect_download(timeout=90000) as download:
        page.tap(f"#msg-{sent['seq']} .download-file")
    assert hashlib.sha256(Path(download.value.path()).read_bytes()).hexdigest() == file["sha256"]
    e2e.post("chat_delete", {"seq": sent["seq"]})
    e2e.post("chat_attachment", {"id": file["id"], "part": 0}, want=404)
    e2e.post("admin_delete_room", {"room_id": room, "confirm_room_id": room, "expected_version": 0})
    e2e.post("chat_attachment", {"id": first["id"], "part": 0}, want=404)
    e2e.post("chat_attachment", {"id": first["id"], "variant": "thumbnail"}, want=404)
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "20 MiB attachment round trip")
