#!/usr/bin/env python3
"""Shared sidebar, room boards, and mobile search controls on the disposable hub."""

import os
from pathlib import Path

from playwright.sync_api import expect

from chat_features import e2e, run
from ui.passkey_fixture import close_sidebar, open_sidebar, sidebar_tap


def exercise(page, session):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.set_default_timeout(7500)
    get = page.locator
    drawer, sidebar = get("#room-drawer"), get("#sidebar")
    scroller = sidebar.locator(".sidebar-body")
    chosen = get(".room-link").filter(has_text="編集室")
    field, tray = get("#filter"), get("#sidebar-search")
    controls = get("#sidebar-tools > button")

    names = ("編集室", "書きかけの手帖", "窓辺", "土曜日のスケッチ",
             "メモ", "発売日の相談", "小さな円卓", "出張のしおり",
             "読書会", "受け取り", "参考文献一覧", "別館",
             "作業が重ならないように申し合わせたいこと")
    for i, name in enumerate(names):
        room = e2e.post("chat_create_room", {
            "name": name, "visibility": "private" if i % 3 == 1 else "open",
            "client_room_id": f"board-{i}"})["id"]
        if not i:
            e2e.post("chat_send", {"room_id": room, "body": "来月の表紙。", "client_msg_id": "cover"})

    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    expect(sidebar).to_be_visible()
    expect(get("#welcome h1")).to_have_accessible_name("Rondclave")
    sidebar_tap(page, chosen)
    expect(get("#title")).to_have_text("編集室")

    def rect_fits(rect, width, height, top=0):
        return bool(rect and rect["x"] >= -1 and rect["x"] + rect["width"] <= width + 1
                    and rect["y"] >= top - 1 and rect["y"] + rect["height"] <= height + 1)

    def fits(node, width, height, top=0):
        rect = node.bounding_box()
        assert rect_fits(rect, width, height, top), rect

    def wait_fits(node, width, height, top=0):
        handle = node.element_handle()
        try:
            page.wait_for_function(
                """([el, width, height, top]) => {
                  const r = el.getBoundingClientRect();
                  return r.width > 0 && r.height > 0
                    && r.x >= -1 && r.x + r.width <= width + 1
                    && r.y >= top - 1 && r.y + r.height <= height + 1;
                }""",
                arg=[handle, width, height, top],
            )
        finally:
            handle.dispose()
        fits(node, width, height, top)

    def finish_motion(node):
        # Search expansion is rAF-driven while [data-search-motion] disables CSS transitions.
        expect(get("#sidebar-tools[data-search-motion]")).to_have_count(0)
        node.evaluate("""async el => {
          await Promise.allSettled(el.getAnimations().map(a => a.finished));
          await new Promise(requestAnimationFrame);
        }""")

    for theme, width, height, motion in (
        ("light", 390, 844, "no-preference"), ("dark", 320, 568, "reduce"),
    ):
        page.set_viewport_size({"width": width, "height": height})
        page.emulate_media(color_scheme=theme, reduced_motion=motion)
        expect(get("html")).to_have_attribute("data-theme", theme)
        open_sidebar(page)
        assert sidebar.bounding_box()["width"] == width
        assert get("#split > #sidebar").count() == 0
        expect(get("#drawer-fold")).to_have_accessible_name("サイドバーを閉じる")
        expect(controls).to_have_count(3)
        for i, label in enumerate(("検索", "設定", "テーブルを作成")):
            button = controls.nth(i)
            expect(button).to_have_accessible_name(label)
            assert not button.inner_text().strip()
            size = button.bounding_box()
            assert size["width"] >= 44 and size["height"] >= 44, size
        expect(field).to_be_hidden()
        expect(tray).to_have_js_property("inert", True)
        expect(get("#sidebar #identity")).to_have_count(0)
        expect(chosen).to_have_attribute("aria-current", "page")
        chosen.scroll_into_view_if_needed()
        expect(chosen.locator(".selected-stroke")).to_be_visible()
        fits(chosen, width, height)
        dock = get("#sidebar-tools").bounding_box()
        scroller.evaluate("el => { el.scrollTop = el.scrollHeight; }")
        assert scroller.evaluate("el => el.scrollTop") > 0
        assert get("#sidebar-tools").bounding_box() == dock
        assert scroller.evaluate("el => el.scrollWidth === el.clientWidth")
        scroller.evaluate("el => { el.scrollTop = 0; }")
        if folder := os.environ.get("RCLV_BOARD_SCREENSHOTS"):
            Path(folder).mkdir(parents=True, exist_ok=True)
            page.screenshot(path=Path(folder) / f"{width}-{theme}.png")
        buttons = [control.bounding_box() for control in controls.all()]
        controls.first.tap()
        expect(field).to_be_focused()
        expect(controls.first).to_have_attribute("aria-expanded", "true")
        expect(controls.first).to_have_accessible_name("検索を閉じる")
        if motion == "reduce":
            assert get("#sidebar-tools").evaluate("el => !el.getAnimations({subtree:true}).length")
        finish_motion(get("#sidebar-tools"))
        finish_motion(tray)
        expect(field).to_be_visible()
        expanded, box = get("#sidebar-tools").bounding_box(), field.bounding_box()
        left, manage, add = [control.bounding_box() for control in controls.all()]
        assert expanded["height"] == dock["height"] and expanded["y"] == dock["y"]
        assert expanded["width"] >= width - 30 and expanded["width"] > dock["width"]
        assert left["x"] < buttons[0]["x"] and manage["x"] > buttons[1]["x"] and add["x"] > buttons[2]["x"]
        assert left["x"] + left["width"] <= box["x"] < box["x"] + box["width"] <= manage["x"]
        assert box["width"] >= 110 and box["height"] >= 44 and box["y"] == add["y"], box
        assert get("#sidebar-tools").evaluate("el => el.scrollWidth <= el.clientWidth")
        if folder:
            page.screenshot(path=Path(folder) / f"{width}-{theme}-search.png")
        # This is keyboard viewport geometry, not a device/IME simulation.
        page.evaluate("""() => {
          Object.defineProperties(visualViewport, {
            height:{value:295, configurable:true}, offsetTop:{value:53, configurable:true},
            scale:{value:1, configurable:true}
          });
          visualViewport.dispatchEvent(new Event('resize'));
        }""")
        expect(get("html")).to_have_attribute("data-typing", "")
        wait_fits(field, width, 348, 53)
        wait_fits(get("#sidebar-tools"), width, 348, 53)
        assert scroller.bounding_box()["height"] > 0
        page.evaluate("""() => {
          for (const k of ['height', 'offsetTop', 'scale']) delete visualViewport[k];
          visualViewport.dispatchEvent(new Event('resize'));
        }""")
        expect(get("html[data-typing]")).to_have_count(0)
        page.keyboard.press("Escape")
        expect(drawer).to_be_visible()
        expect(field).to_be_hidden()
        expect(controls.first).to_be_focused()
        finish_motion(get("#sidebar-tools"))
        assert get("#sidebar-tools").bounding_box() == dock
        page.keyboard.press("Escape")
        expect(drawer).to_be_hidden()
        expect(get("#open-drawer")).to_be_focused()
        expect(get("#title")).to_have_text("編集室")

    page.set_viewport_size({"width": 1280, "height": 780})
    expect(get("#split > #sidebar")).to_be_visible()
    expect(get("#drawer-fold")).to_be_hidden()
    page.keyboard.press("Control+k")
    expect(field).to_be_focused()
    finish_motion(get("#sidebar-tools"))
    assert field.bounding_box()["width"] >= 44
    page.keyboard.press("Escape")
    expect(field).to_be_hidden()
    fits(get("#sidebar-tools"), 1280, 780)
    sidebar_tap(page, "#sidebar-manage")
    expect(get("#settings-title")).to_have_text("設定")
    expect(get("#settings #identity-role")).to_have_text("オーナー")
    expect(get("#settings #manage-people")).to_be_visible()
    if folder := os.environ.get("RCLV_BOARD_SCREENSHOTS"):
        page.screenshot(path=Path(folder) / "1280-dark-settings.png")
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "sidebar board")
