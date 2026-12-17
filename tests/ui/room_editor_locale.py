#!/usr/bin/env python3
"""An active room editor follows a language change without losing the edit."""

from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import sidebar_tap


def exercise(page, session):
    errors, writes = [], []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.on("request", lambda r: writes.append(r.post_data_json) if r.url.endswith("/api/admin_grant") else None)
    room = e2e.post("chat_create_room", {"name": "<静かな部屋>", "client_room_id": "locale-room"})["id"]
    e2e.post("admin_add", {"id": "qa-member", "display_name": "<杏>"})
    e2e.post("admin_grant", {"room_id": room, "id": "qa-member", "permission": "read"})
    for n in range(7):
        e2e.post("admin_add", {"id": f"candidate-{n}", "display_name": f"招待候補{n}"})
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    # Playwright's second tab represents another window selecting a locale in
    # Settings. This invokes the browser's real storage event in the first tab.
    other = page.context.new_page()
    other.goto(e2e.origin + "/ui", wait_until="domcontentloaded")
    get = page.locator

    def language(tag):
        other.evaluate("tag => localStorage.setItem('rondclave.locale.v1', tag)", tag)
        expect(get("html")).to_have_attribute("lang", tag)

    language("en")
    sidebar_tap(page, get(".room-link").filter(has_text="<静かな部屋>"))
    get("#body").fill("まだ下書き")
    get("#peek-mobile").tap()
    room_name = get("#context-name")
    expect(room_name).to_have_text("<静かな部屋>")
    roster_member = get("#room-participants li").filter(has_text="@qa-member")
    roster_member.locator(".seat-permission").tap()
    form = roster_member.locator(".seat-choices")
    radio = form.locator('input[value="write"]')
    expect(form.get_by_label("Read only")).to_be_checked()
    radio.check()
    radio.focus()
    radio_node = radio.element_handle()
    expect(form.get_by_role("button", name="Save")).to_be_enabled()
    language("es")
    expect(form.get_by_label("Leer y publicar")).to_be_checked()
    expect(form.get_by_role("button", name="Guardar")).to_be_enabled()
    expect(radio).to_be_focused()
    assert radio_node.evaluate("x => x.isConnected")
    expect(form).to_have_accessible_name("Permisos de <杏> (@qa-member)")
    expect(room_name).to_have_text("<静かな部屋>")
    expect(roster_member.locator("strong")).to_have_text("<杏>")
    assert not writes
    page.keyboard.press("Escape")

    get("#room-invite").tap()
    search = get("#seat-search")
    search.fill("not-a-candidate")
    expect(get("#seat-feedback")).to_have_text("No hay coincidencias.")
    language("ja")
    expect(get("#seat-feedback")).to_have_text("一致する候補はありません。")
    expect(search).to_be_focused()
    expect(search).to_have_value("not-a-candidate")
    search.fill("@candidate-1")
    get("#seats li").locator(".seat-pick").tap()
    invite = get("#seats .seat-choices")
    expect(invite.get_by_role("button", name="招待する")).to_be_enabled()
    language("en")
    expect(invite.get_by_role("button", name="Invite")).to_be_enabled()
    expect(invite.get_by_label("Read only")).to_be_checked()
    expect(get("#seats li")).to_contain_text("招待候補1")
    expect(search).to_have_value("@candidate-1")
    assert not writes
    get("#close-info").tap()
    expect(get("#body")).to_have_value("まだ下書き")
    sidebar_tap(page, "#sidebar-manage")
    get("#edit-profile").tap()
    handle = get("#profile-handle")
    handle.fill("not a handle")
    expect(get("#profile-error")).to_have_text("Check the format of your user ID.")
    language("pt-BR")
    expect(get("#profile-error")).to_have_text("Confira o formato do seu ID de usuário.")
    expect(handle).to_be_focused()
    expect(handle).to_have_value("not a handle")
    expect(get("#profile-save")).to_be_disabled()
    get("#profile-cancel").tap()

    language("en")
    get("#manage-people").tap()
    room_choice = get("label:has(> #grant-room)").get_by_role("combobox")
    room_choice.tap()
    page.get_by_role("option").filter(has_text="<静かな部屋>").tap()
    person_choice = get("label:has(> #grant-person)").get_by_role("combobox")
    person_choice.tap()
    page.get_by_role("option").filter(has_text="<杏>").tap()
    expect(get("#grant-info")).to_have_text("Override: Read only")
    grant = get("label:has(> #grant-permission)").get_by_role("combobox")
    grant.tap()
    page.get_by_role("option", name="Read and post").tap()
    expect(get("#save-grant")).to_be_enabled()
    grant.tap()
    page.keyboard.press("ArrowUp")
    active_option = grant.get_attribute("aria-activedescendant")
    assert active_option
    language("es")
    expect(get("#grant-info")).to_have_text("Permiso específico: Solo lectura")
    expect(grant).to_be_focused()
    expect(grant).to_have_attribute("aria-activedescendant", active_option)
    expect(get("#" + active_option)).to_have_text("Solo lectura")
    expect(get("#grant-room option").first).to_have_text("Elegir sala")
    expect(get("#grant-person option").first).to_have_text("Elegir participante")
    expect(get("#grant-room")).to_have_value(room)
    expect(get("#grant-person")).to_have_value("qa-member")
    expect(get("#grant-permission")).to_have_value("write")
    expect(get("#save-grant")).to_be_enabled()
    assert not writes
    assert not errors, errors
    other.close()


if __name__ == "__main__":
    run(exercise, "room editor locale")
