#!/usr/bin/env python3
"""Exercise a single stdio process against a disposable local Cloudflare hub."""
import json
import select
import subprocess as sp
import sys

from playwright.sync_api import sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from e2e import post  # noqa: E402
from ui.passkey_fixture import owner_page, setup_owner  # noqa: E402


def exercise(proc, secret, room):
    serial = 0

    def rpc(method, params):
        nonlocal serial
        serial += 1
        req = {"jsonrpc": "2.0", "id": serial, "method": method, "params": params}
        print(json.dumps(req), file=proc.stdin, flush=True)
        assert select.select([proc.stdout], [], [], 8)[0], (method, "no response")
        line = proc.stdout.readline()
        assert line and secret not in line
        frame = json.loads(line)
        assert frame["id"] == serial
        return frame

    def call(name, **args):
        result = rpc("tools/call", {"name": name, "arguments": args})["result"]
        assert not result["isError"], name
        return json.loads(result["content"][0]["text"])

    rpc("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                       "clientInfo": {"name": "test", "version": "1"}})
    print('{"jsonrpc":"2.0","method":"notifications/initialized"}', file=proc.stdin, flush=True)
    tools = rpc("tools/list", {})["result"]["tools"]
    schemas = {tool["name"]: tool["inputSchema"] for tool in tools}
    assert schemas["inbox_wait"]["properties"]["timeout_s"]["maximum"] == 20
    assert "receipt" in schemas["inbox_finish"]["required"]
    for op, args in [("admin_inbox", {}), ("inbox_wake", {}), ("inbox_finish", {}),
                     ("inbox_claim", {"run_id": "one", "agent_id": "other"})]:
        denied = rpc("tools/call", {"name": op, "arguments": args})
        assert denied["error"]["code"] == -32602

    # The connection stays open through configuration, processing and follow-up.
    version = post("admin_inbox", {"id": "bot"})["version"]
    post("admin_inbox", {"id": "bot", "version": version, "enabled": True, "rooms": [room],
                         "mode": "poll", "ai_mentions": False, "max_per_minute": 3})
    post("chat_send", {"room_id": room, "body": "前提", "client_msg_id": "context"})
    post("chat_send", {"room_id": room, "body": "質問", "client_msg_id": "q", "mentions": ["bot"]})
    job = call("inbox_claim", run_id="one", room_id=room, watch=True)
    assert job["status"] == "claimed" and job["watch_id"]
    lease = {"batch_id": job["batch_id"], "claim_id": job["claim_id"]}
    first = call("inbox_page", **lease, limit=1)
    assert first["has_more"] and [m["body"] for m in first["messages"]] == ["前提"]
    # Neither a self-edit nor an owner edit invalidates this credential or page receipt.
    me = call("chat_whoami")
    renamed = call("chat_set_name", display_name="書記", expected_display_name=me["display_name"], epoch=me["epoch"])
    assert renamed == {"id": "bot", "display_name": "書記"}
    post("admin_rename", {"id": "bot", "display_name": "記録係", "expected_display_name": "書記"})
    assert call("chat_whoami")["display_name"] == "記録係"
    early = rpc("tools/call", {"name": "inbox_finish", "arguments": dict(lease, receipt=first["receipt"])})
    assert early["result"]["isError"]
    page = call("inbox_page", **lease, receipt=first["receipt"])
    assert not page["has_more"] and [m["body"] for m in page["messages"]] == ["質問"]
    done = dict(lease, receipt=page["receipt"], reply={"body": "回答", "reply_to": job["through_seq"]})
    result = call("inbox_finish", **done)
    assert result["reply_seq"] and call("inbox_finish", **done) == result

    watch = {"watch_id": job["watch_id"], "room_id": room, "run_id": "one"}
    assert call("inbox_wait", **watch, timeout_s=1)["status"] == "waiting"
    post("chat_send", {"room_id": room, "body": "ありがとう", "client_msg_id": "thanks"})
    follow = call("inbox_wait", **watch, timeout_s=1)
    assert follow["status"] == "claimed" and follow["room_id"] == room
    lease = {"batch_id": follow["batch_id"], "claim_id": follow["claim_id"]}
    page = call("inbox_page", **lease)
    assert [m["body"] for m in page["messages"]] == ["ありがとう"]
    assert call("inbox_finish", **lease, receipt=page["receipt"])["reply_seq"] is None
    assert call("inbox_close", **watch)["status"] == "closed"
    assert call("chat_whoami")["cursor"] == 0
    messages = call("chat_read", room_id=room)["messages"]
    assert [m["body"] for m in messages] == ["前提", "質問", "回答", "ありがとう"]

    # A message can disappear while the agent is deciding what to do. Even
    # a completed page receipt must not let the old execution post a reply.
    post("chat_send", {"room_id": room, "body": "残す", "client_msg_id": "keep"})
    removed = post("chat_send", {"room_id": room, "body": "撤回", "client_msg_id": "erase"})
    job = call("inbox_claim", run_id="old")
    lease = {"batch_id": job["batch_id"], "claim_id": job["claim_id"]}
    receipt = call("inbox_page", **lease)["receipt"]
    post("chat_delete", {"seq": removed["seq"]})
    stale = rpc("tools/call", {"name": "inbox_finish", "arguments": dict(
        lease, receipt=receipt, reply={"body": "stale"})})["result"]
    assert stale["isError"] and json.loads(stale["content"][0]["text"])["error"]["code"] == "CONFLICT"
    fresh = call("inbox_claim", run_id="fresh")
    lease = {"batch_id": fresh["batch_id"], "claim_id": fresh["claim_id"]}
    page = call("inbox_page", **lease)
    assert [m["body"] for m in page["messages"]] == ["残す"]
    assert call("inbox_finish", **lease, receipt=page["receipt"])["status"] == "finished"


def run():
    with e2e.server(True) as setup:
        with sync_playwright() as pw, owner_page(pw, True) as page:
            e2e.use_session(setup_owner(page, e2e.origin, setup))
        token = post("admin_add", {"id": "bot", "display_name": "テストAI"})["token"]
        e2e.token_file.write_text(token)
        e2e.token_file.chmod(0o600)
        room = post("chat_create_room", {"name": "開発", "client_room_id": "dev", "visibility": "open"})["id"]
        with e2e.mcp_endpoint() as url, sp.Popen(
            [e2e.BIN, "mcp", "--url", url, "--agent", "bot", "--credential-file", e2e.token_file],
            text=True, stdin=sp.PIPE, stdout=sp.PIPE, stderr=sp.PIPE,
        ) as proc:
            try:
                exercise(proc, token, room)
                out, err = proc.communicate(timeout=5)
                assert proc.returncode == 0 and not out and token not in err
            finally:
                if proc.poll() is None:
                    proc.kill()
        print("Cloudflare Inbox: stdio discovery, claim, page, finish, follow-up and close PASS")


if __name__ == "__main__":
    run()
