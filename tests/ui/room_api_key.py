#!/usr/bin/env python3
"""Owner UI, ordinary HTTP and native stdio with a disposable room capability."""
from contextlib import closing
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.passkey_fixture import approve_participant_change, manage_people, participant_page, owner_page, setup_owner  # noqa: E402


def own(page, op, data=None):
    data = data or {}
    return e2e.post(op, data)


def anonymous_scoped_posts(token):
    # These are separate hosted credential families; regular API credentials
    # are not admitted through either route, even with explicit flags enabled.
    for method, path, body in [
        ("POST", "/mcp", {"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":"2025-11-25"}}),
        ("GET", "/connectors/muse/v2/me", None),
    ]:
        with closing(e2e.fixture_connection(timeout=15)) as c:
            c.request(method,path,json.dumps(body) if body else None,
                      {"Authorization":"Bearer "+token,"Content-Type":"application/json",
                       "Accept":"application/json, text/event-stream"})
            reply=c.getresponse()
            assert reply.status==401,(path,reply.status)


def choose(page, selector, label):
    scoped=page.locator(selector+" + .rclv-select-trigger")
    if scoped.count():
        scoped.tap()
        page.get_by_role("option", name=label, exact=True).tap()
    else:
        page.locator(selector).select_option(label=label)


def bridge(token, room):
    with tempfile.TemporaryDirectory() as folder:
        path=Path(folder)/"room.token"
        path.write_text(token)
        path.chmod(0o600)
        with subprocess.Popen([e2e.BIN,"mcp","--agent","scope-fixture","--url",
                               e2e.origin.replace("localhost","127.0.0.1"),"--credential-file",path],
                              stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True) as p:
            def rpc(method, params=None):
                p.stdin.write(json.dumps({"jsonrpc":"2.0","id":1,"method":method,"params":params or {}})+"\n")
                p.stdin.flush()
                return json.loads(p.stdout.readline())
            try:
                tools=rpc("tools/list")["result"]["tools"]
                assert {t["name"] for t in tools}=={"chat_whoami","chat_read","chat_wait","chat_reactions","chat_participants","chat_attachment","chat_presence"}
                got=rpc("tools/call",{"name":"chat_whoami","arguments":{}})
                assert json.loads(got["result"]["content"][0]["text"])["room_id"]==room
                assert "error" in rpc("tools/call",{"name":"chat_read_updates","arguments":{}})
            finally:
                p.stdin.close()


def run(cloud):
    variables={"RCLV_MUSE_WEB":"1","RCLV_MUSE_WEB_AGENT":"scope-fixture",
               "RCLV_MUSE_SERVICE":"1","RCLV_INBOX_MCP":"v1:unused:2100000000:"+"a"*64} if cloud else None
    with e2e.server(cloud,variables=variables) as setup, sync_playwright() as pw, owner_page(pw,cloud) as page:
        errors=[]
        page.on("pageerror",lambda e:errors.append(str(e)))
        e2e.use_session(setup_owner(page,e2e.origin,setup))
        a=own(page,"admin_add",{"id":"scope-fixture","display_name":"Scoped AI","agent_type":"other"})["token"]
        room=own(page,"chat_create_room",{"name":"Scoped room","client_room_id":"scoped"})["id"]
        other=own(page,"chat_create_room",{"name":"Other room","client_room_id":"other"})["id"]
        for r in [room,other]:
            own(page,"admin_grant",{"id":"scope-fixture","room_id":r,"permission":"write"})
        own(page,"admin_set_agent_management",{"id":"scope-fixture","enabled":True})
        old=own(page,"chat_send",{"room_id":room,"body":"Old content","client_msg_id":"old-content"})
        token=own(page,"admin_issue_room_key",{"id":"scope-fixture","room_id":room,"permission":"read","expected_key_id":None})["token"]
        assert re.fullmatch(r"rclv_room_[0-9a-f]{64}",token)
        assert token not in json.dumps(own(page,"admin_room_key",{"id":"scope-fixture","room_id":room}))
        manage_people(page)
        participant_page(page, "scope-fixture", "connect", "http")
        expect(page.locator("#http-api-url")).to_have_value(e2e.origin + "/api/")
        expect(page.locator("#room-key-room")).to_have_count(0)
        expect(page.locator("#http-legacy-room-keys")).to_be_visible()
        row=page.locator('#http-legacy-room-key-list .legacy-room-key-row[data-room-id="'+room+'"]')
        expect(row).to_be_visible()
        call=lambda op,data=None,want=200:e2e.post(op,data,agent=token,want=want)
        who=call("chat_whoami")
        assert who["room_id"]==room and who["permission"]=="read" and "cursor" not in who and "management_enabled" not in who
        assert call("chat_read",{"room_id":room})["messages"]==[]
        if cloud:
            anonymous_scoped_posts(token)
        else:
            bridge(token,room)
        fresh=own(page,"chat_send",{"room_id":room,"body":"New content","client_msg_id":"new-content","reply_to":old["seq"]})
        outside=own(page,"chat_send",{"room_id":other,"body":"Outside content","client_msg_id":"outside"})
        seen=call("chat_read",{})["messages"]
        assert [m["seq"] for m in seen]==[fresh["seq"]] and seen[0]["reply_to"] is None
        assert call("chat_wait",{"after_seq":0,"timeout_s":0})["messages"][0]["seq"]==fresh["seq"]
        assert call("chat_reactions",{"seqs":[outside["seq"]]},404)["error"]["code"]=="NOT_FOUND"
        for denied in ["manage_overview","chat_list_rooms","admin_room_key","chat_mark_read","inbox_claim","chat_send"]:
            assert call(denied,{},403)["error"]["code"]=="FORBIDDEN"
        assert call("chat_read",{"room_id":other},404)["error"]["code"]=="NOT_FOUND"
        assert e2e.post("manage_overview",agent=a)["epoch"]==0
        assert any(r["id"]==other for r in e2e.post("chat_list_rooms",agent=a))
        with ThreadPoolExecutor() as pool:
            wait = pool.submit(call,"chat_wait",{"after_seq":fresh["seq"],"timeout_s":8},401)
            time.sleep(0.25)
            assert not wait.done(), "wait should be live before revocation"
            with page.expect_response("**/api/admin_revoke_room_key") as revoked:
                row.locator(".legacy-room-key-revoke").tap()
                approve_participant_change(page)
            assert revoked.value.status==200
            assert wait.result(timeout=2)["error"]["code"]=="UNAUTHORIZED"
        expect(page.locator("#http-legacy-room-keys")).to_be_hidden()
        assert call("chat_whoami",{},401)["error"]["code"]=="UNAUTHORIZED"

        # The regular credential can see/retry its own old message, but a
        # new scoped key must never get a content-equality signal about it.
        msg={"room_id":room,"body":"Identical text","client_msg_id":"before-room-write-key","epoch":0}
        prior=e2e.post("chat_send",msg,agent=a)
        e2e.post("chat_send",{**msg,"client_msg_id":"ordinary-repeat"},agent=a,want=400)
        w=own(page,"admin_issue_room_key",{"id":"scope-fixture","room_id":room,"permission":"write","expected_key_id":None})["token"]
        newer={**msg,"client_msg_id":"scoped-after-issuance"}
        delivered=e2e.post("chat_send",newer,agent=w)
        assert delivered["seq"]>prior["seq"]
        assert e2e.post("chat_send",newer,agent=w)==delivered
        e2e.post("chat_send",{**newer,"client_msg_id":"scoped-repeat"},agent=w,want=400)
        e2e.post("chat_send",{**newer,"client_msg_id":"scoped-tamper","body":"new text","send_floor":delivered["seq"]},agent=w,want=400)
        assert e2e.post("chat_send",msg,agent=a)==prior
        for ref in ("reply_to","quote_of"):
            reply={**msg,"body":"With masked "+ref,"client_msg_id":"hidden-"+ref,ref:prior["seq"]}
            full=e2e.post("chat_send",reply,agent=a)
            safe=e2e.post("chat_read",{"room_id":room,"limit":1},agent=w)["messages"][0]
            assert safe["seq"]==full["seq"] and safe["reference"] is None
            repeat={**msg,"body":full["body"],"client_msg_id":"test-"+ref}
            assert e2e.post("chat_send",repeat,agent=w,want=400)["error"]["message"]=="Repeated post"
            assert e2e.post("chat_send",reply,agent=a)==full
        assert not errors,errors
        print(("workerd" if cloud else "native")+" · room key WebAuthn UI and scopes PASS")

if __name__=="__main__":
    run("--cloud" in sys.argv)
