#!/usr/bin/env python3
"""Disposable browser/passkey and MCP management workflow; never production."""
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import e2e  # noqa: E402
from ui.passkey_fixture import approve_participant_change, manage_people, participant_page, owner_page, setup_owner, sidebar_tap  # noqa: E402

def rpc(process, method, params=None):
    process.stdin.write(json.dumps({"jsonrpc":"2.0","method":method,"id":1,"params":params or {}}) + "\n")
    process.stdin.flush()
    return json.loads(process.stdout.readline())

def bridge(agent, enabled):
    assert not e2e.origin.startswith("https:"), "The native MCP client does not bypass fixture TLS verification."
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "agent.token"
        path.write_text(agent)
        path.chmod(0o600)
        with subprocess.Popen(
            [e2e.BIN, "mcp", "--agent", "manager-fixture", "--url",
             e2e.origin.replace("localhost", "127.0.0.1"), "--credential-file", path],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
        ) as process:
            try:
                tools = rpc(process, "tools/list")["result"]["tools"]
                names = {tool["name"] for tool in tools}
                assert ("manage_overview" in names) is enabled and "admin_control" not in names
                out = rpc(process, "tools/call", {"name":"manage_overview","arguments":{}})
                if enabled:
                    assert json.loads(out["result"]["content"][0]["text"])["epoch"] == 0
                else:
                    assert "error" in out
            finally:
                process.stdin.close()

def register(page, token):
    page.goto(e2e.origin + "/setup#" + token)
    field = page.locator("#setup-name")
    if field.count():
        field.fill("Owner fixture")
        with page.expect_response("**/auth/finish") as finish:
            page.locator("#passkey-setup").click()
        assert finish.value.status == 200
        expect(page.locator("#recovery-code")).to_be_visible()
        page.locator("#recovery-saved").click()
        expect(page.locator("#app")).to_be_visible()
        cookies = page.context.cookies(e2e.origin)
        return next(c for c in cookies if c["name"].endswith("rondclave"))
    return setup_owner(page,e2e.origin,token)

def run(cloud):
    with e2e.server(cloud) as token, sync_playwright() as pw, owner_page(pw, cloud) as page:
        failures = []
        page.on("pageerror", lambda err: failures.append(str(err)))
        e2e.use_session(register(page,token))
        owner = lambda op, **a: e2e.post(op,a)
        a=owner("admin_add",id="manager-fixture",display_name="Delegated fixture")["token"]
        peer=owner("admin_add",id="peer-fixture",display_name="Peer fixture")["token"]
        room=owner("chat_create_room",name="Fixture private room",client_room_id="fixture")["id"]
        owner("admin_grant",room_id=room,id="manager-fixture",permission="write")
        agent=lambda op, want=200, **data:e2e.post(op,data,agent=a,want=want)
        if not cloud:
            bridge(a,False)
        agent("manage_overview",want=403)
        page.on("dialog", lambda d: d.accept())
        manage_people(page)
        participant_page(page, "manager-fixture", "permissions")
        toggle=page.locator('#people-management-toggle .agent-management-toggle')
        expect(toggle).to_have_attribute("aria-pressed","false")
        toggle.tap()
        approve_participant_change(page)
        expect(toggle).to_have_attribute("aria-pressed","true")
        assert agent("chat_whoami")["role"] == "agent"
        if not cloud:
            bridge(a,True)
        invite=agent("manage_invite_agent",id="new-agent-fixture",display_name="New test agent",epoch=0)
        assert invite["status"]=="pending_owner" and "token" not in invite
        agent("manage_agent_room_access",room_id=room,id="peer-fixture",permission="write",
              expected_permission="none",epoch=0)
        assert owner("chat_whoami")["management_pending_count"]==2
        assert not any(row["id"]==room for row in e2e.post("chat_list_rooms",agent=peer))
        assert not any(row["id"]=="new-agent-fixture" for row in owner("admin_agents"))
        sidebar_tap(page,"#bell")
        request=page.locator('#management-request-list article')
        expect(request).to_have_count(2)
        grant=request.filter(has_text="peer-fixture")
        expect(grant).to_contain_text("manager-fixture")
        expect(grant).to_contain_text("Fixture private room")
        expect(grant).to_contain_text("→")
        grant.locator('[data-decision="approve"]').tap()
        expect(request).to_have_count(1)
        # No request is replayed by the agent. Approval has already changed access.
        assert any(row["id"]==room and row["can_write"] for row in e2e.post("chat_list_rooms",agent=peer))
        request.locator('[data-decision="approve"]').tap()
        field=page.locator("#management-token")
        expect(field).to_be_visible()
        new_token=field.input_value()
        assert re.fullmatch("[a-f0-9]{64}",new_token)
        assert e2e.post("chat_whoami",agent=new_token)["id"]=="new-agent-fixture"
        assert not any(row["id"]==room for row in e2e.post("chat_list_rooms",agent=new_token))
        assert new_token not in json.dumps(owner("admin_management"))
        stale=e2e.post("admin_decide_management",{"request_id":invite["request_id"],"approve":True},want=404)
        assert stale["error"]["code"]=="NOT_FOUND"
        page.locator("#close-inbox").tap()
        expect(page.locator("#notifications")).to_be_hidden()
        assert not field.input_value()
        assert not failures,failures
        print(("workerd" if cloud else "native")+" · management toggle, approval, token hygiene and ACL PASS")

if __name__=="__main__":
    run("--cloud" in sys.argv)
