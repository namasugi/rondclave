#!/usr/bin/env python3
"""python3 tests/ui/media_view.py [--webkit] [--cloud] after cargo build --locked."""

import base64
from pathlib import Path
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, layout, paste, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def gestures(page):
    stage = page.locator("#media-stage")
    image = page.locator("#media-image")
    # Compare zoom against the resting image, not a frame of the opening.
    page.locator("#media-viewer").evaluate(
        "d => Promise.allSettled(d.getAnimations().map(a => a.finished))"
    )
    width = image.bounding_box()["width"]

    def wider():
        page.wait_for_function("""width =>
            document.getElementById('media-image').getBoundingClientRect().width > width + 5
        """, arg=width)

    def fit():
        page.wait_for_function("""width =>
            Math.abs(document.getElementById('media-image').getBoundingClientRect().width - width) < 1
        """, arg=width)

    page.tap("#media-zoom-in")
    wider()
    page.tap("#media-zoom-out")
    fit()

    # A pair of touch pointers reaches the same stage handlers in both engines.
    stage.evaluate("""stage => {
        const r = stage.getBoundingClientRect()
        function point(type, id, offset) {
            stage.dispatchEvent(new PointerEvent('pointer' + type, {
                bubbles: true, cancelable: true, pointerId: id, pointerType: 'touch',
                clientX: r.left + r.width / 2 + offset, clientY: r.top + r.height / 2,
                buttons: type === 'up' ? 0 : 1, isPrimary: id === 71
            }))
        }
        point('down', 71, -36); point('down', 72, 36)
        point('move', 71, -90); point('move', 72, 90)
        point('cancel', 71, -90); point('up', 72, 90)
        point('move', 71, -130)
    }""")
    wider()
    r = stage.bounding_box()
    x, y = r["x"] + r["width"] / 2, r["y"] + r["height"] / 2
    left = image.bounding_box()["x"]
    page.mouse.move(x, y)
    page.mouse.down()
    page.mouse.move(x + 42, y, steps=4)
    page.mouse.up()
    expect(page.locator("#media-zoom")).to_have_text("250%")
    page.wait_for_function("""left =>
        document.getElementById('media-image').getBoundingClientRect().left > left + 10
    """, arg=left)
    page.tap("#media-reset")
    fit()
    page.focus("#media-close")
    page.keyboard.press("=")
    wider()
    page.keyboard.press("0")
    fit()
    for w, h in ((568, 320), (320, 568)):
        page.set_viewport_size({"width": w, "height": h})
        page.wait_for_function("""() => {
            const dialog = document.getElementById('media-viewer')
            const stage = document.getElementById('media-stage')
            const image = document.getElementById('media-image').getBoundingClientRect()
            return dialog.scrollWidth <= dialog.clientWidth + 1 &&
                Math.abs(image.width - Math.min(stage.clientWidth, stage.clientHeight)) < 1 &&
                [...dialog.querySelectorAll('button, a')].filter(b => b.offsetWidth).every(button => {
                    const r = button.getBoundingClientRect()
                    return r.left >= -1 && r.right <= innerWidth + 1 && r.top >= -1 &&
                        r.bottom <= innerHeight + 1 && button.contains(
                            document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2))
                })
        }""")


def exercise(page, session):
    errors, reads = [], []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.set_default_timeout(7000)
    get = page.locator
    # No OS share sheet. Capture the exact files and require an explicit click.
    page.add_init_script("""
        window.shares = []
        window.allowFiles = true
        let clicked = false
        document.addEventListener('click', e => {
            clicked = e.isTrusted && !!e.target.closest('#media-share')
        }, true)
        document.addEventListener('click', () => { clicked = false })
        Object.defineProperties(navigator, {
            canShare: {value: data => allowFiles && data.files?.[0] instanceof File},
            share: {value: async data => shares.push({clicked, files: data.files})}
        })
    """)

    def observe(request):
        if request.url.endswith("/api/chat_attachment"):
            assert request.method == "POST"
            reads.append(request.post_data_json)

    page.on("request", observe)
    room = e2e.post("chat_create_room", {"name": "写真", "client_room_id": "photos"})["id"]
    old = (e2e.ROOT / "web" / "favicon-32.png").read_bytes()
    legacy = e2e.post("chat_send", {
        "room_id": room, "client_msg_id": "earlier",
        "attachments": [{"name": "旧.png", "mime": "image/png", "data_base64": base64.b64encode(old).decode()}]
    })
    assert not legacy["attachments"][0].get("thumbnail")
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, ".room-link")
    layout(page, 320, 568)
    originals = [(e2e.ROOT / "web" / name).read_bytes() for name in ("icon-512.png", "icon-maskable.png")]
    get("#attach").tap()
    with page.expect_file_chooser() as picker:
        get("#attach-file").tap()
    picker.value.set_files({"name": "旅.png", "mimeType": "image/png", "buffer": originals[0]})
    assert not paste(get("#body"), {
        "name": "街.png", "type": "image/png", "data": base64.b64encode(originals[1]).decode()
    })
    expect(get("#draft-files .file")).to_have_count(2)
    expect(get("#draft-files .file-thumb")).to_have_count(2)
    # Let post-send synchronization finish before reloading the whole document.
    with (page.expect_request_finished(lambda r: r.url.endswith("/api/browser_sync")) as synced,
          page.expect_response("**/api/chat_send") as event):
        page.tap("#send")
    synced_response = synced.value.response()
    assert synced_response is not None and synced_response.ok
    sent = event.value.json()
    assert event.value.ok and len(sent["attachments"]) == 2
    for raw, meta in zip(originals, sent["attachments"]):
        assert meta["size"] == len(raw) and 0 < meta["thumbnail"]["size"] <= 32768
        assert 0 < meta["thumbnail"]["width"] == meta["thumbnail"]["height"] <= 256
        assert "data_base64" not in meta["thumbnail"]
    expect(get("#draft-files .file")).to_have_count(0)
    expect(get(f"#msg-{sent['seq']} .preview-file img")).to_have_count(2)
    expect(get(f"#msg-{sent['seq']} .preview-file img").last).to_be_visible()
    assert all(row.get("variant") == "thumbnail" for row in reads)

    # After a reload the list must obtain actual small images, not CSS-scaled originals.
    page.reload(wait_until="networkidle")
    reads.clear()
    sidebar_tap(page, ".room-link")
    tiles = get(f"#msg-{sent['seq']} .attachment")
    expect(tiles).to_have_count(2)
    for i in range(2):
        trigger = tiles.nth(i).locator(".preview-file")
        trigger.scroll_into_view_if_needed()
        preview = trigger.locator("img")
        expect(preview).to_be_visible()
        preview.evaluate("image => image.decode()")
        assert preview.evaluate("image => image.naturalWidth > 0 && Math.max(image.naturalWidth, image.naturalHeight) <= 256")
    assert all(row.get("variant") == "thumbnail" for row in reads)
    assert {row["id"] for row in reads} == {meta["id"] for meta in sent["attachments"]}

    dialog = get("#media-viewer")

    def open_file(trigger, width):
        trigger.focus()
        trigger.tap()
        expect(dialog).to_be_visible()
        page.wait_for_function("""w => {
            const image = document.getElementById('media-image')
            return image && image.complete && image.naturalWidth === w
        }""", arg=width)

    first = tiles.first.locator(".preview-file")
    open_file(first, 512)
    assert [row["id"] for row in reads if row.get("variant") != "thumbnail"] == [sent["attachments"][0]["id"]]
    gestures(page)
    assert page.evaluate("shares.length") == 0
    page.tap("#media-share")
    page.wait_for_function("() => shares.length === 1")
    shared = page.evaluate("""async () => {
        const {files, clicked} = shares[0], file = files[0]
        return [clicked, files.length, file instanceof File, file.name, file.type,
                [...new Uint8Array(await file.arrayBuffer())]]
    }""")
    assert shared[:5] == [True, 1, True, "旅.png", "image/png"]
    assert bytes(shared[5]) == originals[0]
    page.tap("#media-close")
    expect(dialog).to_be_hidden()
    expect(first).to_be_focused()

    # No thumbnail in earlier messages. Preview on demand and save if sharing is unavailable.
    page.evaluate("window.allowFiles = false")
    earlier = get(f"#msg-{legacy['seq']} .preview-file")
    open_file(earlier, 32)
    expect(get("#media-share")).to_be_hidden()
    with page.expect_download() as event:
        page.tap("#media-save")
    assert event.value.suggested_filename == "旧.png"
    assert Path(event.value.path()).read_bytes() == old
    page.keyboard.press("Escape")
    expect(dialog).to_be_hidden()
    expect(earlier).to_be_focused()
    open_file(tiles.last.locator(".preview-file"), 512)
    page.tap("#media-close")
    expect(dialog).to_be_hidden()
    expect(get("#body")).to_be_visible()
    assert page.evaluate("shares.length") == 1
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "image attachments")
