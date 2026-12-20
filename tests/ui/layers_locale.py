#!/usr/bin/env python3
"""Verify Solid-owned native sheets localize without remounting forms."""

import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


LOCALES = ("en", "ja", "zh-Hans", "zh-Hant", "es", "pt-BR")
TABLE_COPY = {
    "en": ("Tables", "New table", "Table name", "Private table", "Open table"),
    "ja": ("テーブル一覧", "新しいテーブル", "テーブル名", "非公開テーブル", "オープンテーブル"),
    "zh-Hans": ("圆桌列表", "新建圆桌", "圆桌名称", "私密圆桌", "开放圆桌"),
    "zh-Hant": ("圓桌清單", "新增圓桌", "圓桌名稱", "私人圓桌", "開放圓桌"),
    "es": ("Mesas", "Nueva mesa", "Nombre de la mesa", "Mesa privada", "Mesa abierta"),
    "pt-BR": ("Mesas", "Nova mesa", "Nome da mesa", "Mesa privada", "Mesa aberta"),
}


def exercise(page, session):
    problems, writes = [], []
    page.on("pageerror", lambda ex: problems.append(str(ex)))
    page.on("request", lambda request: writes.append(request.url)
            if request.url.endswith(("/admin_approve", "/admin_cancel_invite", "/chat_set_avatar")) else None)
    get = page.locator
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")

    def language(locale):
        # Same event as changing the language in another tab. No reload or
        # focus change is necessary to apply it to an already-open sheet.
        page.evaluate("""locale => window.dispatchEvent(new StorageEvent('storage', {
          key: 'rondclave.locale.v1', newValue: locale
        }))""", locale)
        expect(get("html")).to_have_attribute("lang", locale)

    def t(key):
        return page.evaluate("key => RondclaveUi.t(key)", key)

    sidebar_tap(page, "#add-room")
    expect(get("#create-title")).to_be_focused()
    expect(get("#create-grip #cancel-room")).to_be_visible()
    expect(get("#room-name")).to_have_attribute("rows", "1")
    for selector in ("#create", "#room-name", "#topic"):
        expect(get(selector)).to_have_attribute("autocomplete", "off")
    page.keyboard.press("Tab")
    expect(get("#room-name")).to_be_focused()
    get("#room-name").fill("そのまま\n· 保持")
    expect(get("#room-name")).to_have_value("そのまま · 保持")
    # Count native submissions without actually creating a room.
    get("#create").evaluate("""form => {
        window.submits = 0;
        form.addEventListener('submit', event => {
            event.preventDefault();
            event.stopImmediatePropagation();
            window.submits++;
        }, true);
    }""")
    get("#room-name").dispatch_event("keydown", {"key": "Enter", "isComposing": True})
    assert page.evaluate("window.submits") == 0
    get("#room-name").press("Enter")
    assert page.evaluate("window.submits") == 1
    get("#room-visibility").select_option("open")
    create_labels = set()
    for locale in LOCALES:
        language(locale)
        list_name, create_title, table_name, private, opened = TABLE_COPY[locale]
        expect(get("#rooms")).to_have_attribute("aria-label", list_name)
        expect(get("#create-title")).to_have_text(create_title)
        expect(get("#submit-room")).to_have_text(t("common.create"))
        assert get("#create").evaluate("""form => {
            const rect = id => form.querySelector(id).getBoundingClientRect();
            const x = rect('#cancel-room'), title = rect('#create-title');
            return x.left >= title.right && Math.abs(x.top+x.height/2-title.top-title.height/2)<1 &&
                rect('#submit-room').width >= rect('#room-name').width - 1;
        }""")
        expect(get("#room-name")).to_have_accessible_name(table_name)
        expect(get('#room-visibility option[value="private"]')).to_have_text(private)
        expect(get('#room-visibility option[value="open"]')).to_have_text(opened)
        expect(get("#room-hint")).to_have_text(t("room.openHint"))
        expect(get("#room-name")).to_have_value("そのまま · 保持")
        expect(get("#room-visibility")).to_have_value("open")
        create_labels.add(t("room.createTitle"))
    assert len(create_labels) >= 5, create_labels
    get("#cancel-room").tap()

    expiry = 1900000000
    rows = [{"id": "code", "method": "code", "permission": "read", "status": "pending",
             "display_name": "予約", "expires": expiry},
            {"id": "linked", "method": "sso", "permission": "write", "status": "pending",
             "display_name": "Link test", "expires": expiry,
             "sso": {"provider": "demo", "provider_label": "Identity Test",
                     "email": "user@example.invalid", "email_verified": False}}]
    page.route("**/api/admin_access", lambda route: route.fulfill(json={"invites": rows}))
    sidebar_tap(page, "#bell")
    number = get(".approval-number")
    expect(number).to_be_visible()
    number.fill("001234")
    page.evaluate("""() => { window.originalCode = document.querySelector('.approval-number') }""")
    notice_labels = set()
    for locale in LOCALES:
        language(locale)
        expect(page.get_by_role("dialog", name=t("notice.title"), exact=True)).to_be_visible()
        expect(get("#refresh-inbox")).to_have_attribute("aria-label", t("notice.refresh"))
        expect(number).to_have_value("001234")
        expect(number).to_have_attribute("placeholder", t("notice.sixDigits"))
        expect(get(".sso-email")).to_have_text("user@example.invalid")
        expect(get(".sso-provider-name")).to_have_text("Identity Test")
        expect(get(".sso-verification .danger")).to_have_text(t("notice.emailUnverified"))
        notice_labels.add(t("notice.title"))
    assert len(notice_labels) >= 5, notice_labels
    rows[1]["sso"]["provider_label"] = "Renamed provider"
    get("#refresh-inbox").tap()
    expect(get(".sso-provider-name")).to_have_text("Renamed provider")
    expect(get(".approval-number")).to_have_value("001234")
    assert page.evaluate("window.originalCode === document.querySelector('.approval-number')")
    get("#close-inbox").tap()
    expect(get("#notifications")).to_be_hidden()
    assert page.evaluate("!window.originalCode.isConnected && window.originalCode.value === ''")
    expect(get(".sso-email")).to_have_count(0)

    sidebar_tap(page, "#sidebar-manage")
    get("#avatar-pick").tap()
    for locale in LOCALES:
        language(locale)
        expect(page.get_by_role("dialog", name=t("profile.avatarMenu"), exact=True)).to_be_visible()
        expect(get("#avatar-use-photo")).to_have_text(t("common.choosePhotos"))
        expect(get("#avatar-use-camera")).to_have_text(t("common.camera"))
    get("#avatar-use-photo").press("Escape")
    expect(get("#avatar-menu")).to_be_hidden()
    expect(get("#management")).to_be_visible()
    assert not writes and not problems, (writes, problems)


if __name__ == "__main__":
    run(exercise, "six-language layer state and request scrubbing")
