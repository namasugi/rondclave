#!/usr/bin/env python3
"""Main UI locale resolution, immediate override, and UI-only translation."""
import json

from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import sidebar_tap


def exercise(page, session):
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.add_init_script("""(() => {
      const raw = localStorage.getItem('test.languages');
      if (raw) {
        const [languages, language] = JSON.parse(raw);
        Object.defineProperty(navigator, 'languages', {value:languages});
        Object.defineProperty(navigator, 'language', {value:language});
      }
    })()""")
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator

    def device(tags, primary, expected):
        page.evaluate("v => localStorage.setItem('test.languages', v)", json.dumps([tags, primary]))
        page.reload(wait_until="networkidle")
        expect(get("html")).to_have_attribute("lang", expected)
        expect(get("#passkey-login")).to_be_visible()

    device(["ko-KR", "de-DE"], "ko-KR", "en")
    expect(get("#passkey-login")).to_have_text("Sign in with a passkey")
    device(["zh-TW"], "zh-TW", "zh-Hant")
    expect(get("#passkey-login")).to_have_text("使用通行密鑰登入")
    device(["zh-Hans-HK"], "zh-TW", "zh-Hans")  # Explicit script wins over region.
    expect(get("#passkey-login")).to_have_text("用通行密钥登录")
    device([], "pt", "pt-BR")
    expect(get("#passkey-login")).to_have_text("Entrar com chave de acesso")
    device(["de", "es-MX", "en"], "de", "es")
    device([], None, "en")
    assert page.evaluate("() => localStorage.getItem('rondclave.locale.v1')") is None

    room = e2e.post("chat_create_room", {"name": "<紙の地図>", "client_room_id": "localized-title"})
    e2e.post("chat_send", {"room_id": room["id"], "body": "そのまま", "client_msg_id": "localized-body"})
    page.context.add_cookies([session])
    page.reload(wait_until="networkidle")
    sidebar_tap(page, get(".room-link").filter(has_text="<紙の地図>"))
    expect(get("#title")).to_have_text("<紙の地図>")
    expect(get("#attach")).to_have_accessible_name("Attach up to 4 original files, 20 MiB total")
    expect(get("#messages .more")).to_have_accessible_name("Message #1: reply, quote, react or delete")
    expect(get("#rooms .room-link")).to_have_attribute("title", "Private · <紙の地図>")
    get("#body").fill("draft stays unchanged")
    get("#body").blur()
    sidebar_tap(page, "#sidebar-manage")
    expect(get("#settings-title")).to_have_text("Settings")
    select = get("label[for='app-language']").get_by_role("combobox")
    expect(select).to_have_accessible_name("Language")
    select.tap()
    options = page.get_by_role("listbox")
    expect(options.get_by_role("option")).to_have_count(7)
    expect(options.get_by_role("option", name="한국어")).to_have_count(0)
    options.get_by_role("option", name="日本語").tap()
    expect(get("html")).to_have_attribute("lang", "ja")
    expect(get("#settings-title")).to_have_text("設定")
    expect(get("#management")).to_be_visible()
    assert page.evaluate("() => localStorage.getItem('rondclave.locale.v1')") == "ja"
    get("#close-manage").tap()
    if get("#room-drawer").is_visible():
        get("#drawer-fold").tap()
    expect(get("#title")).to_have_text("<紙の地図>")
    expect(get("#messages .bubble")).to_have_text("そのまま")
    expect(get("#body")).to_have_value("draft stays unchanged")
    expect(get("#attach")).to_have_accessible_name("ファイルを添付（原本のまま合計20 MiBまで、最大4個）")
    expect(get("#messages .more")).to_have_accessible_name("メッセージ #1 の操作（返信・引用・リアクション・削除）")
    expect(get("#rooms .room-link")).to_have_attribute("title", "プライベート・<紙の地図>")
    page.reload(wait_until="networkidle")
    expect(get("html")).to_have_attribute("lang", "ja")
    sidebar_tap(page, "#sidebar-manage")
    select.tap()
    options.get_by_role("option", name="端末に合わせる").tap()
    expect(get("html")).to_have_attribute("lang", "en")
    expect(get("#settings-title")).to_have_text("Settings")
    assert page.evaluate("() => localStorage.getItem('rondclave.locale.v1')") is None
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "locale selection")
