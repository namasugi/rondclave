#!/usr/bin/env python3
"""Opt-in layout report, with no transcript or request data."""
import json
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import sidebar_tap  # noqa: E402


def exercise(page, session):
    room = e2e.post("chat_create_room",
                    {"name": "Private title not in report", "client_room_id": "layout-report"})["id"]
    e2e.post("chat_send", {"room_id": room, "body": "Private text not in report", "client_msg_id": "layout"})
    page.add_init_script("""(() => {
      Object.defineProperty(navigator,'standalone',{value:true});
      Object.defineProperty(navigator,'clipboard',{value:{writeText: async text => {
        if (window.copyDenied) throw new Error('clipboard');
        window.layoutText=text;
      }}});
    })()""")
    page.emulate_media(reduced_motion="reduce")
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui")
    page.locator("#welcome").wait_for()
    sidebar_tap(page, "[data-open=settings]")
    btn = page.locator("#copy-layout-check")
    btn.tap()
    expect(page.locator("#layout-check-result")).to_have_text("コピーしました")
    assert page.evaluate("JSON.parse(window.layoutText.slice(20)).composer") is None
    page.locator("#close-manage").tap()
    sidebar_tap(page, ".room-link")
    page.locator("#room").wait_for()
    page.evaluate("document.documentElement.style.setProperty('--bottom','34px')")
    page.locator("#body").fill("unsent secret")
    page.locator("#body").blur()
    sidebar_tap(page, "[data-open=settings]")
    btn.tap()
    expect(page.locator("#layout-check-result")).to_have_text("コピーしました")
    raw = page.evaluate("layoutText")
    prefix = "Rondclave layout v1 "
    assert raw.startswith(prefix)
    report = json.loads(raw[len(prefix):])
    assert set(report) == {"build", "launch", "screen", "dpr", "inner", "client", "visual", "safe",
                           "fixed", "app", "scrollY", "typing", "composer"}
    assert isinstance(report["build"], str) and len(report["build"]) == 12
    assert report["launch"] == "home" and report["fixed"] == 780 and report["app"] == [0, 780], report
    assert report["composer"] == [34, 34, 34] and not report["typing"], report
    assert all(x not in raw for x in (
        room, "Private", "unsent secret", e2e.origin, session["value"]))
    page.evaluate("window.copyDenied=true")
    btn.tap()
    expect(page.locator("#layout-check-text")).to_have_text(raw)
    page.locator("#close-manage").tap()
    expect(page.locator("#layout-check-text")).to_be_hidden()
    expect(page.locator("#layout-check-text")).to_be_empty()
    expect(page.locator("#body")).to_have_value("unsent secret")


if __name__ == "__main__":
    run(exercise, "private layout report")
