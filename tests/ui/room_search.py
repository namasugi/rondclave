#!/usr/bin/env python3
"""Inline room-name/body search and obsolete-result cancellation."""
import sys

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import open_sidebar  # noqa: E402


def exercise(page, session):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))

    def create(key, name):
        return e2e.post("chat_create_room", {
            "client_room_id": key, "name": name, "visibility": "open"})["id"]

    maps, garden, history = create("maps", "紙の地図"), create("garden", "園芸"), create("history", "古い地図")
    note = "月明かりの庭を歩きます"
    expected = e2e.post("chat_send", {"room_id": garden, "client_msg_id": "moon", "body": note})["seq"]
    e2e.post("chat_send", {"room_id": history, "client_msg_id": "archived", "body": note})
    state = next(r for r in e2e.post("chat_list_rooms") if r["id"] == history)
    e2e.post("admin_archive_room", {"room_id": history, "archived": True,
                                  "expected_version": state["room_version"]})
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    get = page.locator
    open_sidebar(page)
    side, tools, field = get("#sidebar"), get("#sidebar-tools"), get("#filter")
    search, results, hits = get("#sidebar-search-toggle"), get("#sidebar-results"), get(".sidebar-hit")
    assert side.bounding_box()["width"] == page.viewport_size["width"]
    expect(get('#sidebar #identity')).to_have_count(0)
    expect(tools.get_by_role("button")).to_have_count(3)
    expect(search).to_have_attribute("aria-expanded", "false")

    # Leaving an empty field retracts the toolbar without taking focus back.
    search.tap()
    expect(field).to_be_focused()
    get(".room-label h2").tap()
    expect(search).to_have_attribute("aria-expanded", "false")
    expect(field).to_be_hidden()
    expect(get("#rooms")).to_be_visible()

    # Blur must not move a pressed button before click, even without transitions.
    page.emulate_media(reduced_motion="reduce")
    for button, dialog in ((search, None), (get("#sidebar-manage"), get("#management")),
                           (get("#add-room"), get("#create-dialog"))):
        search.tap()
        expect(field).to_be_focused()
        button.tap()
        expect(search).to_have_attribute("aria-expanded", "false")
        if dialog:
            expect(dialog).to_be_visible()
            page.keyboard.press("Escape")
            expect(dialog).to_be_hidden()
    page.emulate_media(reduced_motion="no-preference")

    search.tap()
    expect(search).to_have_attribute("aria-expanded", "true")
    expect(field).to_be_focused()
    field.fill("地図")
    field.press("Enter")
    expect(hits).to_have_count(1)
    expect(hits).to_have_attribute("data-room-id", maps)
    field.press("ArrowDown")
    expect(hits).to_be_focused()
    expect(search).to_have_attribute("aria-expanded", "true")
    expect(field).to_have_value("地図")
    expect(results).not_to_contain_text("古い地図")
    field.fill("")
    expect(field).to_be_focused()
    get("#refresh").focus()
    expect(search).to_have_attribute("aria-expanded", "false")
    expect(get("#refresh")).to_be_focused()
    expect(get("#rooms")).to_be_visible()
    search.tap()
    expect(field).to_be_focused()

    held = []

    def is_map(request):
        return request.url.endswith("/api/chat_list_rooms") and request.post_data_json.get("query") == "紙の地図"

    def route_search(route):
        if is_map(route.request) and not held:
            held.append(route)
        else:
            route.continue_()

    page.route("**/api/chat_list_rooms", route_search)
    with page.expect_request(is_map):
        field.fill("紙の地図")
        field.press("Enter")
    field.fill("月明かり")
    field.press("Enter")
    expect(hits).to_have_attribute("data-room-id", garden)
    expect(hits).to_have_attribute("data-seq", str(expected))
    expect(hits).to_contain_text(note)
    assert held
    with page.expect_response(lambda response: is_map(response.request)):
        held[0].continue_()
    page.evaluate("() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))")
    expect(hits).to_have_attribute("data-room-id", garden)
    hits.tap()
    expect(get("#room-drawer")).to_be_hidden()
    expect(get("#title")).to_have_text("園芸")
    expect(get(f"#msg-{expected}.focused")).to_be_visible()

    # Search and cancel remain keyboard-accessible without navigating away.
    page.keyboard.press("Control+k")
    expect(get("#room-drawer")).to_be_visible()
    expect(field).to_be_focused()
    page.keyboard.press("Escape")
    expect(search).to_have_attribute("aria-expanded", "false")
    expect(get("#rooms")).to_be_visible()
    expect(search).to_be_focused()
    get("#drawer-fold").tap()
    expect(get("#room-drawer")).to_be_hidden()
    expect(get("#title")).to_have_text("園芸")
    assert not errors, errors


if __name__ == "__main__":
    run(exercise, "inline room search")
