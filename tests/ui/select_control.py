#!/usr/bin/env python3
"""Shared combobox UI for static, dynamic and form-owned native select values."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import close_sidebar, sidebar_tap  # noqa: E402


def exercise(page, session):
    get = page.locator
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.context.add_cookies([session])
    page.set_viewport_size({"width": 320, "height": 600})
    page.emulate_media(reduced_motion="reduce")
    room = e2e.post("chat_create_room", {"name": "選択メニュー", "client_room_id": "dropdown"})["id"]
    seq = e2e.post("chat_send", {"room_id": room, "body": "通知", "client_msg_id": "message"})["seq"]
    page.goto(e2e.origin + "/ui", wait_until="domcontentloaded")
    expect(get("#app")).to_be_visible()
    sidebar_tap(page, "#add-room")

    def combo(field):
        return get(field + " + [role=combobox]")

    def lists():
        return page.get_by_role("listbox")

    def fitted():
        lists().evaluate("""e => Promise.allSettled(e.getAnimations().map(m => m.finished))""")
        assert lists().evaluate("""e => {
            const a = e.getBoundingClientRect(), v = visualViewport;
            return a.left >= v.offsetLeft + 7 && a.right <= v.offsetLeft + v.width - 7 &&
                a.top >= v.offsetTop && a.bottom <= v.offsetTop + v.height &&
                a.height > 34 && e.scrollWidth <= e.clientWidth;
        }""")

    field = get("#room-visibility")
    picker = page.get_by_role("combobox", name="参加範囲")
    expect(picker).to_have_text("非公開テーブル")
    expect(field).to_have_css("pointer-events", "none")
    expect(field).to_have_attribute("aria-hidden", "true")
    # A direct label tap opens the same paper menu, not the native picker.
    get("#create label").filter(has=field).tap(position={"x": 12, "y": 8})
    expect(picker).to_be_focused()
    expect(picker).to_have_attribute("aria-expanded", "true")
    fitted()
    expect(lists().get_by_role("option", name="非公開テーブル")).to_have_attribute("aria-selected", "true")
    picker.press("ArrowDown")
    active = picker.get_attribute("aria-activedescendant")
    expect(get("#" + active)).to_have_text("オープンテーブル")
    picker.press("Escape")
    expect(lists()).to_have_count(0)
    expect(get("#create-dialog")).to_be_visible()
    expect(field).to_have_value("private")

    picker.press("Enter")
    fitted()
    lists().get_by_role("option", name="オープンテーブル").tap()
    expect(field).to_have_value("open")
    expect(get("#room-hint")).to_contain_text("Webには公開されません")
    expect(picker).to_be_focused()
    expect(lists()).to_have_count(0)
    # Backing-field writes are reflected even without manual event dispatch.
    field.evaluate("e => e.value = 'private'")
    expect(picker).to_have_text("非公開テーブル")
    field.evaluate("e => e.disabled = true")
    expect(picker).to_have_attribute("aria-disabled", "true")
    picker.dispatch_event("click")
    expect(lists()).to_have_count(0)
    field.evaluate("e => e.disabled = false")

    # A required same-form select keeps native validity, change notifications,
    # and FormData. Use additional options to exercise keyboard navigation.
    field.evaluate("""e => {
        e.name = 'scope';
        e.required = true;
        e.replaceChildren(new Option('Choose', '', true, true),
            new Option('Alpha', 'a'), new Option('Beta', 'b'), new Option('Bravo', 'bb'),
            new Option('Charlie', 'c'), new Option('Delta', 'd'));
        e.options[1].disabled = true;
        e.testEvents = [];
        ['input','change'].forEach(name => e.addEventListener(name, evt => e.testEvents.push(evt.type)));
    }""")
    expect(picker).to_have_attribute("aria-required", "true")
    expect(picker).to_have_text("Choose")
    assert not field.evaluate("e => e.reportValidity()")
    expect(picker).to_have_attribute("aria-invalid", "true")
    assert picker.get_attribute("aria-describedby")
    picker.press("Enter")
    assert lists().get_by_role("option", name="Alpha").get_attribute("aria-disabled") == "true"
    picker.press("ArrowDown")
    expect(get("#" + picker.get_attribute("aria-activedescendant"))).to_have_text("Beta")
    picker.press("b")
    active = picker.get_attribute("aria-activedescendant")
    expect(get("#" + active)).to_have_text("Bravo")
    picker.press("b")
    active = picker.get_attribute("aria-activedescendant")
    expect(get("#" + active)).to_have_text("Beta")
    picker.press("End")
    active = picker.get_attribute("aria-activedescendant")
    expect(get("#" + active)).to_have_text("Delta")
    picker.press("Enter")
    expect(picker).to_have_text("Delta")
    expect(picker).not_to_have_attribute("aria-invalid", "true")
    assert field.evaluate("e => new FormData(e.form).get(e.name)") == "d"
    assert field.evaluate("e => e.testEvents") == ["input", "change"]
    field.evaluate("e => e.form.reset()")
    expect(picker).to_have_text("Choose")
    get("#cancel-room").tap()
    expect(get("#create-dialog")).to_be_hidden()

    sidebar_tap(page, get(".room-link").filter(has_text="選択メニュー"))
    close_sidebar(page)
    expect(get("#title")).to_have_text("選択メニュー")
    entry = get(f"#msg-{seq}")
    entry.locator(".more").tap()
    entry.locator(".emoji-more").tap()
    category = page.get_by_role("combobox", name="絵文字の種類")
    expect(category).to_have_text("すべて")
    category.tap()
    fitted()
    assert lists().evaluate("e => e.scrollHeight > e.clientHeight")
    page.keyboard.press("End")
    page.keyboard.press("Enter")
    expect(get(".emoji-results .emoji").first).to_have_text("🏁")
    expect(get("#emoji-dialog")).to_be_visible()
    category.tap()
    assert lists().count() == 1
    page.keyboard.press("Escape")
    expect(get("#emoji-dialog")).to_be_visible()
    page.keyboard.press("Escape")
    expect(get("#emoji-dialog")).to_have_count(0)

    page.emulate_media(color_scheme="dark", reduced_motion="reduce")
    sidebar_tap(page, "#sidebar-manage")
    theme = combo("#theme")
    expect(theme).to_have_text("端末に合わせる")
    theme.tap()
    fitted()
    theme_bg = lists().evaluate("e => getComputedStyle(e).backgroundColor")
    assert theme_bg in ("rgb(35, 38, 40)", "rgb(32, 34, 36)"), theme_bg
    lists().get_by_role("option", name="ライト").tap()
    expect(get("html")).to_have_attribute("data-theme", "light")
    expect(theme).to_have_text("ライト")
    theme.tap()
    page.keyboard.press("Tab")
    expect(lists()).to_have_count(0)
    expect(get("#management")).to_be_visible()

    assert page.evaluate("""() => [...document.querySelectorAll('select')].every(s =>
        s.classList.contains('rclv-select-native') && s.nextElementSibling.getAttribute('role') === 'combobox')""")
    assert not errors, errors

    # A missing optional enhancer leaves the original field available rather than a dead control.
    def assert_native_fallback():
        expect(get("#sidebar")).to_be_visible()
        sidebar_tap(page, "#add-room")
        native = get("#room-visibility")
        expect(native).to_be_visible()
        expect(native).to_have_css("pointer-events", "auto")
        expect(get("#room-visibility + [role=combobox]")).to_have_count(0)
        native.select_option("open")
        expect(native).to_have_value("open")
        expect(get("#room-hint")).to_contain_text("Webには公開されません")

    app_pattern = e2e.origin + "/app.js"
    intercepted = []

    def disable_enhancer(route):
        response = route.fetch()
        assert response.status == 200, response.status
        body = response.text()
        call = "wasm_bindgen.enhanceSelects();"
        assert body.count(call) == 1, body.count(call)
        intercepted.append(route.request.url)
        headers = {
            k: v
            for k, v in response.headers.items()
            if k.lower() not in ("content-length", "content-encoding", "etag", "cache-control")
        }
        headers["cache-control"] = "no-store"
        route.fulfill(
            response=response,
            body=body.replace(call, "", 1).encode("utf-8"),
            headers=headers,
        )

    page.route(app_pattern, disable_enhancer)
    try:
        page.reload(wait_until="domcontentloaded")
        assert_native_fallback()
        assert intercepted == [app_pattern], intercepted
        assert not errors, errors
    finally:
        page.unroute(app_pattern)

    css_pattern = "**/select.css"
    page.route(css_pattern, lambda route: route.abort())
    try:
        page.reload(wait_until="domcontentloaded")
        assert_native_fallback()
    finally:
        page.unroute(css_pattern)


if __name__ == "__main__":
    run(exercise, "shared select controls")
