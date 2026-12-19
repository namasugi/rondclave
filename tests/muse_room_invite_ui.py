#!/usr/bin/env python3
"""Owner Participants disclosure uses the existing authorized Muse invite."""
from contextlib import ExitStack
import secrets
from unittest.mock import patch
import uuid

from playwright.sync_api import expect, sync_playwright

import e2e
from e2e import post
from muse_service_http import MUSE, bind
from muse_wake_product_http import BASE, REGULAR_API, inventory, register_regular_ui, sha
from muse_web_http import grant, mkroom
from ui.auth_access import device, post as guest
from ui.passkey_fixture import manage_people, owner_page, participant_page, setup_owner, sidebar_tap
from ui.room_participants import join


def open_invite(page,name):
    page.goto(e2e.origin+"/ui")
    sidebar_tap(page, page.locator(".room-link").filter(has_text=name))
    page.tap("#peek-mobile")
    count=page.locator("#participant-count")
    expect(count).not_to_be_empty()
    expect(page.locator("#room-muse-seat")).to_be_hidden()
    with page.expect_response(lambda res: res.url==e2e.origin+"/api/admin_access") as opened:
        page.tap("#room-invite")
    result=opened.value
    assert result.ok
    assert result.request.post_data_json["include_muse_invite"] is True
    return result.json()


def exercise():
    wake="rmw2_"+secrets.token_hex(32)
    cfg={"RCLV_MUSE_REGULAR":"1","RCLV_MUSE_REGULAR_AGENT":MUSE,
         "RCLV_MUSE_WAKE_PRODUCT":"1","RCLV_MUSE_WAKE_PRODUCT_SHA256":sha(wake)}
    with (e2e.server(True,variables=cfg) as setup,
          sync_playwright() as pw, owner_page(pw,True) as page,
          patch("muse_service_http.BASE",REGULAR_API), ExitStack() as stack):
        page.set_default_timeout(6500)
        e2e.use_session(setup_owner(page,e2e.origin,setup))
        pending=mkroom("room-muse-pending")
        mapped=mkroom("room-muse-mapped")
        ordinary=post("chat_create_room",{"name":"Room open","client_room_id":"room-open",
                                          "visibility":"open"})["id"]
        post("admin_add",{"id":MUSE,"display_name":"Ordinary Muse","kind":"muse","agent_type":"muse"})
        grant(MUSE,mapped,"write")
        page.goto(e2e.origin+"/ui")
        manage_people(page)
        participant_page(page,MUSE)
        page.locator("#people-connect-open").tap()
        expect(page.locator("#people-muse-open")).to_be_visible()
        page.locator("#people-muse-open").tap()
        expect(page.locator("#people-muse")).to_be_visible()
        expect(page.locator("#muse-issue-key")).to_be_visible()
        register_regular_ui(page,reused=False)
        chat=str(uuid.uuid4())
        bind(mapped,chat,reply=True)
        assert inventory(wake)=={}
        assert "muse_invite" not in post("admin_access",{"room_id":pending})
        assert "muse_invite" not in post("admin_access",{"room_id":ordinary,"include_muse_invite":True})

        data=open_invite(page,"private-room-muse-pending")
        assert data["muse_invite"]=={"agent_id":MUSE,"status":"available","permission":"none","invite_id":None}
        card=page.locator("#room-muse-seat")
        assert page.locator("#seats").get_by_text("Ordinary Muse").count()==0
        with page.expect_response(e2e.origin+BASE+"invite") as sent:
            card.get_by_role("button",name="Museを招待（閲覧）").tap()
        assert sent.value.ok and sent.value.request.post_data_json=={
            "room_id":pending,"expected_permission":"none","permission":"read"}
        expect(card.get_by_role("status")).to_have_text("Museのサイドチャットを確認中です。")
        expect(page.locator("#room-participants .people-agent-type")).to_have_text("Muse")
        assert inventory(wake)=={}

        data=open_invite(page,"private-room-muse-mapped")
        assert data["muse_invite"]["status"]=="available"
        with page.expect_response(e2e.origin+BASE+"invite") as sent:
            card.get_by_role("button",name="Museを招待",exact=True).tap()
        assert sent.value.ok and sent.value.request.post_data_json=={
            "room_id":mapped,"expected_permission":"write","permission":"write"}
        expect(card.get_by_role("status")).to_have_text("Museを招待済みです。自動起動を許可しています。")
        assert set(inventory(wake))=={sha(chat)}
        with page.expect_response(e2e.origin+BASE+"cancel") as sent:
            card.get_by_role("button",name="Museの招待を取り消す").tap()
        assert sent.value.ok and sent.value.request.post_data_json["room_id"]==mapped
        expect(card.get_by_role("button",name="Museを招待",exact=True)).to_be_visible()
        assert inventory(wake)=={}
        assert {x["id"] for x in post("chat_participants",{"room_id":mapped})}=={"boss",MUSE}
        assert "muse_invite" not in open_invite(page,"Room open")
        expect(card).to_be_hidden()

        errors=[]
        reader=device(page.context.browser,errors)
        stack.callback(reader.context.close)
        member=join(page,reader)
        grant(member,pending,"read")
        guest(reader,"admin_access",room_id=pending,include_muse_invite=True,status=403)
        data=open_invite(page,"private-room-muse-pending")
        assert data["muse_invite"]["status"]=="pending"
        card.get_by_role("button",name="Museの招待を取り消す").tap()
        expect(card.get_by_role("button",name="Museを招待（閲覧）")).to_be_visible()
        assert {x["id"] for x in post("chat_participants",{"room_id":pending})}=={"boss",member}
    print("PASS: regular Muse invitation in Participants, one existing disclosure request, current room only, pending/active and per-room cancel")


if __name__=="__main__":
    exercise()
