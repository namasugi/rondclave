#!/usr/bin/env python3
"""Provider-specific Participants UI, persistent cosmetic type, unchanged credentials."""
import sys
from playwright.sync_api import expect
from chat_features import e2e, run
from ui.passkey_fixture import manage_people, participant_page, sidebar_tap
from ui.room_api_key import choose

def exercise(page, session):
    cloud = "--cloud" in sys.argv
    q = page.locator
    post = e2e.post
    page.set_default_timeout(9000)
    errors=[]
    page.on("pageerror", lambda e: errors.append(str(e)))
    agent = post("admin_add", {"id":"type-fixture","display_name":"Profile A","kind":"muse","agent_type":"codex"})["token"]
    untyped = post("admin_add",{"id":"looks-like-dots","display_name":"Dots"})["token"]
    room=post("chat_create_room",{"name":"Type test","visibility":"private","client_room_id":"agent-type-acceptance"})["id"]
    post("admin_grant",{"id":"type-fixture","permission":"read","room_id":room})
    key = post("admin_issue_room_key",{"id":"type-fixture","room_id":room,
        "permission":"read","expected_key_id":None})["token"]
    post("admin_add",{"id":"invalid-type","display_name":"Other","agent_type":"doteko"},want=400)
    post("admin_set_agent_type",{"id":"type-fixture","agent_type":"muse","expected_agent_type":"codex"},agent=agent,want=403)
    assert post("chat_whoami",agent=agent)["kind"]=="muse"
    assert post("chat_whoami",agent=untyped)["kind"]=="other"

    page.context.add_cookies([session])
    page.goto(e2e.origin+"/ui",wait_until="networkidle")
    manage_people(page)
    expect(q('[data-person-id="looks-like-dots"] .people-agent-type')).to_have_text("未指定")
    participant_page(page,"type-fixture","connect")
    expect(q("#people-http-open")).to_be_visible()
    expect(q("#people-remote-open")).to_be_visible() if cloud else expect(q("#people-remote-open")).to_be_hidden()
    expect(q("#people-muse-open")).to_be_hidden()
    q("#manage-back").tap()

    q(".edit-agent-type").tap()
    expect(q(".agent-type-form .rclv-select-trigger")).to_be_visible()
    choose(page,".agent-type-form select","Gemini")
    q(".agent-type-form .primary").tap()
    expect(q("#people-profile .people-agent-type")).to_have_text("Gemini")
    post("admin_set_agent_type",{"id":"type-fixture","agent_type":"muse","expected_agent_type":"codex"},want=409)
    record = next(r for r in post("admin_agents") if r["id"]=="type-fixture")
    assert record["kind"]=="muse" and record["agent_type"]=="gemini" and record["configured_connections"]["http"] is True
    assert post("chat_whoami",agent=agent)["id"]=="type-fixture"
    assert post("chat_whoami",agent=key)["room_id"]==room
    expect(q("#people-inbox-open")).to_be_visible() if cloud else expect(q("#people-inbox-open")).to_be_hidden()
    q("#people-connect-open").tap()
    expect(q("#people-http-open")).to_be_visible()
    expect(q("#people-remote-open")).to_be_visible() if cloud else expect(q("#people-remote-open")).to_be_hidden()
    expect(q("#people-muse-open")).to_be_hidden()
    expect(q("#people-methods-empty")).to_be_hidden()
    q("#people-http-open").tap()
    expect(q("#room-key-room")).to_have_count(0)
    expect(q("#http-legacy-room-keys")).to_be_visible()
    expect(q("#http-legacy-room-key-list .legacy-room-key-revoke")).to_have_count(1)

    q("#manage-back").tap()
    q("#manage-back").tap()
    q("#people-add-open").tap()
    q("#agent-id").fill("new-muse-type")
    q("#agent-name").fill("Synthetic")
    choose(page,"#agent-type","Muse")
    q("#add-agent .primary").tap()
    expect(q("#issued")).to_be_hidden()
    q("#manage-back").tap()
    expect(q('[data-person-id="new-muse-type"] .people-agent-type')).to_have_text("Muse")
    assert next(r for r in post("admin_agents") if r["id"]=="new-muse-type")["agent_type"]=="muse"
    post("admin_grant",{"id":"looks-like-dots","permission":"read","room_id":room})
    roster = post("chat_participants",{"room_id":room})
    assert {person["id"]:person.get("agent_type") for person in roster} == {
        "boss":None,"looks-like-dots":"","type-fixture":"gemini"}
    assert all("agent_type" not in person for person in post("chat_participants"))
    post("chat_participants",{"room_id":room},agent=post("admin_add",{
        "id":"outside-type","display_name":"An outside agent","agent_type":"grokbot"})["token"],want=404)
    sidebar_tap(page,q(".room-link").filter(has_text="Type test"))
    q("#peek-mobile").tap()
    badges = q("#room-participants .people-agent-type")
    expect(badges).to_have_text(["未指定","Gemini"])
    expect(badges.nth(1).locator("use")).to_have_attribute("href", "#agent-type-gemini")
    assert not errors,errors

if __name__ == "__main__":
    run(exercise,"AI types, unsupported methods, and unchanged existing access")
