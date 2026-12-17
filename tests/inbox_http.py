#!/usr/bin/env python3
"""Exercise the opt-in stateless connector on disposable HTTPS workerd only."""
import json
from pathlib import Path
import secrets
import ssl
import subprocess as sp
import sys
import tempfile
from unittest.mock import patch

from playwright.sync_api import sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from ui.inbox import create_room, lease, send  # noqa: E402
from ui.passkey_fixture import login_owner, owner_page, setup_owner  # noqa: E402


def provision(root, agent, origin):
    source = root / "bot.token"
    source.write_text(agent)
    source.chmod(0o600)
    output = root / "connector"
    cmd = [e2e.BIN, "inbox-key", "--origin", origin, "--agent", "bot",
           "--credential-file", source, "--out", output]
    result = sp.run(cmd, capture_output=True, text=True, check=True)
    key = output / "connector.token"
    env = output / ".env.inbox"
    assert output.stat().st_mode & 0o777 == 0o700
    for path in (key, env):
        assert path.stat().st_mode & 0o777 == 0o600
    secret = key.read_text().strip()
    assert secret.startswith("ri1_") and secret != agent
    public = env.read_text().strip()
    assert all(value not in result.stdout + result.stderr + public for value in [secret, agent])
    assert public.startswith("RCLV_INBOX_MCP=v1:bot:")
    # Re-running the command may not replace the working credential.
    assert sp.run(cmd, capture_output=True).returncode and key.read_text().strip() == secret
    return secret, dict([public.split("=", 1)])


def request(frame, key, want=200, *, method="POST", path="/mcp", extra=None):
    headers = {"Accept": "application/json, text/event-stream", "Content-Type": "application/json"}
    if key:
        headers["Authorization"] = "Bearer " + key
    headers.update(extra or {})
    conn = e2e.fixture_connection(12)
    try:
        body = frame if isinstance(frame, bytes) or frame is None else json.dumps(frame)
        conn.request(method, path, body, headers)
        response = conn.getresponse()
        data = response.read().decode()
        assert response.status == want, (method, response.status, want)
        assert response.getheader("Cache-Control") == "no-store"
        assert not response.getheader("Set-Cookie") and not response.getheader("Mcp-Session-Id")
        assert not key or key not in data
        if want in (202, 405):
            assert not data
            if want == 405:
                assert response.getheader("Allow") == "POST"
            return None
        assert response.getheader("Content-Type").startswith("application/json")
        return json.loads(data)
    finally:
        conn.close()


async def sdk_round_trip(key):
    """Optional upstream client check. Trust this fixture's certificate only."""
    import httpx
    from mcp import ClientSession
    from mcp.client.streamable_http import streamable_http_client

    assert e2e.origin == f"https://localhost:{e2e.port}"
    certificate = ssl.get_server_certificate(("localhost", e2e.port), timeout=5)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    tls.load_verify_locations(cadata=certificate)
    async with httpx.AsyncClient(verify=tls, trust_env=False, timeout=10,
                                 headers={"Authorization": "Bearer " + key}) as client:
        async with streamable_http_client(e2e.origin + "/mcp", http_client=client) as (rx, tx, session):
            async with ClientSession(rx, tx) as mcp:
                hello = await mcp.initialize()
                assert hello.serverInfo.name == "rondclave" and session() is None
                assert len((await mcp.list_tools()).tools) == 4

                async def call(name, args):
                    result = await mcp.call_tool(name, args)
                    assert not result.isError
                    return json.loads(result.content[0].text)

                assert (await call("chat_whoami", {}))["id"] == "bot"
                job = await call("inbox_claim", {"run_id": "sdk"})
                page = await call("inbox_page", lease(job))
                assert [m["body"] for m in page["messages"]] == ["SDK"]
                args = dict(lease(job), receipt=page["receipt"], reply={"body": "SDK OK"})
                assert (await call("inbox_finish", args))["reply_seq"]
    print("PASS: Python MCP SDK initialization, discovery, claim, page and reply")


def exercise(key, agent, room):
    version = "2025-11-25"
    ping = {"jsonrpc": "2.0", "id": "p", "method": "ping"}
    request(None, key, 405, method="GET")
    request(None, key, 405, method="DELETE")
    request(ping, key, 400, path="/mcp?x=1")
    request(ping, key, 403, extra={"Origin": "https://other.example"})
    request(ping, key, 400, extra={"Cookie": e2e.cookie})
    request(ping, key, 415, extra={"Content-Type": "text/plain"})
    request(ping, key, 406, extra={"Accept": "text/event-stream"})
    request(ping, key, 400, extra={"MCP-Protocol-Version": "unknown"})
    request(ping, "", 401)
    request(ping, agent, 401)
    request(ping, "ri1_" + secrets.token_hex(32), 401)
    request(b"{", key, 400)
    request(b" " * (96 * 1024 + 1), key, 413)
    request([ping], key, 400)
    request({"jsonrpc": "2.0", "method": "tools/call"}, key, 400)
    post("chat_whoami", agent=key, want=401)

    serial = 0

    def rpc(method, params):
        nonlocal serial
        serial += 1
        frame = {"jsonrpc": "2.0", "method": method, "params": params, "id": serial}
        extra = {} if method == "initialize" else {"MCP-Protocol-Version": version}
        response = request(frame, key, extra=extra)
        assert response["jsonrpc"] == "2.0" and response["id"] == serial
        assert agent not in str(response)
        return response

    def call(name, expected=None, **args):
        result = rpc("tools/call", {"name": name, "arguments": args})["result"]
        data = json.loads(result["content"][0]["text"])
        assert result["isError"] == (expected is not None)
        if expected:
            assert data["error"]["code"] == expected
        return data

    for asked in ["2025-03-26", "2025-06-18", version, "unknown"]:
        hello = rpc("initialize", {"protocolVersion": asked, "capabilities": {},
                                   "clientInfo": {"name": "local", "version": "1"}})["result"]
        assert hello["protocolVersion"] == (version if asked == "unknown" else asked)
    request({"jsonrpc": "2.0", "method": "notifications/initialized"}, key, 202)
    assert request(ping, key)["result"] == {}
    assert rpc("unimplemented", {})["error"]["code"] == -32601
    tools = {t["name"]: t for t in rpc("tools/list", {})["result"]["tools"]}
    assert set(tools) == {"chat_whoami", "inbox_claim", "inbox_page", "inbox_finish"}
    assert "watch" not in tools["inbox_claim"]["inputSchema"]["properties"]
    assert not tools["inbox_finish"]["annotations"]["readOnlyHint"]
    for name, args in [("admin_inbox", {}), ("chat_read", {}), ("chat_send", {}),
                       ("inbox_wait", {}), ("inbox_claim", {"run_id": "a", "watch": True}),
                       ("inbox_claim", {"run_id": "a", "agent_id": "other"})]:
        assert rpc("tools/call", {"name": name, "arguments": args})["error"]["code"] == -32602
    assert call("chat_whoami")["id"] == "bot"
    assert call("inbox_claim", run_id="zero")["status"] == "empty"
    send(create_room("別室"), "届かない")
    send(room, "確認", attachments=[e2e.thumbnail_upload()])
    two = send(room, "質問", mentions=["bot"])
    job = call("inbox_claim", run_id="hour-a")
    assert job["room_id"] == room and not job["watch_id"]
    active = lease(job)
    first = call("inbox_page", **active, limit=1)
    owner = first["messages"][0]["author"]
    assert owner["id"] == "boss" and owner["role"] == "owner"
    assert first["has_more"] and first["messages"][0]["body"] == "確認"
    assert "data_base64" not in str(first)
    call("inbox_finish", "CONFLICT", **active, receipt=first["receipt"])
    last = call("inbox_page", **active, receipt=first["receipt"])
    assert not last["has_more"] and last["messages"][0]["body"] == "質問"
    call("inbox_finish", "INVALID_INPUT", **active, receipt=last["receipt"], reply=None)
    answer = dict(active, receipt=last["receipt"], reply={"body": "回答", "reply_to": two["seq"]})
    done = call("inbox_finish", **answer)
    assert done["reply_seq"] and call("inbox_finish", **answer) == done
    assert call("inbox_claim", run_id="hour-b")["status"] == "empty"
    history = post("chat_read", {"room_id": room})["messages"]
    assert [m["body"] for m in history] == ["確認", "質問", "回答"]
    assert history[-1]["author"]["id"] == "bot"
    send(room, "終了")
    active = lease(call("inbox_claim", run_id="hour-c"))
    receipt = call("inbox_page", **active)["receipt"]
    assert call("inbox_finish", **active, receipt=receipt)["reply_seq"] is None
    if "--sdk" in sys.argv:
        import asyncio
        from concurrent.futures import ThreadPoolExecutor
        send(room, "SDK")
        with ThreadPoolExecutor(max_workers=1) as pool:
            pool.submit(asyncio.run, sdk_round_trip(key)).result(timeout=30)
        assert post("chat_read", {"room_id": room})["messages"][-1]["body"] == "SDK OK"
    send(room, "停止前")
    active = lease(call("inbox_claim", run_id="hour-d"))
    receipt = call("inbox_page", **active)["receipt"]
    paused = post("admin_control", {"paused": True})
    call("inbox_finish", "PAUSED", **active, receipt=receipt, reply={"body": "不可"})
    post("admin_control", {"paused": False, "epoch": paused["epoch"]})
    call("inbox_finish", "CONFLICT", **active, receipt=receipt, reply={"body": "不可"})
    extra_room = create_room("権限変更")
    post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [room, extra_room]})
    send(extra_room, "参照失効")
    active = lease(call("inbox_claim", run_id="hour-e", room_id=extra_room))
    receipt = call("inbox_page", **active)["receipt"]
    post("admin_grant", {"id": "bot", "room_id": extra_room, "permission": "none"})
    call("inbox_finish", "CONFLICT", **active, receipt=receipt, reply={"body": "不可"})
    assert len(post("chat_read", {"room_id": extra_room})["messages"]) == 1
    post("admin_inbox", {"id": "bot", "enabled": False})
    request(ping, key, 401)
    post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [room]})
    assert request(ping, key)["result"] == {}
    post("admin_rotate", {"id": "bot"})
    post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [room]})
    request(ping, key, 401)


def run():
    with tempfile.TemporaryDirectory(prefix="rclv-mcp-") as tmp, \
            sync_playwright() as pw, owner_page(pw, True) as page:
        state = Path(tmp) / "state"
        ping = {"jsonrpc": "2.0", "id": 0, "method": "ping"}
        with e2e.server(True, persist=state) as setup:
            request(ping, "", 404)
            e2e.use_session(setup_owner(page, e2e.origin, setup))
            page.goto("about:blank")
            agent = post("admin_add", {"id": "bot", "display_name": "定期便"})["token"]
            room = create_room("対象")
            post("admin_inbox", {"id": "bot", "enabled": True, "rooms": [room], "mode": "poll"})
        port = e2e.free_port()
        key, config = provision(Path(tmp), agent, f"https://localhost:{port}")
        with e2e.server(True, persist=state, variables=config):
            request(ping, key, 401)  # different origin
        # Bind the test to the CLI's exact origin, with fresh inspector ports.
        with patch.object(e2e, "free_port", side_effect=[port, e2e.free_port()]), \
                e2e.server(True, persist=state, variables=dict(config, MAINTENANCE="owner-only")):
            request(ping, key, 503)
        with patch.object(e2e, "free_port", side_effect=[port, e2e.free_port()]), \
                e2e.server(True, persist=state, variables=config):
            e2e.use_session(login_owner(page, e2e.origin))
            page.goto("about:blank")
            exercise(key, agent, room)
    print("PASS: loopback MCP HTTP, scoped key, hourly pull, reply/skip, maintenance and rotation")


if __name__ == "__main__":
    run()
