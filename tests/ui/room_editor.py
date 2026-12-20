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
    tokens = {person: e2e.post("admin_add", {"id": person, "display_name": name})["token"]
              for person, name in (("soda", "ソーダ"), ("fern", "シダ"), ("rain", "あめ"), ("old", "無効なAI"))}
    e2e.post("admin_revoke", {"id": "old"})
    for n in range(6):
        e2e.post("admin_add", {"id": f"other-{n}", "display_name": f"招待候補 {n}"})
    for person in ("soda", "fern"):
        e2e.post("admin_grant", {"room_id": room, "id": person, "permission": "read"})
    e2e.post("admin_grant", {"room_id": other, "id": "rain", "permission": "write"})
    e2e.post("chat_send", {"room_id": room, "body": "次はどれにしましょう？", "client_msg_id": "start"})
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    sidebar_tap(page, get(".room-link").filter(has_text="朝の読書会"))
    get("#peek-mobile").tap()
    info = get("#room-info")
    roster = get("#room-participants")
    invite = get("#room-invite")
    form = get(".seat-choices")
    expect(get("#context-name")).to_have_text("朝の読書会")
    expect(get("#participant-count")).to_have_text("1人・AI 2体")
    expect(get("#info-header").get_by_role("button")).to_have_count(1)
    expect(roster.locator('[data-role="owner"] button')).to_have_count(0)
    expect(roster.locator(".seat-permission")).to_have_count(2)
    expect(roster).not_to_contain_text("あめ")
    expect(invite).to_be_visible()
    with page.expect_response(lambda r: r.url.endswith("/admin_access") and
                              "room_id" in r.request.post_data_json) as result:
        invite.tap()
    assert result.value.request.post_data_json == {"room_id": room, "include_muse_invite": True}
    data = result.value.json()
    assert set(data) == {"room_id", "seats"} and data["room_id"] == room
    assert all(set(s) == {"id", "handle", "display_name", "role", "permission"} for s in data["seats"])
    expect(get("#management")).to_be_hidden()
    expect(info).not_to_contain_text("書庫")
    expect(invite).to_have_attribute("aria-expanded", "true")
    expect(roster).to_be_visible()
    expect(get("#seats")).not_to_contain_text("無効なAI")
    expect(get("#seats")).not_to_contain_text("ソーダ")
    search = get("#seat-search")
    expect(search).to_be_visible()
    expect(search).not_to_be_focused()
    search.fill("未登録の名前")
    expect(get("#seat-feedback")).to_have_text("一致する候補はありません。")
    search.fill("@rain")
    expect(get("#seats li")).to_have_count(1)
    get("#seats li").filter(has_text="@rain").locator(".seat-pick").tap()
    expect(form.get_by_label("閲覧のみ")).to_be_checked()
    expect(form.locator(".seat-footer p")).to_have_text("招待後の投稿だけが見えます。")
    assert not writes
    form.get_by_role("button", name="招待する").tap()
    expect(get("#participant-change")).to_contain_text("招待しました")
    expect(get("#room-invitation")).to_be_hidden()
    expect(search).to_have_value("")
    rain = roster.locator("li").filter(has_text="@rain")
    action = rain.get_by_role("button", name="権限：あめ (@rain)")
    expect(action).to_be_focused()

    action.tap()
    expect(rain.locator(".seat-choices .primary")).to_be_disabled()
    rain.get_by_label("閲覧と投稿").check()
    rain.get_by_role("button", name="保存", exact=True).tap()
    expect(get("#participant-change")).to_contain_text("変更しました")
    action.tap()
    expect(rain.get_by_label("閲覧と投稿")).to_be_checked()
    rain.get_by_role("button", name="このテーブルから外す").tap()
    expect(get("#participant-change")).to_contain_text("このテーブルから外しました")
    expect(rain).to_have_count(0)
    expect(invite).to_be_focused()
    assert [q["permission"] for op, q in writes] == ["read", "write", "none"]
    assert [q["expected_permission"] for op, q in writes] == ["none", "read", "write"]
    assert all(op == "admin_grant" and q["room_id"] == room and q["id"] == "rain" for op, q in writes)
    assert len(prompts) == 3 and all("朝の読書会" in p and "@rain" in p for p in prompts)
    assert "rain" in {p["id"] for p in e2e.post("chat_participants", {"room_id": other})}

    # A changed permission is never overwritten from an earlier disclosure.
    fern = roster.locator("li").filter(has_text="@fern")
    fern.locator(".seat-permission").click()
    expect(fern.get_by_label("閲覧のみ")).to_be_checked()
    choice = fern.get_by_label("閲覧と投稿")
    choice.check()
    choice.focus()
    # A fresh authorized roster updates just the labels; the open native
    # disclosure keeps its draft and keyboard focus, even while names change.
    renamed = "<em>新しいシダ</em>"
    e2e.post("chat_set_name", {"display_name": renamed, "epoch": 0}, agent=tokens["fern"])
    expect(fern.locator("strong")).to_have_text(renamed)
    expect(fern.locator(".seat-permission")).to_have_accessible_name(f"権限：{renamed} (@fern)")
    expect(fern.locator(".seat-permission")).to_have_attribute("aria-expanded", "true")
    expect(fern.locator("em")).to_have_count(0)
    expect(choice).to_be_checked()
    expect(choice).to_be_focused()
    e2e.post("admin_grant", {"room_id": room, "id": "fern", "permission": "write"})
    fern.get_by_role("button", name="保存", exact=True).click()
    expect(get("#participant-change")).to_contain_text("権限が更新されています")
    assert writes[-1] == ("admin_grant", {"room_id": room, "id": "fern", "permission": "write",
                                        "expected_permission": "read"})

    page.set_viewport_size({"width": 320, "height": 568})
    page.emulate_media(color_scheme="dark", reduced_motion="reduce")
    fern.locator(".seat-permission").tap()
    expect(fern.get_by_label("閲覧と投稿")).to_be_checked()
    assert info.evaluate("p => p.scrollWidth <= p.clientWidth + 1")
    assert fern.locator(".seat-disclosure").evaluate("p => p.getAnimations().length === 0")
    page.keyboard.press("Escape")
    expect(form).to_have_count(0)
    expect(fern.locator(".seat-permission")).to_be_focused()
    expect(info).to_be_visible()

    # A failed fresh read leaves the roster visible, with retry by that row.
    page.route("**/api/admin_access", lambda route: route.abort(), times=1)
    fern.locator(".seat-permission").tap()
    expect(fern.locator(".seat-status")).to_contain_text("取得できません")
    expect(roster).to_be_visible()
    fern.get_by_role("button", name="再試行").tap()
    expect(fern.get_by_label("閲覧と投稿")).to_be_checked()
    page.keyboard.press("Escape")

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
    invite.click()
    page.wait_for_function("g => g.ready", arg=gate)
    sidebar_tap(page, get(".room-link").filter(has_text="書庫"))
    expect(info).to_be_hidden()
    expect(get("#seats")).to_be_empty()
    get("#peek-mobile").click()
    expect(get("#context-name")).to_have_text("書庫")
    expect(roster.locator(".seat-permission")).to_have_count(1)
    rain.locator(".seat-permission").click()
    expect(rain.get_by_label("閲覧と投稿")).to_be_checked()
    gate.evaluate("async g => { g.release(); await new Promise(requestAnimationFrame); }")
    expect(get("#room-invitation")).to_be_hidden()
    expect(get("#seats")).to_be_empty()
    expect(rain.get_by_label("閲覧と投稿")).to_be_checked()
    assert len(writes) == 4 and not errors, errors


if __name__ == "__main__":
    run(exercise, "room editor")
