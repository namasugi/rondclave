#!/usr/bin/env python3
"""Local Workerd+real Chrome native owner form. No live credentials or SDK."""
from contextlib import closing
import hashlib
import json
import re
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
from muse_service_http import MUSE, bind, check, register, call as v2, read_settings, seen_counts
from muse_web_http import grant, mkroom, send
from ui.passkey_fixture import login_owner, manage_people, owner_page, participant_page, setup_owner

BASE = "/connectors/muse/wake/v1/"
def sha(s):
    return hashlib.sha256(s.encode()).hexdigest()

def call(op, *, key=None, data=None, owner=False, want=200, origin=None, pins=None):
    headers = {}
    if owner:
        headers.update(Cookie=e2e.cookie, Origin=origin or e2e.origin)
    if key is not None:
        headers["Authorization"] = "Bearer "+key
    if pins is not None:
        headers["X-Rondclave-Wake-Channel"],headers["X-Rondclave-Wake-Chat"]=pins
    if data is not None:
        headers["Content-Type"] = "application/json"
    elif op not in ("settings","match"):
        headers["Content-Type"] = "application/x-www-form-urlencoded"
    with closing(e2e.fixture_connection(6)) as conn:
        conn.request("GET" if op in ("settings","match") else "POST",BASE+op,
                     json.dumps(data) if data is not None else None,headers)
        res=conn.getresponse()
        raw=res.read()
        assert res.status == want,(op,res.status,want,raw[:160])
        assert res.getheader("Cache-Control") == "no-store"
        assert not res.getheader("X-Rondclave-Muse-Wake-ABI")
        return json.loads(raw) if (res.getheader("Content-Type") or "").startswith("application/json") else raw

def socket(key):
    assert e2e.origin == f"https://localhost:{e2e.port}"
    return connect("wss://localhost:"+str(e2e.port)+BASE+"listen",
                   ssl=ssl._create_unverified_context(),  # disposable loopback cert only
                   proxy=None,compression=None,open_timeout=5,close_timeout=1,
                   additional_headers={"Authorization":"Bearer "+key})

def closed(key, code):
    try:
        with socket(key):
            raise AssertionError("Unexpected WebSocket")
    except InvalidStatus as e:
        assert e.response.status_code == code,(e.response.status_code,code)

def quiet(ws, seconds=1.4):
    try:
        ws.recv(timeout=seconds)
    except TimeoutError:
        return
    raise AssertionError("Unexpected event")

def no_further_access(ws):
    # Some Workerd builds detach an upgraded socket only at its next
    # I/O boundary. Deny fresh auth and guarantee no event on old sockets.
    try:
        ws.recv(timeout=1.5)
    except TimeoutError:
        return
    except ConnectionClosed as e:
        assert e.rcvd and e.rcvd.code==4001
        return
    raise AssertionError("Old socket received a notice after revocation")

def event(ws):
    x=json.loads(ws.recv(timeout=6))
    assert set(x)=={"type","agent_id","channel_id","batch_id"} and x["agent_id"]==MUSE and x["type"]=="inbox.ready"
    assert all(len(x[f])==64 for f in ("channel_id","batch_id"))
    return {f:x[f] for f in ("channel_id","batch_id")}

def run():
    with (tempfile.TemporaryDirectory(prefix="muse-wake-test-") as tmp,
          sync_playwright() as pw, owner_page(pw, True) as page):
        state=Path(tmp)/"state"
        port=e2e.free_port()
        def same():
            return patch.object(e2e,"free_port",side_effect=[port,e2e.free_port()])
        key="rmw1_"+secrets.token_hex(32)
        with same(), e2e.server(True,persist=state) as code:
            e2e.use_session(setup_owner(page,e2e.origin,code))
            room,other=mkroom("muse-wake"),mkroom("neighbor")
            post("admin_add",{"id":MUSE,"display_name":"Test Muse","agent_type":"muse"})
            grant(MUSE,room); grant(MUSE,other)
            baseline=post("admin_inbox",{"id":MUSE,"enabled":True,"rooms":[room],"mode":"poll",
                                         "batch_delay_s":1,"max_per_minute":3})
            assert baseline["batch_delay_s"]==1
            call("settings",want=404)
            closed(key,404)
        chat=str(uuid.uuid4())
        vars={"RCLV_MUSE_WEB":"1","RCLV_MUSE_WEB_AGENT":MUSE,"RCLV_MUSE_WEB_ROOM":room,
              "RCLV_MUSE_SERVICE":"1","RCLV_MUSE_WAKE_SHA256":sha(key),
              "RCLV_MUSE_WAKE_CHAT_SHA256":sha(chat)}
        # Same route and valid wake key, but a different approved private chat.
        with same(), e2e.server(True,persist=state,variables=vars|{"RCLV_MUSE_WAKE_CHAT_SHA256":sha(str(uuid.uuid4()))}):
            e2e.use_session(login_owner(page,e2e.origin))
            v2_key=register()
            bind(room,chat,reply=True)
            call("match",key=key,pins=("0"*64,sha(chat)),want=401)
            call("register",owner=True,want=409)
            closed(key,401)
            assert v2("me",key=v2_key)=={"authenticated":True}
        with same(), e2e.server(True,persist=state,variables=vars):
            e2e.use_session(login_owner(page,e2e.origin))
            owner_page_bytes=call("settings",owner=True)
            assert "自動起動は無効です。" in owner_page_bytes.decode()
            # The stock one-room scope and real V2 side chat exist, but no
            # wake consent. Do not present the v1 trial in normal settings.
            agent = next(row for row in post("admin_agents") if row["id"]==MUSE)
            assert agent["connection_host"]["muse"] is True and "muse_wake" not in agent["connection_host"]
            manage_people(page, method="click")
            participant_page(page,MUSE,"connect",method="click")
            methods = page.locator("#people-connect")
            expect(methods.locator('#people-muse-open')).to_be_visible()
            methods.locator('#people-muse-open').click()
            expect(methods.locator('#people-muse')).to_be_visible()
            expect(methods.locator('a[href^="/connectors/muse/wake/"],[data-connection="muse_wake"]')).to_have_count(0)
            channel=re.search(rb'id="wake-channel-id">([a-f0-9]{64})</code>',owner_page_bytes).group(1).decode()
            assert call("match",key=key,pins=(channel,sha(chat)))=={"matched":True}
            call("match",key=key,want=401)
            call("match",key=key,pins=("0"*64,sha(chat)),want=401)
            call("match",key=key,pins=(channel,sha(str(uuid.uuid4()))),want=401)
            call("match",key=v2_key,pins=(channel,sha(chat)),want=401)
            route=check(v2_key,chat,reply=True)
            orig=read_settings(MUSE)
            old=send(room,"Existing V2 backlog before owner wake consent")
            call("settings",want=401)
            call("register",owner=True,want=403,origin="https://other.invalid")
            call("register",owner=True,want=400,data={})
            closed(key,401)
            cdp=page.context.new_cdp_session(page)
            cdp.send("Emulation.setScriptExecutionDisabled",{"value":True})
            assert page.goto(e2e.origin+BASE+"settings").status==200
            with page.expect_response(e2e.origin+BASE+"register") as approval:
                page.get_by_role("button",name="この部屋で自動起動を許可").click()
            answer=approval.value
            assert answer.status==200 and answer.request.is_navigation_request()
            assert answer.request.header_value("Origin")==e2e.origin and not answer.request.post_data
            expect(page.get_by_role("status")).to_have_text("自動起動は有効です。")
            for inappropriate in (v2_key,"rmw1_"+secrets.token_hex(32)):
                closed(inappropriate,401)
            v2("me",key=key,want=401)
            post("chat_whoami",agent=key,want=401)
            with socket(key) as ws:
                assert ws.ping().wait(2)
                quiet(ws)  # pre-consent backlog does not wake
                send(other,"Different table, previously granted")
                quiet(ws)
                live=send(room,"Normal message without a synthetic marker")
                authorized=event(ws)
                assert seen_counts(room,old["seq"],live["seq"])==[0,0]
                quiet(ws,.5)
            with socket(key) as ws:
                assert event(ws)==authorized  # durable reoffer, not more privilege
                call("authorize",key=key,data=authorized|{"channel_id":"0"*64},want=409)
                assert call("authorize",key=key,data=authorized)=={"authorized":True,"side_chat_hash":sha(chat)}
                call("authorize",key=key,data=authorized,want=409)
                quiet(ws)
                assert seen_counts(room,old["seq"],live["seq"])==[0,0]
                assert check(v2_key,chat,reply=True)==route and read_settings(MUSE)==orig
            def finish_earliest(seq, label):
                run={**route,"run_id":label}
                job=v2("pull",run,key=v2_key)
                assert job["page"]["messages"][0]["seq"]==seq
                done=dict(run,batch_id=job["batch_id"],claim_id=job["claim_id"],receipt=job["page"]["receipt"])
                assert v2("finish",done,key=v2_key)["status"]=="finished"

            # No receiver socket exists at the time this distinct batch is
            # created. Keep it separate from reoffer of a previously seen ID.
            finish_earliest(old["seq"],"ordinary-v2-retains-old-backlog")
            finish_earliest(live["seq"],"ordinary-v2-retains-new-post")
            missed=send(room,"Ordinary eligible post created without any receiver")
            with socket(key) as ws:
                catch_up=event(ws)
                assert catch_up["channel_id"]==authorized["channel_id"] and catch_up["batch_id"]!=authorized["batch_id"]
                assert call("authorize",key=key,data=catch_up)=={"authorized":True,"side_chat_hash":sha(chat)}
                call("authorize",key=key,data=catch_up,want=409)
                assert seen_counts(room,missed["seq"])==[0]
                quiet(ws,.5)
                # Owner button revokes only launcher, preserving existing V2.
                with page.expect_response(e2e.origin+BASE+"revoke") as revoked:
                    page.get_by_role("button",name="自動起動をオフ").click()
                assert revoked.value.status==200
                send(room,"Ordinary message after owner wake revocation")
                no_further_access(ws)
            closed(key,401)
            call("authorize",key=key,data=authorized,want=401)
            assert check(v2_key,chat,reply=True)==route and read_settings(MUSE)==orig
            finish_earliest(missed["seq"],"ordinary-v2-still-unchanged")
            # Re-register after independently preserving the V2 route. Loss
            # of the underlying grant disconnects and denied key stays denied.
            with page.expect_response(e2e.origin+BASE+"register") as once_more:
                page.get_by_role("button",name="この部屋で自動起動を許可").click()
            assert once_more.value.status==200
            with socket(key) as ws:
                grant(MUSE,room,"none")
                send(room,"Ordinary message after explicit underlying grant removal")
                no_further_access(ws)
            grant(MUSE,room)
            closed(key,401)
    print("PASS: native passkey consent, genuine WSS, ordinary private wake, offline catch-up, once-only opaque authorization, V2 retained, fail-closed revoke")

if __name__=="__main__":
    run()
