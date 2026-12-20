#!/usr/bin/env python3
"""Remote MCP: authentic owner UI and distinct AI connections on disposable workerd."""
from concurrent.futures import ThreadPoolExecutor
import asyncio
import json
import os
from pathlib import Path
import ssl
import subprocess
import tempfile
import re
import sys
import time
from itertools import count

from playwright.sync_api import expect, sync_playwright

from chat_features import e2e
from inbox_http import request
from ui.passkey_fixture import manage_people, participant_page, owner_page, setup_owner


async def sdk_check(key):
    import httpx
    from mcp import ClientSession
    from mcp.client.streamable_http import streamable_http_client

    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    tls.load_verify_locations(cadata=ssl.get_server_certificate(("localhost", e2e.port), timeout=5))
    async with httpx.AsyncClient(verify=tls, trust_env=False, timeout=10,
                                 headers={"Authorization":"Bearer "+key}) as client:
        async with streamable_http_client(e2e.origin + "/mcp", http_client=client) as (rx, tx, session_id):
            async with ClientSession(rx,tx) as session:
                hello = await session.initialize()
                assert hello.serverInfo.name == "rondclave" and session_id() is None
                assert "chat_send" in {tool.name for tool in (await session.list_tools()).tools}
                who = await session.call_tool("chat_whoami", {})
                assert not who.isError and json.loads(who.content[0].text)["id"]=="beta"
    print("PASS: upstream MCP SDK initialize/list/call over HTTPS")


def client_check(key):
    # Disposable homes, only the fixture TLS certificate and bearer, no real
    # client login, global configuration, or model invocation.
    with tempfile.TemporaryDirectory(prefix="rclv-mcp-client-") as path:
        home=Path(path)
        for subdir in ("claude","codex","config"):
            (home/subdir).mkdir(mode=0o700)
        ca=home/"fixture.pem"
        ca.write_text(ssl.get_server_certificate(("localhost",e2e.port),timeout=5))
        env=dict(os.environ, HOME=path, CODEX_HOME=str(home/"codex"), CLAUDE_CONFIG_DIR=str(home/"claude"),
                 XDG_CONFIG_HOME=str(home/"config"), NODE_EXTRA_CA_CERTS=str(ca),
                 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1", DISABLE_TELEMETRY="1",
                 DISABLE_AUTOUPDATER="1", RCLV_TEST_MCP_KEY=key)
        for name in ("ANTHROPIC_API_KEY","ANTHROPIC_AUTH_TOKEN","OPENAI_API_KEY","CLAUDE_CODE_OAUTH_TOKEN"):
            env.pop(name, None)
        def cli(*cmd):
            reply=subprocess.run(cmd,env=env,cwd=path,capture_output=True,text=True,timeout=45)
            assert reply.returncode==0,(cmd[0],cmd[1:3],reply.stderr.replace(key,"[redacted]"))
            return reply.stdout
        cli("codex","mcp","add","rclv_fixture","--url",e2e.origin+"/mcp","--bearer-token-env-var","RCLV_TEST_MCP_KEY")
        codex=cli("codex","mcp","get","rclv_fixture","--json")
        assert "RCLV_TEST_MCP_KEY" in codex and key not in codex
        cli("claude","mcp","add","--transport","http","--scope","user","rclv_fixture",e2e.origin+"/mcp",
            "--header","Authorization: Bearer "+key)
        found=cli("claude","mcp","list")
        assert "rclv_fixture" in found and "Connected" in found and key not in found,found.replace(key,"[redacted]")
    print("PASS: installed Claude Code connects, installed Codex accepts bearer-env config")


def exercise(page, session, cloud):
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    e2e.use_session(session)
    post = e2e.post
    agent = lambda id: post("admin_add", {"id":id, "display_name":id.capitalize(),"agent_type":"codex"})["token"]
    room = lambda name: post("chat_create_room", {"name":name, "client_room_id":name})["id"]
    alpha, beta, gamma, empty = [agent(i) for i in ("alpha","beta","gamma","empty")]
    left, right = [room(name) for name in ("Left board","Right board")]

    def grant(who, target, permission="write"):
        post("admin_grant", {"id":who, "room_id":target, "permission":permission})

    for who, target in (("alpha",left),("alpha",right),("beta",right),("gamma",right)):
        grant(who,target)

    manage_people(page)
    participant_page(page, "alpha", "connect")
    if not cloud:
        expect(page.locator("#people-remote-open")).to_be_hidden()
        post("admin_remote_mcp_key", {"id":"alpha"}, want=404)
        assert not errors, errors
        return

    page.locator("#people-remote-open").tap()
    expect(page.locator("#remote-mcp-keys")).to_be_visible()
    expect(page.locator("#remote-mcp-url")).to_have_value(e2e.origin + "/mcp")
    expect(page.locator("#remote-mcp-agent")).to_have_value("alpha")
    expect(page.locator("#remote-mcp-profile")).to_have_count(0)
    expect(page.locator("#remote-mcp-room")).to_have_count(0)
    expect(page.locator("#remote-mcp-permission")).to_have_count(0)
    marker = lambda target, content, **extra: post("chat_send", dict(room_id=target,body=content,client_msg_id=content,**extra))
    old = marker(left,"Before issued")
    with page.expect_response("**/api/admin_issue_remote_mcp_key") as saved:
        page.locator("#remote-mcp-issue").tap()
    assert saved.value.status == 200
    read = saved.value.json()
    assert read["key"]["profile"] == "chat"
    alpha_chat_key = read["token"]
    expect(page.locator("#remote-mcp-token")).to_have_value(alpha_chat_key)
    assert re.fullmatch("rm1_[a-f0-9]{140}", alpha_chat_key)
    assert read["key"]["expires_at"] - read["key"]["created_at"] == 180 * 86_400
    assert int(alpha_chat_key[68:80],16) == read["key"]["expires_at"]
    expect(page.locator("#remote-mcp-expiry")).to_be_visible()
    page.locator("#remote-mcp-dismiss").tap()
    expect(page.locator("#remote-mcp-token")).to_have_value("")
    assert alpha_chat_key not in json.dumps(post("admin_remote_mcp_key", {"id":"alpha"}))

    def issue(id, profile, expected=None, want=200, **args):
        return post("admin_issue_remote_mcp_key", dict(id=id,profile=profile,expected_key_id=expected,**args), want=want)

    issue("alpha","chat",want=409)
    post("chat_whoami",agent=alpha_chat_key,want=401)
    # Keep full legacy Profile::Room API coverage after verifying the simplified UI issues profile="chat".
    read = issue("alpha","room",read["key"]["key_id"],room_id=left,permission="read")
    key_alpha = read["token"]

    post("admin_set_agent_management",{"id":"beta","enabled":True})
    beta_issued = issue("beta","chat")
    beta_key = beta_issued["token"]
    # The selected provider is presentation only. Keep exercising the same
    # remote bearer below after a switch to a type that offers no new MCP keys.
    assert post("admin_set_agent_type",{"id":"beta","agent_type":"gemini",
        "expected_agent_type":"codex"})["agent_type"]=="gemini"
    if "--sdk" in sys.argv:
        with ThreadPoolExecutor(max_workers=1) as pool:
            pool.submit(lambda: asyncio.run(sdk_check(beta_key))).result(timeout=30)
    if "--clients" in sys.argv:
        client_check(beta_key)
    # An agent with 0 accessible rooms cannot issue an Inbox Remote MCP key.
    issue("empty","inbox",want=403)
    # Issuing Inbox key for gamma (which has room `right` and notifications OFF)
    # silently enables Inbox while keeping notifications_on == False.
    gamma_key = issue("gamma","inbox")["token"]
    assert post("admin_inbox",{"id":"gamma"})["notifications_on"] is False
    post("admin_remote_mcp_key", {"id":"alpha"},agent=beta,want=403)

    serial=count(1)
    def rpc(key, method, params=None, want=200, **opts):
        n=next(serial)
        frame={"jsonrpc":"2.0","id":n,"method":method,"params":params or {}}
        result=request(frame,key,want,**opts)
        if want==200:
            assert result["id"]==n
        return result

    def call(key, op, *, error=None, **args):
        result=rpc(key,"tools/call",{"name":op,"arguments":args})
        if error is not None and isinstance(error,int):
            assert result["error"]["code"]==error,result
            return None
        content=result["result"]
        assert content["isError"]==(error is not None),content
        data=json.loads(content["content"][0]["text"])
        if error:
            assert data["error"]["code"] == error,data
        return data

    def names(key):
        return {tool["name"] for tool in rpc(key,"tools/list")["result"]["tools"]}

    for key in (key_alpha,beta_key,gamma_key):
        for version in ("2025-03-26","2025-11-25","2026-07-28"):
            result=rpc(key,"initialize",{"protocolVersion":version})["result"]
            assert result["protocolVersion"]== (version if version != "2026-07-28" else "2025-11-25")
        request({"jsonrpc":"2.0","method":"notifications/initialized"},key,202)
        assert rpc(key,"ping",extra={"MCP-Protocol-Version":"2025-11-25"})["result"]=={}
        request(None,key,405,method="GET")
        request(None,key,405,method="DELETE")

    rpc(key_alpha,"ping",want=400,path="/mcp?token=ignored")
    rpc(key_alpha,"ping",want=400,extra={"Cookie":e2e.cookie})
    rpc(key_alpha,"ping",want=403,extra={"Origin":"https://other.example"})
    rpc(key_alpha,"ping",want=406,extra={"Accept":"text/event-stream"})
    rpc(alpha,"ping",want=404)
    rpc("rm1_" + "a"*140,"tools/list",want=401)
    request(b"{","rm1_"+"a"*140,401)

    ordinary = post("admin_issue_room_key",{"id":"alpha","room_id":left,"permission":"read","expected_key_id":None})
    rpc(ordinary["token"],"ping",want=404)
    post("admin_revoke_room_key",{"id":"alpha","room_id":left,"expected_key_id":ordinary["key"]["key_id"]})
    assert rpc(key_alpha,"ping")["result"]=={}

    assert names(key_alpha)=={"chat_whoami","chat_read","chat_wait","chat_reactions","chat_participants","chat_attachment","chat_presence"}
    assert {"chat_list_rooms","chat_read_updates","chat_mark_read","chat_create_room","chat_send","chat_attachment","inbox_claim","inbox_page","inbox_finish","inbox_wait","inbox_close"} <= names(beta_key)
    assert all(op.startswith(("chat_","inbox_")) for op in names(beta_key))
    assert names(gamma_key)=={"chat_whoami","chat_presence","inbox_claim","inbox_page","inbox_finish","inbox_wait","inbox_close"}

    with ThreadPoolExecutor() as pool:
        running = [(identity,profile,pool.submit(call,key,"chat_whoami"))
                   for identity,key,profile in (("alpha",key_alpha,"room"),("beta",beta_key,"chat"),("gamma",gamma_key,"inbox"))]
        for identity, profile, found in running:
            who=found.result(timeout=3)
            assert who["id"]==identity and who["mcp_profile"]==profile and "management_enabled" not in who
        assert call(beta_key,"chat_whoami")["inbox_supported"] is True
    for key in (key_alpha, beta_key, gamma_key):
        for op in ("manage_overview","admin_agents","admin_control","admin_remote_mcp_key"):
            call(key,op,error=-32602)
    call(gamma_key,"chat_read",room_id=right,error=-32602)
    assert call(beta_key,"inbox_claim",run_id="beta-empty")["status"]=="empty"
    call(key_alpha,"chat_send",error=-32602)
    call(key_alpha,"chat_read",room_id=right,error="NOT_FOUND")
    call(beta_key,"chat_read",room_id=left,error="NOT_FOUND")
    assert call(key_alpha,"chat_read")["messages"]==[]
    follow=marker(left,"After issued",reply_to=old["seq"])
    exposed=call(key_alpha,"chat_read")["messages"]
    assert [m["seq"] for m in exposed]==[follow["seq"]] and exposed[0]["reference"] is None
    assert exposed[0]["author"]["role"]=="owner"
    assert call(key_alpha,"chat_wait",after_seq=0,timeout_s=0)["messages"][0]["seq"]==follow["seq"]

    fresh=issue("alpha","room",read["key"]["key_id"],room_id=left,permission="write")
    key_alpha=fresh["token"]
    rpc(read["token"],"tools/list",want=401)
    assert "chat_send" in names(key_alpha) and "chat_create_room" not in names(key_alpha)
    with ThreadPoolExecutor() as pool:
        waiting=pool.submit(call,key_alpha,"chat_wait",after_seq=follow["seq"],timeout_s=8)
        time.sleep(.25)
        assert not waiting.done()
        pulse=marker(left,"MCP wake")
        assert waiting.result(timeout=3)["messages"][0]["seq"]==pulse["seq"]

    sent=[]
    with ThreadPoolExecutor() as pool:
        for key, args in ((key_alpha,{}),(beta_key,{"room_id":right})):
            sent.append(pool.submit(call,key,"chat_send",epoch=0,body="Separate author",
                                    client_msg_id="a shared client id",**args))
        ours, theirs=(out.result(timeout=4) for out in sent)
    assert (ours["author"]["id"],theirs["author"]["id"])==("alpha","beta")
    assert (ours["room_id"],theirs["room_id"])==(left,right)
    assert call(key_alpha,"chat_send",epoch=0,body="Separate author",client_msg_id="a shared client id")==ours

    ping=marker(right,"@gamma handle it",mentions=["gamma"])
    job=call(gamma_key,"inbox_claim",run_id="remote-fixture")
    assert job["status"]=="claimed",job
    pins={k:job[k] for k in ("batch_id","claim_id")}
    received=call(gamma_key,"inbox_page",**pins)
    assert any(item["seq"]==ping["seq"] for item in received["messages"])
    answered=call(gamma_key,"inbox_finish",**pins,receipt=received["receipt"],reply={"body":"Inbox handled"})
    assert answered["reply_seq"]
    assert call(beta_key,"chat_read",room_id=right)["messages"][-1]["author"]["id"]=="gamma"

    # A paused hub still allows discovery, and refuses a distinct send.
    paused=post("admin_control",{"paused":True})
    rpc(key_alpha,"tools/list")
    call(key_alpha,"chat_send",body="Paused write",epoch=paused["epoch"],client_msg_id="blocked",error="PAUSED")
    post("admin_control",{"paused":False,"epoch":paused["epoch"]})

    # ACL changes in another room preserve a valid room key. Loss and
    # re-invitation to its own room never bring that old bearer back.
    grant("alpha",right,"read")
    assert call(key_alpha,"chat_whoami")["room_id"]==left
    grant("alpha",left,"none")
    grant("alpha",left,"write")
    rpc(key_alpha,"tools/list",want=401)
    replacement=issue("alpha","room",room_id=left,permission="write")
    with ThreadPoolExecutor() as pool:
        future=pool.submit(rpc,replacement["token"],"tools/call",
                           {"name":"chat_wait","arguments":{"after_seq":ours["seq"],"timeout_s":8}},401)
        time.sleep(.25)
        assert not future.done()
        post("admin_revoke_remote_mcp_key",{"id":"alpha","expected_key_id":replacement["key"]["key_id"]})
        assert future.result(timeout=3)["error"]["code"]==-32001
    # Unified Profile::Chat key full inbox_wait E2E: wake on mention, finish with reply,
    # then revoke the chat key mid-wait and verify the wait fails closed.
    post("admin_inbox",{"id":"beta","notify":True,"rooms":[right],"batch_delay_s":0})
    first_ping=marker(right,"@beta first wake",mentions=["beta"])
    beta_job=call(beta_key,"inbox_claim",run_id="beta-wait-run",room_id=right,watch=True)
    assert beta_job["status"]=="claimed" and beta_job["watch_id"],beta_job
    beta_watch_id=beta_job["watch_id"]
    beta_pins={k:beta_job[k] for k in ("batch_id","claim_id")}
    beta_page=call(beta_key,"inbox_page",**beta_pins)
    assert any(item["seq"]==first_ping["seq"] for item in beta_page["messages"])
    beta_fin=call(beta_key,"inbox_finish",**beta_pins,receipt=beta_page["receipt"],reply={"body":"Beta first handled"})
    assert beta_fin["reply_seq"]

    with ThreadPoolExecutor() as pool:
        inbox_future=pool.submit(call,beta_key,"inbox_wait",watch_id=beta_watch_id,run_id="beta-wait-run",room_id=right,timeout_s=8)
        time.sleep(.25)
        assert not inbox_future.done()
        second_ping=marker(right,"@beta second wake",mentions=["beta"])
        woke=inbox_future.result(timeout=4)
    assert woke["status"]=="claimed",woke
    woke_pins={k:woke[k] for k in ("batch_id","claim_id")}
    woke_page=call(beta_key,"inbox_page",**woke_pins)
    assert any(item["seq"]==second_ping["seq"] for item in woke_page["messages"])
    woke_fin=call(beta_key,"inbox_finish",**woke_pins,receipt=woke_page["receipt"],reply={"body":"Beta wait handled"})
    assert woke_fin["reply_seq"]
    assert call(beta_key,"chat_read",room_id=right)["messages"][-1]["body"]=="Beta wait handled"

    with ThreadPoolExecutor() as pool:
        revoked_wait=pool.submit(rpc,beta_key,"tools/call",
                                 {"name":"inbox_wait","arguments":{"watch_id":beta_watch_id,"run_id":"beta-wait-run","room_id":right,"timeout_s":8}},401)
        time.sleep(.25)
        assert not revoked_wait.done()
        post("admin_revoke_remote_mcp_key",{"id":"beta","expected_key_id":beta_issued["key"]["key_id"]})
        assert revoked_wait.result(timeout=4)["error"]["code"]==-32001

    beta_rotate_key=issue("beta","chat")["token"]
    post("admin_rotate",{"id":"beta"})
    rpc(beta_rotate_key,"tools/list",want=401)
    assert call(gamma_key,"chat_whoami")["id"]=="gamma"
    assert not errors,errors


if __name__=="__main__":
    cloud="--cloud" in sys.argv
    with e2e.server(cloud) as setup,sync_playwright() as p,owner_page(p,cloud) as owner:
        exercise(owner,setup_owner(owner,e2e.origin,setup),cloud)
    print("PASS: " + ("workerd authenticated remote MCP" if cloud else "native remote-only settings hidden"))
