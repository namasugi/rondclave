#!/usr/bin/env python3
"""Run after cargo build --locked: python3 tests/ui/browser.py [--cloud].

Requires Python playwright and Chromium. RONDCLAVE_CHROMIUM may point to a
local headless executable. --cloud uses the existing Wrangler local fixture.
All injected network failures are limited to this disposable browser context.
"""

import json
import os
from pathlib import Path
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402


def exercise(page, password):
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.set_default_timeout(7000)
    get = page.locator
    click = page.click
    page.goto(e2e.origin + "/ui", wait_until="networkidle")

    def login():
        page.fill("#secret", password)
        click("#login-button")
        expect(get("#app")).to_be_visible()
        expect(get("#rooms")).not_to_be_empty()

    def lose_ack(route):
        # Let the real server commit before simulating a lost response.
        assert route.fetch().status == 200
        route.abort()

    def malformed(route):
        route.fulfill(status=200, json={})

    def offline(route):
        route.abort()

    def throttled(route):
        route.fulfill(status=429, json={"error": {"code": "RATE_LIMITED"}})

    def viewports():
        for width in (320, 360, 375, 390, 430, 1240):
            page.set_viewport_size({"width": width, "height": 780})
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            assert get("#control").evaluate("x => x.getBoundingClientRect().right <= innerWidth")
            assert get("#status").evaluate("x => x.clientHeight < 30")
        page.set_viewport_size({"width": 390, "height": 780})

    login()
    viewports()
    page.route("**/api/admin_control", malformed, times=1)
    click("#control")
    expect(get("#control-note")).to_contain_text("反映されていません")
    expect(get("#status")).to_have_text("投稿可")

    page.route("**/api/admin_control", offline, times=1)
    page.route("**/api/chat_whoami", offline, times=1)
    click("#control")
    expect(get("#status")).to_have_text("未確認")
    expect(get("#control")).to_have_text("AIを停止")
    page.route("**/api/admin_control", lose_ack, times=1)
    click("#control")
    expect(get("#status")).to_have_text("停止中")
    expect(get("#control-note")).to_be_hidden()

    retries = []

    def observe(request):
        if request.url.endswith(("/api/chat_create_room", "/api/chat_send")):
            retries.append(request.post_data_json)

    page.on("request", observe)
    page.route("**/api/chat_create_room", lose_ack, times=1)
    click("#add-room")
    page.fill("#room-name", "履歴テスト")
    page.fill("#topic", "<span>部屋の説明</span>")
    click("#submit-room")
    expect(get("#create-error")).to_be_visible()
    expect(get("#room-name")).not_to_be_editable()
    click("#submit-room")
    expect(get("#body")).to_be_visible()
    assert retries[0] == retries[1] and retries[0]["client_room_id"]
    expect(get("#description span")).to_have_count(0)
    page.route("**/api/chat_send", lose_ack, times=1)
    page.fill("#body", "オーナーは停止中も投稿可")
    click("#send")
    expect(get("#send-error")).to_be_visible()
    expect(get("#body")).not_to_be_editable()
    click("#room .back")
    expect(get(".room-link")).to_have_count(1)
    click(".room-link")
    expect(get("#send")).to_have_text("再試行")
    page.route("**/api/chat_send", throttled, times=1)
    click("#send")
    expect(get("#alert")).to_contain_text("試行回数")
    expect(get("#body")).not_to_be_editable()
    click("#send")
    expect(get("#send-error")).to_be_hidden()
    expect(get("#body")).to_have_value("")
    expect(get("article")).to_have_count(1)
    assert retries[2] == retries[3] == retries[4] and retries[2]["client_msg_id"]

    # The send committed, only the subsequent display refresh failed.
    page.route("**/api/chat_read", offline, times=1)
    click("#msg-1 .reply")
    page.fill("#body", "返信")
    click("#send")
    expect(get("#alert")).to_contain_text("送信済み")
    click("#messages .retry")
    expect(get("#msg-2 .quote")).to_be_visible()
    expect(get("article")).to_have_count(2)

    # A late, stale poll must not change the confirmed resume.
    held = []
    page.route("**/api/chat_whoami", lambda route: held.append(route), times=1)
    with page.expect_request("**/api/chat_whoami"):
        click("#refresh")
    old = held[0].fetch()
    click("#control")
    expect(get("#status")).to_have_text("投稿可")
    held[0].fulfill(response=old)
    expect(get("#refresh")).to_be_enabled()
    expect(get("#status")).to_have_text("投稿可")

    def storage(route):
        state = route.fetch().json()
        state.update(paused=True, storage_full=True, storage_bytes=900, storage_limit=900)
        route.fulfill(status=200, json=state)

    page.route("**/api/chat_whoami", storage, times=1)
    click("#refresh")
    expect(get("#status")).to_have_text("容量上限")
    page.fill("#body", "未送信")
    expect(get("#send")).to_be_disabled()
    viewports()
    click("#refresh")
    expect(get("#send")).to_be_enabled()
    click("#room .back")
    click('[data-open="agents"]')
    page.fill("#agent-id", "ui-demo")
    page.fill("#agent-name", "<em>テスト</em>")
    click("#add-agent .primary")
    expect(get("#issued")).to_be_visible()
    token = get("#token").input_value()
    assert len(token) == 64
    click("#dismiss")
    assert not get("#token").input_value()
    expect(get("#roster em")).to_have_count(0)

    def agent_call(op, **args):
        return e2e.post(op, args, agent=token)

    room = agent_call("chat_list_rooms")[0]
    epoch = agent_call("chat_whoami")["epoch"]
    sample = '本文\n<img src="placeholder" alt="文字列">'
    click("#agents .back")
    for i in range(300):
        if i == 1:
            click("#refresh")
            expect(get(".count")).to_have_text("1")
        agent_call("chat_send", room_id=room["id"], epoch=epoch, client_msg_id="demo-" + str(i),
                   body=sample if i == 0 else "記録" + str(i))

    # A newer read and a stale count must not acknowledge 300 unseen messages.
    click(".room-link")
    expect(get("#msg-302")).to_be_attached()
    click("#refresh")
    expect(get(".count")).to_have_text("300")
    expect(get("#read-all")).to_be_visible()
    for first in (203, 153, 103, 53, 3, 1):
        click("#older")
        expect(get("article").first).to_have_id("msg-" + str(first))
        assert get("article").count() <= 150
    expect(get("#msg-3 .text")).to_have_text(sample)
    expect(get("#messages img, #messages em")).to_have_count(0)
    expect(get(".count")).to_have_text("300")
    for last in (200, 250, 300, 302):
        click("#newer")
        expect(get("article").last).to_have_id("msg-" + str(last))
        assert get("article").count() <= 150
    click("#read-all")
    expect(get(".count")).to_have_count(0)

    # Refresh during a pending search jump must retain that exact target.
    click("#room .back")
    click('[data-open="search"]')
    page.fill("#query", "本文")
    click("#find .primary")
    expect(get(".hit")).to_have_count(1)
    held.clear()
    page.route("**/api/chat_read", lambda r: held.append(r), times=1)
    with page.expect_request("**/api/chat_read"):
        click(".hit")
    click("#refresh")
    expect(get("#refresh")).to_be_enabled()
    held[0].continue_()
    expect(get("#msg-3.focused")).to_be_attached()
    click("#latest")
    expect(get("#msg-302")).to_be_attached()
    click("#room .back")
    click('[data-open="settings"]')
    with page.expect_download() as event:
        click("#export")
    data = Path(event.value.path()).read_text(encoding="utf-8")
    assert password not in data and token not in data
    rows = [json.loads(line) for line in data.splitlines()]
    assert [r["data"]["seq"] for r in rows if r["type"] == "message"] == list(range(1, 303))
    with page.expect_download() as event:
        click("#markdown")
    md = Path(event.value.path()).read_text(encoding="utf-8")
    assert md.count("## #") == 302 and '\n    <img' in md

    # Clear volatile messages, unsent text, tokens and results on expiry.
    page.context.clear_cookies()
    click("#refresh")
    expect(get("#gate")).to_be_visible()
    expect(get("#messages, #results, #roster").filter(has_text="本文")).to_have_count(0)
    assert not get("#body").input_value()
    login()
    click(".room-link")
    expect(get("#body")).to_have_value("")
    click("#room .back")
    click('[data-open="settings"]')
    click("#logout")
    expect(get("#gate")).to_be_visible()
    assert not errors, errors


if __name__ == "__main__":
    cloud = "--cloud" in sys.argv
    with e2e.server(cloud) as secret, sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            executable_path=os.environ.get("RONDCLAVE_CHROMIUM"),
            args=["--disable-gpu", "--disable-software-rasterizer"],
        )
        try:
            exercise(browser.new_page(
                viewport={"width": 390, "height": 780},
                is_mobile=True, has_touch=True, locale="ja-JP",
            ), secret)
            print(("worker/local" if cloud else "native") + ": owner browser PASS · Chromium " + browser.version)
        finally:
            browser.close()
