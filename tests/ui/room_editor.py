#!/usr/bin/env python3
"""Room-scoped owner controls on a disposable hub, never a public invite."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    errors, writes, prompts = [], [], []
    page.set_default_timeout(7000)
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on("dialog", lambda d: (prompts.append(d.message), d.accept()))

    def inspect_request(request):
        operation = request.url.split("/")[-1]
        if operation in ("admin_grant", "admin_member", "admin_invite", "admin_add", "admin_revoke"):
            writes.append((operation, request.post_data_json))

    page.on("request", inspect_request)
    get = page.locator
    room = e2e.post("chat_create_room", {"name": "朝の読書会", "topic": "次に読む本と、今週気になった一節。",
                                         "client_room_id": "reading"})["id"]
    other = e2e.post("chat_create_room", {"name": "書庫", "client_room_id": "archive"})["id"]
    for person, name in (("soda", "ソーダ"), ("fern", "シダ"), ("rain", "あめ"), ("old", "無効なAI")):
        e2e.post("admin_add", {"id": person, "display_name": name})
    e2e.post("admin_revoke", {"id": "old"})
    for person in ("soda", "fern"):
        e2e.post("admin_grant", {"room_id": room, "id": person, "permission": "read"})
    e2e.post("admin_grant", {"room_id": other, "id": "rain", "permission": "write"})
    e2e.post("chat_send", {"room_id": room, "body": "次はどれにしましょう？", "client_msg_id": "start"})
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, get(".room-link").filter(has_text="朝の読書会"))
    get("#peek-mobile").tap()
    info = get("#room-info")
    expect(get("#context-name")).to_have_text("朝の読書会")
    expect(get("#participant-count")).to_have_text("1人・AI 2体")
    expect(get("#room-participants")).not_to_contain_text("あめ")
    with page.expect_response(lambda r: r.url.endswith("/admin_access") and
                              "room_id" in r.request.post_data_json) as result:
        get("#manage-room").tap()
    assert result.value.request.post_data_json == {"room_id": room}
    data = result.value.json()
    assert set(data) == {"room_id", "seats"} and data["room_id"] == room
    assert all(set(s) == {"id", "handle", "display_name", "role", "permission"} for s in data["seats"])
    expect(get("#management")).to_be_hidden()
    expect(info).not_to_contain_text("書庫")
    expect(get("#seat-invite")).to_have_attribute("aria-pressed", "true")
    expect(get("#seats")).not_to_contain_text("無効なAI")
    expect(get("#seats")).not_to_contain_text("ソーダ")
    rain = get(".seat-person").filter(has_text="@rain")
    rain.tap()
    expect(get('.seat-options [value="read"]')).to_be_checked()
    expect(get(".seat-choices")).to_contain_text("招待後の投稿だけが見えます")
    assert not writes
    get(".seat-choices .primary").tap()
    expect(get("#seat-feedback")).to_contain_text("招待しました")
    get("#seat-edit").tap()
    rain.tap()
    expect(get(".seat-choices .primary")).to_be_disabled()
    get('.seat-options [value="write"]').check()
    get(".seat-choices .primary").tap()
    expect(get("#seat-feedback")).to_contain_text("変更しました")
    expect(rain).to_contain_text("閲覧と投稿")
    rain.tap()
    get(".remove-seat").tap()
    expect(get("#seat-feedback")).to_contain_text("この部屋から外しました")
    expect(rain).to_have_count(0)
    assert [q["permission"] for op, q in writes] == ["read", "write", "none"]
    assert all(op == "admin_grant" and q["room_id"] == room and q["id"] == "rain" for op, q in writes)
    assert len(prompts) == 3 and all("朝の読書会" in p and "@rain" in p for p in prompts)
    assert "rain" in {p["id"] for p in e2e.post("chat_participants", {"room_id": other})}
    page.keyboard.press("Escape")
    expect(get("#room-editor")).to_be_hidden()
    expect(get("#manage-room")).to_be_focused()
    expect(get("#room-participants")).not_to_contain_text("あめ")
    page.set_viewport_size({"width": 320, "height": 568})
    page.emulate_media(color_scheme="dark", reduced_motion="reduce")
    get("#manage-room").tap()
    get("#seat-edit").tap()
    get(".seat-person").first.tap()
    assert info.evaluate("p => p.scrollWidth <= p.clientWidth + 1")
    get("#manage-room").tap()

    # Change rooms from the desktop sidebar while the previous room's
    # authorized response is in flight. Even its editor must stay in scope.
    page.set_viewport_size({"width": 1280, "height": 820})
    gate = page.evaluate_handle("""() => {
        const original = window.fetch, gate = {};
        const release = new Promise(resolve => { gate.release = resolve; });
        window.fetch = async (...args) => {
            if (args[0] !== '/api/admin_access' || !JSON.parse(args[1].body).room_id) return original(...args);
            window.fetch = original;
            const response = await original(...args);
            gate.ready = true;
            await release;
            return response;
        };
        return gate;
    }""")
    get("#manage-room").click()
    page.wait_for_function("g => g.ready", arg=gate)
    sidebar_tap(page, get(".room-link").filter(has_text="書庫"))
    expect(info).to_be_hidden()
    expect(get("#seats")).to_be_empty()
    get("#peek-mobile").click()
    get("#manage-room").click()
    get("#seat-edit").click()
    expect(get("#context-name")).to_have_text("書庫")
    expect(get(".seat-person")).to_have_count(1)
    gate.evaluate("async g => { g.release(); await new Promise(requestAnimationFrame); }")
    expect(get(".seat-person")).to_contain_text("@rain")
    expect(get(".seat-person")).to_contain_text("閲覧と投稿")
    assert len(writes) == 3 and not errors, errors


if __name__ == "__main__":
    run(exercise, "room editor")
