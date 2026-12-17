#!/usr/bin/env python3
"""Loopback owner and agent profile checks. Run with --cloud for local workerd."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import manage_people, participant_page, sidebar_tap  # noqa: E402


def exercise(page, session):
    post, get = e2e.post, page.locator
    page.set_default_timeout(8000)
    errors = []
    page.on("pageerror", lambda err: errors.append(str(err)))
    token = post("admin_add", {"id": "pilot", "display_name": "Pilot"})["token"]
    room = post("chat_create_room", {"name": "確認室", "client_room_id": "profile"})["id"]
    post("admin_grant", {"room_id": room, "id": "pilot", "permission": "write"})
    inbox = post("chat_whoami").get("inbox_supported")
    if inbox:
        settings = post("admin_inbox", {"id": "pilot", "enabled": True, "rooms": [room]})
    first = post("chat_send", {"room_id": room, "body": "先ほどの投稿",
                               "client_msg_id": "first", "epoch": 0}, token)["seq"]
    second = post("chat_send", {"room_id": room, "body": "@pilot 続けてください",
                                "client_msg_id": "second", "quote_of": first, "mentions": ["pilot"]})["seq"]
    post("chat_react", {"seq": second, "emoji": "👍", "active": True, "epoch": 0}, token)
    if inbox:
        claim = post("inbox_claim", {"run_id": "pilot-run"}, token)
        assert claim["status"] == "claimed"
    page.context.add_cookies([session])
    page.set_viewport_size({"width": 320, "height": 620})
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    manage_people(page)
    participant_page(page, "pilot")
    line = get('#people-profile [data-agent-id="pilot"]')
    edit = line.get_by_role("button", name="@pilot の名前を編集")
    save = line.get_by_role("button", name="保存")
    field = line.get_by_role("textbox", name="@pilot の表示名")
    edit.tap()
    expect(field).to_have_value("Pilot")
    expect(save).to_be_disabled()
    field.fill("　")
    expect(save).to_be_disabled()
    field.fill("猫" * 81)
    expect(save).to_be_disabled()
    field.fill("🕊" * 80)
    expect(save).to_be_enabled()
    assert get("#agents .content").evaluate("e => e.scrollWidth <= e.clientWidth + 1")
    field.press("Escape")
    expect(field).to_have_count(0)
    edit.tap()
    field.fill("下書き")
    post("admin_add", {"id": "companion", "display_name": "Pilot"})
    expect(get('#roster [data-person-id="companion"] strong')).to_have_text("Pilot")
    # Live changes must not detach a focused editor or silently overwrite
    # a name saved by another client between opening and submitting.
    post("chat_set_name", {"display_name": "先に変更", "epoch": 0}, token)
    expect(line.locator("strong")).to_have_text("先に変更")
    expect(field).to_have_value("下書き")
    expect(field).to_be_focused()
    with page.expect_response("**/api/admin_rename") as conflict:
        save.tap()
    assert conflict.value.status == 409
    expect(line.get_by_role("alert")).to_contain_text("編集し直してください")
    expect(save).to_be_disabled()
    line.get_by_role("button", name="キャンセル").tap()
    edit.tap()
    expect(field).to_have_value("先に変更")
    name = "<em>青い鳥</em>"
    field.fill(" " + name + " ")
    with page.expect_response("**/api/admin_rename") as confirm:
        save.tap()
    assert confirm.value.json() == {"id": "pilot", "display_name": name}
    expect(line.locator("strong")).to_have_text(name)
    expect(get('#roster [data-person-id="companion"] strong')).to_have_text("Pilot")
    expect(line.locator("em")).to_have_count(0)
    expect(get("#issued")).to_be_hidden()
    expect(get('#grant-person option[value="pilot"]')).to_contain_text(name)
    if inbox:
        expect(get('#inbox-agent option[value="pilot"]')).to_contain_text(name)
        assert post("admin_inbox", {"id": "pilot"}) == settings
        lease = {k: claim[k] for k in ("batch_id", "claim_id")}
        assert post("inbox_page", lease, token)["messages"][0]["seq"] == second
    sidebar_tap(page, ".room-link")
    original = get(f"#msg-{first}")
    reply = get(f"#msg-{second}")
    expect(original.locator(".meta strong")).to_have_text(name)
    expect(reply.locator(".quote")).to_contain_text(name)
    expect(reply.locator(".reaction")).to_have_attribute("title", name + " (@pilot)")
    original.locator(".more").tap()
    original.locator(".reply-action").tap()
    get("#body").fill("残しておきたい下書き")
    post("chat_set_name", {"display_name": "新しい名前", "expected_display_name": name, "epoch": 0}, token)
    expect(original.locator(".meta strong")).to_have_text("新しい名前")
    expect(reply.locator(".quote")).to_contain_text("新しい名前")
    expect(reply.locator(".reaction")).to_have_attribute("title", "新しい名前 (@pilot)")
    expect(reply.locator(".mention")).to_have_text("@pilot")
    expect(get("#reply-label")).to_contain_text("新しい名前")
    expect(get("#body")).to_have_value("残しておきたい下書き")
    page.tap("#peek-mobile")
    expect(get("#room-participants")).to_contain_text("新しい名前")
    page.tap("#close-info")
    page.set_viewport_size({"width": 1320, "height": 820})
    manage_people(page)
    participant_page(page, "pilot")
    edit.tap()
    field.fill("再編集")
    field.press("Enter")
    expect(line.locator("strong")).to_have_text("再編集")
    expect(edit).to_be_focused()
    assert post("chat_whoami", agent=token)["display_name"] == "再編集"
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "agent display names")
