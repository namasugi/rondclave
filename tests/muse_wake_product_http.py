#!/usr/bin/env python3
"""Normal Muse invite + one multi-table WSS on disposable local Workerd."""
from contextlib import closing
import hashlib
import json
from pathlib import Path
import secrets
import ssl
import tempfile
from unittest.mock import patch
import uuid

from playwright.sync_api import expect, sync_playwright
from websockets.exceptions import ConnectionClosed, InvalidStatus
from websockets.sync.client import connect

import e2e
from e2e import post
from muse_service_http import MUSE, bind, call as v2, check, register, seen_counts
from muse_web_http import grant, mkroom, send
from ui.passkey_fixture import login_owner, owner_page, setup_owner

BASE="/connectors/muse/wake/v2/"
REGULAR="/connectors/muse/regular/"
REGULAR_API=REGULAR+"v2/"

def sha(s):
    return hashlib.sha256(s.encode()).hexdigest()

def request(path, *, key=None, json_data=None, pins=None, want=200):
    h={}
    if key: h["Authorization"]="Bearer "+key
    if json_data is not None: h["Content-Type"]="application/json"
    if pins:
        h.update({"X-Rondclave-Wake-Channel":pins[0],"X-Rondclave-Wake-Chat":pins[1]})
    with closing(e2e.fixture_connection(8)) as conn:
        conn.request("POST" if json_data is not None else "GET",BASE+path,
                     json.dumps(json_data) if json_data is not None else None,h)
        res=conn.getresponse()
        body=res.read()
        assert res.status==want,(path,res.status,want)
        assert res.getheader("Cache-Control")=="no-store"
        assert not res.getheader("X-Rondclave-Muse-Wake-ABI")
        return json.loads(body)

def inventory(key):
    result=request("routes",key=key)
    assert set(result)=={"routes"}
    for row in result["routes"]:
        assert set(row)=={"channel_id","invite_id","side_chat_hash"}
    return {v["side_chat_hash"]:v for v in result["routes"]}

def wire(*rows):
    return ",".join(".".join(r[key] for key in ("channel_id","side_chat_hash","invite_id")) for r in rows)

def socket(key,pins):
    assert e2e.origin==f"https://localhost:{e2e.port}"
    return connect(f"wss://localhost:{e2e.port}"+BASE+"listen",
                   ssl=ssl._create_unverified_context(), # disposable loopback only
                   proxy=None,compression=None,max_size=1024,
                   additional_headers={"Authorization":"Bearer "+key,"X-Rondclave-Wake-Routes":pins},
                   open_timeout=5,close_timeout=1)

def quiet(ws):
    try:
        ws.recv(timeout=1.35)
    except TimeoutError:
        return
    raise AssertionError("Unexpected notification")

def failed_socket(key,pins,want):
    try:
        with socket(key,pins):
            raise AssertionError("Unexpected upgraded connection")
    except InvalidStatus as e:
        assert e.response.status_code==want,(e.response.status_code,want)

def notice(ws,route):
    event=json.loads(ws.recv(timeout=6))
    assert set(event)=={"type","agent_id","channel_id","batch_id","invite_id"}
    assert event["type"]=="inbox.ready" and event["agent_id"]==MUSE
    assert event["channel_id"]==route["channel_id"] and event["invite_id"]==route["invite_id"]
    return {k:event[k] for k in ("channel_id","batch_id","invite_id")}

def ui(page, room, role):
    return page.locator("li").filter(has=page.get_by_role("heading",name="private-"+room)).get_by_role("button",name=role,exact=True)

def register_regular_ui(page, *, reused):
    path=e2e.origin+REGULAR+"service"
    assert page.goto(path).status==200
    assert page.locator("html").get_attribute("data-muse-connector")=="regular"
    assert page.locator("html").get_attribute("data-muse-wake") in ("normal","lazy")
    with page.expect_response(e2e.origin+REGULAR_API+"owner/register-connection") as observed:
        page.locator("#issue-key").click()
    reply=observed.value
    assert reply.status==200 and reply.request.header_value("Origin")==e2e.origin
    result=reply.json()
    assert result["wake_registered"] is True and result["reused"] is reused
    assert type(result["expires"]) is int
    expect(page.locator("#key-state")).to_have_attribute("data-active","true")
    if reused:
        assert set(result)=={"wake_registered","reused","expires"}
        expect(page.locator("#handoff")).to_be_hidden()
    else:
        assert set(result)=={"wake_registered","reused","expires","key","version"}
        expect(page.locator("#copy-key")).to_be_visible()
    return result.get("key")


def run():
    with (tempfile.TemporaryDirectory(prefix="muse-product-") as tmp,
          sync_playwright() as pw, owner_page(pw,True) as page,
          patch("muse_service_http.BASE",REGULAR_API)):
        port=e2e.free_port()
        state=Path(tmp)/"state"
        def same():
            return patch.object(e2e,"free_port",side_effect=[port,e2e.free_port()])
        key="rmw2_"+secrets.token_hex(32)
        with same(), e2e.server(True,persist=state) as setup:
            e2e.use_session(setup_owner(page,e2e.origin,setup))
            a,b,c,d=[mkroom(n) for n in ("normal-a","normal-b","normal-c","normal-d")]
            post("admin_add",{"id":MUSE,"display_name":"Product Muse","kind":"muse"})
            for room in (a,b,c):
                grant(MUSE,room,"read")
            post("admin_inbox",{"id":MUSE,"enabled":True,"rooms":[a,b,c],
                                "mode":"poll","batch_delay_s":1,"max_per_minute":3})
            request("routes",key=key,want=404)
        cfg={"RCLV_MUSE_REGULAR":"1","RCLV_MUSE_REGULAR_AGENT":MUSE,
             "RCLV_MUSE_WAKE_PRODUCT":"1","RCLV_MUSE_WAKE_PRODUCT_SHA256":sha(key)}
        with same(), e2e.server(True,persist=state,variables=cfg):
            e2e.use_session(login_owner(page,e2e.origin))
            vc=register()
            ca,cb,cc,cd=(str(uuid.uuid4()) for _ in range(4))
            for room,ch in ((a,ca),(b,cb),(c,cc)):
                bind(room,ch)
            route_a=check(vc,ca)
            send(a,"Before normal app registration")
            request("routes",key=key,want=401)
            assert register_regular_ui(page,reused=True) is None
            assert check(vc,ca)==route_a
            cdpt=page.context.new_cdp_session(page)
            cdpt.send("Emulation.setScriptExecutionDisabled",{"value":True})
            assert page.goto(e2e.origin+BASE+"settings").status==200
            assert inventory(key)=={}
            assert request("routes",key=vc,want=401)
            for name in ("normal-a","normal-b"):
                ui(page,name,"Museを招待").click()
            active=inventory(key)
            assert set(active)=={sha(ca),sha(cb)}
            ma,mb=active[sha(ca)],active[sha(cb)]
            assert ma["invite_id"]!=mb["invite_id"]
            assert request("match",key=key,pins=(ma["channel_id"],sha(ca)))=={"matched":True}
            request("match",key=key,pins=(ma["channel_id"],sha(cb)),want=401)
            failed_socket(key,wire(ma,ma),400)
            failed_socket(vc,wire(ma,mb),401)
            with socket(key,wire(ma,mb)) as ws:
                assert ws.ping().wait(2)
                send(c,"Generic grant plus V2 mapping do not activate automatic wake")
                quiet(ws)
                ma_post=send(a,"First authorized ordinary room")
                claim_a=notice(ws,ma)
                assert seen_counts(a,ma_post["seq"])==[0]
                request("authorize",key=key,json_data=claim_a|{"invite_id":mb["invite_id"]},want=401)
                assert request("authorize",key=key,json_data=claim_a)=={"authorized":True,"side_chat_hash":sha(ca)}
                request("authorize",key=key,json_data=claim_a,want=409)
                ui(page,"normal-a","Museの招待を取り消す").click()
                assert set(inventory(key))=={sha(cb)}
                assert check(vc,ca)==route_a # independently granted V2 retained
                request("authorize",key=key,json_data=claim_a,want=401)
                send(a,"Cancelled room no longer forwarded")
                quiet(ws)
                send(b,"Other explicitly invited table still uses the same socket")
                claim_b=notice(ws,mb)
                assert request("authorize",key=key,json_data=claim_b)=={"authorized":True,"side_chat_hash":sha(cb)}
            failed_socket(key,wire(ma),401)
            ui(page,"normal-d","Museを招待（閲覧）").click()
            expect(page.get_by_text("紐づけ待ち。既存チャットならMuseの連携設定で確認できます。")).to_be_visible()
            assert set(inventory(key))=={sha(cb)}
            send(d,"Between invite and an authoritative V2 mapping")
            bind(d,cd)
            fresh=inventory(key)
            assert set(fresh)=={sha(cb),sha(cd)}
            md=fresh[sha(cd)]
            with socket(key,wire(mb,md)) as ws:
                quiet(ws)
                send(d,"New map activated by original invite, no second wake switch")
                hit=notice(ws,md)
                assert request("authorize",key=key,json_data=hit)=={"authorized":True,"side_chat_hash":sha(cd)}
            grant(MUSE,d,"none")
            assert set(inventory(key))=={sha(cb)}
            grant(MUSE,d,"read")
            assert set(inventory(key))=={sha(cb)}
    print("PASS: real Workerd/Chrome app consent; one socket for multiple explicit invites; latest exact route only; individual revoke; pending binding")

if __name__=="__main__":
    run()
