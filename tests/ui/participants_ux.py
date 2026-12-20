#!/usr/bin/env python3
"""Owner settings: real passkey, nested roster workflows, no browser dialogs."""
import sys
import time

from playwright.sync_api import expect

sys.dont_write_bytecode = True
from chat_features import e2e, run  # noqa: E402
from ui.passkey_fixture import approve_participant_change, manage_people, participant_page  # noqa: E402
from ui.room_api_key import choose  # noqa: E402


def swipe_right(page, points):
    grip = page.locator("#manage-grip")
    x, y = grip.evaluate("""node => {
        const r = node.getBoundingClientRect(); return [r.left + r.width * .35, r.top + r.height / 2];
    }""")
    if "--webkit" not in sys.argv:
        cdp = page.context.new_cdp_session(page)
        stamp = time.time()
        for kind, path in [("Start", [(0, 0)]), *[("Move", [p]) for p in points], ("End", [])]:
            cdp.send("Input.dispatchTouchEvent", {"type": "touch" + kind, "timestamp": stamp,
                    "touchPoints": [{"x": x+dx, "y": y+dy} for dx, dy in path]})
            stamp += .04
        cdp.detach()
    else:
        # WebKit Playwright sends taps, not native multi-point touch gestures.
        page.evaluate("""([x,y,points]) => {
          const t = document.elementFromPoint(x,y);
          const send = (type,x,y,release = false) => {
            const p = {clientX:x,clientY:y},e = new TouchEvent(type,{bubbles:true,cancelable:true});
            Object.defineProperties(e,{touches:{value:release?[]:[p]},changedTouches:{value:[p]}});
            t.dispatchEvent(e);
          };
          send('touchstart',x,y);
          for(const [dx,dy] of points) send('touchmove',x+dx,y+dy);
          const [dx,dy] = points.at(-1);
          send('touchend',x+dx,y+dy,true);
        }""", [x, y, points])


def check_slide(page, view, parent, moving_profile):
    # Hold a drag before release so both engines can inspect the same frame.
    page.locator("#manage-grip").evaluate("""(grip, [view, parent, moving]) => {
        const q = id => document.getElementById(id);
        const profile = q('people-profile'), pane = q('people-' + view);
        const under = q('people-' + parent), area = q('agents').querySelector('.content');
        const start = profile.querySelector('.avatar').getBoundingClientRect().left;
        const send = (type, x) => {
            const e = new TouchEvent(type, {bubbles:true,cancelable:true});
            const p = {clientX:x, clientY:grip.getBoundingClientRect().top + 24};
            Object.defineProperties(e,{touches:{value:[p]}, changedTouches:{value:[p]}});
            grip.dispatchEvent(e);
        };
        send('touchstart', 40);
        send('touchmove', 140);
        const box = pane.getBoundingClientRect(), bounds = area.getBoundingClientRect();
        const face = getComputedStyle(pane, '::before');
        const top = moving ? bounds.top : profile.getBoundingClientRect().bottom;
        const shift = profile.querySelector('.avatar').getBoundingClientRect().left - start;
        if (Math.abs(box.width - bounds.width) > 1 || Math.abs(box.left - bounds.left - 100) > 1 ||
            Math.abs(shift - (moving ? 100 : 0)) > 1 || under.hidden || !under.inert ||
            face.boxShadow === 'none' || Math.abs(parseFloat(face.height) - bounds.bottom + top) > 1 ||
            Math.abs(box.top + parseFloat(face.top) - top) > 1)
            throw Error(JSON.stringify({box,bounds,top,shift,shadow:face.boxShadow,height:face.height}));
        send('touchcancel', 140);
    }""", [view, parent, moving_profile])
    expect(page.locator("#people-deck")).not_to_have_attribute("data-people-sliding", "")


def exercise(page, session):
    post, get = e2e.post, page.locator
    cloud = "--cloud" in sys.argv
    page.set_default_timeout(8000)
    post("admin_add", {"id": "muse-fixture", "display_name": "実験用の長い名前" * 7,"agent_type":"other"})
    post("admin_add", {"id": "dots-fixture", "display_name": "Sample Dots"})
    retired = post("admin_add", {"id": "gone-fixture", "display_name": "Disabled demo"})["token"]
    post("admin_revoke", {"id": "gone-fixture"})
    post("chat_whoami", agent=retired, want=401)
    room = post("chat_create_room", {"name": "検証", "client_room_id": "sample-ui"})["id"]
    post("admin_grant", {"room_id": room, "id": "muse-fixture", "permission": "write"})
    dialogs, failures, writes = [], [], []
    page.on("dialog", lambda d: (dialogs.append(d.type), d.dismiss()))
    page.on("pageerror", lambda e: failures.append(str(e)))
    page.on("request", lambda r: writes.append(r.url.rsplit("/", 1)[-1]) if r.url.rsplit("/", 1)[-1] in {
        "admin_set_agent_management", "admin_room_key_issue", "admin_issue_room_key", "admin_revoke", "admin_rotate"
    } else None)
    page.context.add_cookies([session])
    page.goto(e2e.origin + "/ui", wait_until="networkidle")
    history = page.evaluate("[history.state,history.length]")
    manage_people(page)
    expect(get("#management")).to_have_accessible_name("参加者")
    roster = get("#people-list")
    expect(roster.locator("#members .owner-row")).to_be_visible()
    expect(roster.locator("#roster button").last).to_have_attribute("data-person-id", "gone-fixture")
    expect(get("#people-list")).to_be_visible()
    for id in ("invite", "add", "audit", "connect", "http", "remote", "permissions", "inbox"):
        expect(get("#people-" + id)).to_be_hidden()

    for width in (320, 420, 1180):
        page.set_viewport_size({"width": width, "height": 690})
        for theme in ("light", "dark"):
            page.emulate_media(color_scheme=theme)
            page.evaluate("theme=>document.documentElement.setAttribute('data-theme',theme)", theme)
            assert get("#agents .content").evaluate("e=>e.scrollWidth <= e.clientWidth + 1")
            assert get("#people-invite-open").bounding_box()["height"] >= 44
            expect(get("#people-add-open")).to_be_visible()
    page.set_viewport_size({"width": 320, "height": 690})

    get("#people-audit-open").tap()
    expect(get("#management")).to_have_accessible_name("AI管理の履歴")
    expect(roster).to_be_hidden()
    expect(get("#management-audit-list")).to_be_visible()
    page.keyboard.press("Escape")
    expect(get("#people-audit-open")).to_be_focused()

    get("#people-invite-open").tap()
    expect(get("#invite-create")).to_be_visible()
    expect(get("#people-list")).to_be_hidden()
    expect(get("#manage-back")).to_be_visible()
    get("#manage-back").tap()

    participant_page(page, "muse-fixture")
    expect(get("#management")).to_have_accessible_name("参加者の詳細")
    expect(get("#people-profile")).to_contain_text("@muse-fixture")
    expect(get("#people-connect-open")).to_be_visible()
    expect(get("#people-permissions-open")).to_be_visible()
    if cloud:
        expect(get("#people-inbox-open")).to_be_visible()
    else:
        expect(get("#people-inbox-open")).to_be_hidden()
    assert get("#agents .content").evaluate("e=>e.scrollWidth <= e.clientWidth + 1")
    profile = get("#people-profile")
    size = "e => [e.querySelector('.avatar').offsetWidth, getComputedStyle(e.querySelector('strong')).fontSize]"
    assert profile.evaluate(size) == [30, '15px']
    check_slide(page, "detail", "list", True)
    get("#people-connect-open").tap()
    expect(get("#people-connect")).to_be_visible()
    assert profile.evaluate(size) == [30, '15px']
    check_slide(page, "connect", "detail", False)
    swipe_right(page, [(25, 1), (71, 3), (9, 4)])
    expect(get("#people-deck")).not_to_have_attribute("data-people-settling", "")
    expect(get("#people-detail")).to_be_hidden()
    expect(get("#people-connect")).to_be_visible()
    swipe_right(page, [(20, 1), (60, 3), (113, 3)])
    expect(get("#management")).to_have_accessible_name("参加者の詳細")
    expect(get("#people-connect-open")).to_be_focused()
    get("#people-connect-open").tap()

    if cloud:
        get("#people-remote-open").tap()
        expect(get("#people-remote")).to_be_visible()
        expect(get("#remote-mcp-agent")).to_have_value("muse-fixture")
        expect(get("#remote-mcp-profile")).to_have_count(0)
        expect(get("#people-http")).to_be_hidden()
        expect(get("#remote-mcp-token")).to_have_value("")
    else:
        expect(get("#people-remote-open")).to_be_hidden()
    get("#people-http-open").tap()
    expect(get("#people-http")).to_be_visible()
    expect(get("#http-api-url")).to_have_value(e2e.origin + "/api/")
    expect(get("#http-rotate-token")).to_be_visible()
    expect(get("#local-copy-instructions")).to_be_visible()
    expect(get("#http-legacy-room-keys")).to_be_hidden()
    expect(get("#people-remote")).to_be_hidden()
    get("#manage-back").tap()
    expect(get("#people-connect-open")).to_be_focused()

    get("#people-permissions-open").tap()
    expect(get("#grant-person")).to_have_value("muse-fixture")
    expect(get("#room-access")).to_be_visible()
    expect(get("#people-app-management")).to_be_visible()
    toggle = get("#people-management-toggle button")
    expect(toggle).to_have_attribute("aria-pressed", "false")
    toggle.tap()
    confirm = get("#people-confirm")
    expect(confirm).to_be_visible()
    expect(confirm.get_by_role("button", name="キャンセル")).to_be_focused()
    page.keyboard.press("Escape")
    expect(confirm).to_be_hidden()
    expect(toggle).to_be_focused()
    assert "admin_set_agent_management" not in writes
    assert not next(a for a in post("admin_agents") if a["id"] == "muse-fixture")["management_enabled"]
    toggle.tap()
    approve_participant_change(page)
    expect(toggle).to_have_attribute("aria-pressed", "true")
    assert next(a for a in post("admin_agents") if a["id"] == "muse-fixture")["management_enabled"]

    # A destructive action opens only this secondary layer and cancel returns
    # to the triggering control, without changing that identity.
    get("#manage-back").tap()
    disable = get("#people-profile .disable-agent")
    disable.tap()
    expect(confirm).to_be_visible()
    expect(confirm.locator(".delete-commit")).to_be_visible()
    confirm.get_by_role("button", name="キャンセル").tap()
    expect(confirm).to_be_hidden()
    expect(disable).to_be_focused()
    assert "admin_revoke" not in writes
    assert not next(a for a in post("admin_agents") if a["id"] == "muse-fixture")["disabled"]

    # Reduced motion still executes navigation and hands focus back; switching
    # locale must not replace a selected person's action or expose a stale key.
    page.emulate_media(reduced_motion="reduce")
    other = page.context.new_page()
    other.goto(e2e.origin + "/ui")
    for lang in ("en", "es", "pt-BR", "zh-Hans", "zh-Hant", "ja"):
        other.evaluate("tag => localStorage.setItem('rondclave.locale.v1', tag)", lang)
        expect(get("html")).to_have_attribute("lang", lang)
        expect(get("#people-profile")).to_contain_text("@muse-fixture")
        assert get("#agents .content").evaluate("e=>e.scrollWidth <= e.clientWidth + 1")
    other.close()
    swipe_right(page, [(22, 1), (53, 3), (104, 3)])
    expect(roster).to_be_visible()
    expect(roster.locator('[data-person-id="muse-fixture"]')).to_be_focused()

    # Adding a Muse AI keeps #issued hidden; rotating it explicitly from
    # #people-http reveals the new token, and Back clears the secret.
    get("#people-add-open").tap()
    get("#agent-id").fill("muse-rotate-check")
    get("#agent-name").fill("Muse Rotate")
    choose(page, "#agent-type", "Muse")
    get("#add-agent .primary").tap()
    expect(get("#issued")).to_be_hidden()
    get("#manage-back").tap()
    participant_page(page, "muse-rotate-check", "connect", "http")
    get("#http-rotate-token").tap()
    expect(confirm).to_be_visible()
    approve_participant_change(page)
    expect(get("#issued")).to_be_visible()
    expect(get("#token")).not_to_have_value("")
    get("#manage-back").tap()
    expect(get("#issued")).to_be_hidden()
    expect(get("#token")).to_have_value("")

    assert page.evaluate("[history.state,history.length]") == history
    assert not dialogs and not failures, (dialogs, failures)


if __name__ == "__main__":
    run(exercise, "participants settings")
