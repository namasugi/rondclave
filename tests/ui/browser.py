#!/usr/bin/env python3
"""Run after cargo build --locked: python3 tests/ui/browser.py [--cloud].

Requires Python playwright and Chromium. RONDCLAVE_CHROMIUM may point to a
local headless executable. --cloud uses the existing Wrangler local fixture.
All injected network failures are limited to this disposable browser context.
"""

import json
from pathlib import Path
import re
import sys

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.passkey_fixture import close_sidebar, manage_people, open_sidebar, owner_page, setup_owner, sidebar_tap  # noqa: E402


def exercise(page, setup_token):
    errors = []
    page.on("pageerror", lambda exc: errors.append(str(exc)))
    page.set_default_timeout(7000)
    get = page.locator
    drawer = get("#room-drawer")

    def click(selector):
        if selector in ("#control", "#refresh", "#add-room", "#home", ".room-link", ".sidebar-hit", "#sidebar-search-toggle") or selector.startswith("[data-open="):
            was_open = drawer.is_visible()
            sidebar_tap(page, selector, method="click")
            if selector == "#refresh" and not was_open:
                close_sidebar(page)
        else:
            page.click(selector)

    def login():
        click("#passkey-login")
        expect(get("#app")).to_be_visible()
        expect(get("#rooms")).not_to_be_empty()

    def malformed(route):
        route.fulfill(status=200, json={})

    def offline(route):
        route.abort()

    def throttled(route):
        route.fulfill(status=429, json={"error": {"code": "RATE_LIMITED"}})

    def hold_reply(operation, trigger):
        # Let the real request finish, but delay delivery to the caller. Keeping
        # a one-shot Playwright Route open across clicks can race its teardown.
        gate = page.evaluate_handle("""path => {
            const original = window.fetch;
            const gate = {};
            const release = new Promise(resolve => { gate.release = resolve; });
            window.fetch = async (...args) => {
                if (args[0] !== path) return original(...args);
                window.fetch = original;
                const response = await original(...args);
                gate.status = response.status;
                await release;
                return response;
            };
            return gate;
        }""", "/api/" + operation)
        click(trigger)
        page.wait_for_function("gate => gate.status === 200", arg=gate)
        return gate

    def viewports():
        was_open = drawer.is_visible()
        for width in (320, 360, 375, 390, 430, 1240):
            page.set_viewport_size({"width": width, "height": 780})
            open_sidebar(page, method="click")
            assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
            assert get("#control").evaluate("""x =>
                x.getBoundingClientRect().right <= x.closest('#sidebar').getBoundingClientRect().right""")
            assert get("#status").evaluate("x => x.clientHeight < 30")
        page.set_viewport_size({"width": 390, "height": 780})
        open_sidebar(page, method="click")
        if not was_open:
            close_sidebar(page)

    # Test manual recovery with push unavailable: a live hint can repair the
    # failed read and remove its retry button before the manual click.
    page.add_init_script("window.WebSocket = window.EventSource = undefined")
    session = setup_owner(page, e2e.origin, setup_token)
    expect(get("#rooms")).not_to_be_empty()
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
    page.route("**/api/admin_control", e2e.lose_ack, times=1)
    click("#control")
    expect(get("#status")).to_have_text("停止中")
    expect(get("#control-note")).to_be_hidden()

    retries = []

    def observe(request):
        if request.url.endswith(("/api/chat_create_room", "/api/chat_send")):
            retries.append(request.post_data_json)

    page.on("request", observe)
    page.route("**/api/chat_create_room", e2e.lose_ack, times=1)
    click("#add-room")
    expect(get("#room-visibility")).to_have_value("private")
    page.select_option("#room-visibility", "open")
    page.fill("#room-name", "履歴テスト")
    page.fill("#topic", "<span>部屋の説明</span>")
    click("#submit-room")
    expect(get("#create-error")).to_be_visible()
    expect(get("#room-name")).not_to_be_editable()
    click("#submit-room")
    expect(get("#body")).to_be_visible()
    expect(drawer).to_be_hidden()
    assert retries[0] == retries[1] and retries[0]["client_room_id"]
    assert retries[0]["visibility"] == "open"
    expect(get("#description span")).to_have_count(0)
    page.route("**/api/chat_send", e2e.lose_ack, times=1)
    page.fill("#body", "オーナーは停止中も投稿可")
    click("#send")
    expect(get("#send-error")).to_be_visible()
    expect(get("#body")).not_to_be_editable()
    click("#home")
    expect(get("#welcome")).to_be_visible()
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
    click("#msg-1 .more")
    click("#msg-1 .reply-action")
    page.fill("#body", "返信")
    click("#send")
    expect(get("#alert")).to_contain_text("送信済み")
    click("#messages .retry")
    expect(get("#msg-2 .quote")).to_be_visible()
    expect(get("article")).to_have_count(2)

    # A late, stale poll must not change the confirmed resume.
    expect(get("#status")).to_have_text("停止中")
    held = hold_reply("browser_sync", "#refresh")
    click("#control")
    expect(get("#status")).to_have_text("投稿可")
    held.evaluate("gate => gate.release()")
    expect(get("#refresh")).to_be_enabled()
    expect(get("#status")).to_have_text("投稿可")
    close_sidebar(page)

    def storage(route):
        state = e2e.routed_post(route)
        state["person"].update(paused=True, storage_full=True, storage_bytes=900, storage_limit=900)
        route.fulfill(status=200, json=state)

    page.route("**/api/browser_sync", storage, times=1)
    click("#refresh")
    expect(get("#status")).to_have_text("容量上限")
    page.fill("#body", "未送信")
    expect(get("#send")).to_be_disabled()
    viewports()
    click("#refresh")
    expect(get("#send")).to_be_enabled()
    manage_people(page, method="click")
    click("#people-add-open")
    page.fill("#agent-id", "ui-demo")
    page.fill("#agent-name", "<em>テスト</em>")
    page.locator("#agent-type").select_option("other")
    click("#add-agent .primary")
    expect(get("#issued")).to_be_visible()
    token = get("#token").input_value()
    assert len(token) == 64
    click("#dismiss")
    assert not get("#token").input_value()
    click("#manage-back")
    expect(get('#roster [data-person-id="ui-demo"]')).to_contain_text("<em>テスト</em>")
    expect(get("#roster em")).to_have_count(0)

    def agent_call(op, **args):
        return e2e.post(op, args, agent=token)

    room = agent_call("chat_list_rooms")[0]
    epoch = agent_call("chat_whoami")["epoch"]
    sample = '本文\n<img src="placeholder" alt="文字列">'
    click("#home")
    expect(get("#welcome")).to_be_visible()
    expect(get(".room-unread")).to_have_count(0)
    for i in range(300):
        if i == 1:
            click("#refresh")
            expect(get(".room-unread")).to_have_count(1)
            expect(get(".room-link")).to_have_attribute("aria-label", re.compile(r"未読 1件$"))
        agent_call("chat_send", room_id=room["id"], epoch=epoch, client_msg_id="demo-" + str(i),
                   body=sample if i == 0 else "記録" + str(i))

    # A newer read and a stale count must not acknowledge 300 unseen messages.
    click(".room-link")
    expect(get("#msg-302")).to_be_attached()
    click("#refresh")
    expect(get(".room-unread")).to_have_count(1)
    expect(get(".room-link")).to_have_attribute("aria-label", re.compile(r"未読 300件$"))
    expect(get("#read-all")).to_be_visible()
    for first in (203, 153, 103, 53, 3, 1):
        click("#older")
        expect(get("article").first).to_have_id("msg-" + str(first))
        assert get("article").count() <= 150
    # Markdown may use block boundaries or <br> nodes rather than literal LF.
    # Compare the browser's visible lines, including the escaped HTML text.
    expect(get("#msg-3 .text")).to_have_text(sample, use_inner_text=True)
    expect(get("#messages img, #messages em")).to_have_count(0)
    expect(get(".room-unread")).to_have_count(1)
    expect(get(".room-link")).to_have_attribute("aria-label", re.compile(r"未読 300件$"))
    for last in (200, 250, 300, 302):
        click("#newer")
        expect(get("article").last).to_have_id("msg-" + str(last))
        assert get("article").count() <= 150
    click("#read-all")
    expect(get(".room-unread")).to_have_count(0)

    # Refresh during a pending search jump must retain that exact target.
    click("#sidebar-search-toggle")
    page.fill("#filter", "本文")
    get("#filter").press("Enter")
    expect(get(".sidebar-hit")).to_have_count(1)
    held = hold_reply("chat_read", ".sidebar-hit")
    click("#refresh")
    expect(get("#refresh")).to_be_enabled()
    held.evaluate("gate => gate.release()")
    expect(get("#msg-3.focused")).to_be_attached()
    click("#latest")
    expect(get("#msg-302")).to_be_attached()
    click('[data-open="settings"]')
    click("#open-settings-data")
    with page.expect_download() as event:
        click("#export")
    data = Path(event.value.path()).read_text(encoding="utf-8")
    assert all(value not in data for value in (setup_token, session["value"], token))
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
    expect(get("#messages, #sidebar-results, #roster").filter(has_text="本文")).to_have_count(0)
    assert not get("#body").input_value()
    login()
    click(".room-link")
    expect(get("#body")).to_have_value("")
    click('[data-open="settings"]')
    click("#logout")
    expect(get("#gate")).to_be_visible()
    assert not errors, errors


if __name__ == "__main__":
    cloud = "--cloud" in sys.argv
    with e2e.server(cloud) as setup_token, sync_playwright() as playwright, \
            owner_page(playwright, cloud) as page:
        exercise(page, setup_token)
        print(("worker/local" if cloud else "native") + ": owner browser PASS · Chromium " +
              page.context.browser.version)
