#!/usr/bin/env python3
"""Local workerd only: real Hub, named router, MuseBridge, and scoped MCP; no external fetch."""
import base64
import hashlib
import hmac
import json
from pathlib import Path
import secrets
import shutil
import ssl
import subprocess
import sys
import tempfile
import time
from unittest.mock import patch

from playwright.sync_api import expect, sync_playwright
from websockets.sync.client import connect

sys.dont_write_bytecode = True
import e2e  # noqa: E402
import inbox_http  # noqa: E402
import muse_web_http  # noqa: E402
from e2e import post  # noqa: E402
from inbox_wake import local_binding  # noqa: E402
from ui.inbox import claim, create_room, lease, read_one, send  # noqa: E402
from ui.passkey_fixture import login_owner, manage_people, participant_page, owner_page, setup_owner  # noqa: E402

# This lexical binding replaces the outbound network in a disposable copy of the router.
# Log only synthetic event signatures, never the key, token or a message.
SITE = """
async function fetch(url, { method, redirect, body, headers }) {
  if (url !== "https://test.example.chatgpt.site/api/wake" || method !== "POST" ||
      redirect !== "manual" || headers["OAI-Sites-Authorization"] !== "Bearer mock-access")
    return new Response(null, {status: 403});
  console.log("TEST_SITE=" + JSON.stringify([body, headers["x-rclv-timestamp"], headers["x-rclv-signature"]]));
  return new Response(null, {status: 204});
}
"""


def fixture(root, signing_key, relay_key, muse):
    root.mkdir()
    path = local_binding(root)
    for filename in ("wrangler.jsonc", "wrangler.wake.jsonc"):
        shutil.copyfile(e2e.ROOT / filename, root / filename)
    subprocess.run(["node", e2e.ROOT / "scripts/prepare-wake.mjs", "--dots", "ada",
                    *(["--muse", "lyra"] if muse else [])], cwd=root, check=True, stdout=subprocess.DEVNULL)
    hub = json.loads((root / "wrangler.local.hub.jsonc").read_text())
    router = json.loads((root / "wrangler.local.wake.jsonc").read_text())
    cfg = json.loads(path.read_text())
    cfg["vars"].update(hub["vars"])
    cfg["vars"].update(router["vars"])
    cfg["vars"].update(RCLV_MUSE_WEB="1", RCLV_MUSE_WEB_AGENT="lyra",
                       DOTS_SIGNING_KEY=base64.b64encode(signing_key).decode(),
                       DOTS_SITE_ACCESS=json.dumps({"origin": "https://test.example.chatgpt.site",
                                                   "token": "mock-access", "agent_id": "ada"}))
    # Self-bind the *named* entrypoints, keeping the normal public fetch path separate.
    cfg["services"] = [dict(binding, service=cfg["name"])
                       for binding in hub["services"] + router.get("services", [])]
    shutil.copytree(e2e.ROOT / "cloud/wake", root / "cloud/wake")
    with (root / "cloud/wake/relay.js").open("a") as f:
        f.write(SITE)
    src = "export { Hub } from './cloud/worker.js';\nexport { InboxWake } from './cloud/wake/worker.js';\n"
    if muse:
        cfg["vars"].update(MUSE_ORIGIN="https://relay.invalid",
                           MUSE_RELAY_SHA256=hashlib.sha256(relay_key.encode()).hexdigest())
        cfg["durable_objects"]["bindings"].append({"name": "MUSE_BRIDGE", "class_name": "MuseBridge"})
        cfg["migrations"][0]["new_sqlite_classes"].append("MuseBridge")
        shutil.copyfile(e2e.ROOT / "adapters/muse/relay.js", root / "muse.js")
        src += """
import hub from './cloud/worker.js';
import muse from './muse.js';
export { MuseBridge, MuseWake } from './muse.js';
export default {
  fetch(req, env) {
    if (new URL(req.url).pathname === "/listen")
      return muse.fetch(new Request(env.MUSE_ORIGIN + "/listen", req), env);
    return hub.fetch(req, env);
  }
};
"""
    else:
        src += "export { default } from './cloud/worker.js';\n"
    (root / "fixture.mjs").write_text(src)
    path.write_text(json.dumps(cfg))
    return path


def check_site(log, signing_key):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline and "TEST_SITE=" not in log.read_text():
        time.sleep(.1)
    entries = [json.loads(line.split("TEST_SITE=", 1)[1]) for line in log.read_text().splitlines()
               if "TEST_SITE=" in line]
    assert len(entries) == 1
    body, timestamp, signature = entries[0]
    assert abs(time.time() - int(timestamp)) < 60
    assert signature == "v1=" + hmac.digest(signing_key, (timestamp + "." + body).encode(), "sha256").hex()
    event = json.loads(body)
    assert set(event) == {"type", "event_id"} and event["type"] == "inbox.ready"
    assert len(bytes.fromhex(event["event_id"])) == 32


def inspect_modes(page, muse):
    # A dedicated manual agent may coexist with the Dots route. Explicitly
    # reserving that same agent for a relay must disable the manual route.
    muse_web_http.call("me", want=404 if muse else 401)
    page.goto(e2e.origin + "/ui")
    manage_people(page)
    for agent, allowed in [("ada", True), ("lyra", muse), ("bot", False)]:
        assert post("admin_inbox", {"id": agent})["dispatch_available"] is allowed
        participant_page(page, agent, "inbox")
        expect(page.locator("#inbox-form")).to_be_visible()
        expect(page.locator('#inbox-mode option[value="notify"]')).to_have_count(int(allowed))
    page.goto("about:blank")


def run():
    with tempfile.TemporaryDirectory(prefix="rclv-providers-") as tmp, \
            sync_playwright() as pw, owner_page(pw, True) as page:
        root = Path(tmp)
        keys = {}
        signing_key, relay_key = secrets.token_bytes(32), secrets.token_hex(32)
        state = root / "state"
        log = root / "dots.log"
        with e2e.server(True, persist=state, log_path=log,
                        wrangler_config=fixture(root / "single", signing_key, relay_key, False)) as setup:
            e2e.use_session(setup_owner(page, e2e.origin, setup))
            for agent in ["ada", "lyra", "bot"]:
                keys[agent] = post("admin_add", {"id": agent, "display_name": agent.upper()})["token"]
            room = create_room("test room")
            inspect_modes(page, False)
            options = {"enabled": True, "mode": "notify", "rooms": [room]}
            for agent in ["lyra", "bot"]:
                post("admin_inbox", dict(options, id=agent), want=400)
                post("admin_inbox", dict(options, id=agent, mode="poll"))
            post("admin_inbox", dict(options, id="ada"))
            first = send(room, "single route", mentions=list(keys))
            check_site(log, signing_key)
            for token in keys.values():
                post("inbox_finish", read_one(token, claim(token, room), first["seq"]), token)
            check_site(log, signing_key)

        log = root / "combined.log"
        port = e2e.free_port()
        key, config = inbox_http.provision(root, keys["bot"], f"https://localhost:{port}")
        path = fixture(root / "shared", signing_key, relay_key, True)
        with patch.object(e2e, "free_port", side_effect=[port, e2e.free_port()]), \
                e2e.server(True, persist=state, variables=config, wrangler_config=path, log_path=log):
            e2e.use_session(login_owner(page, e2e.origin))
            inspect_modes(page, True)
            post("admin_inbox", dict(options, id="lyra"))
            post("admin_inbox", dict(options, id="bot"), want=400)
            message = send(room, "combined", mentions=list(keys), attachments=[e2e.thumbnail_upload()])
            check_site(log, signing_key)
            # The relay buffers opaque references even when the device is offline.
            assert e2e.origin == f"https://localhost:{port}"
            with connect(f"wss://localhost:{port}/listen", ssl=ssl._create_unverified_context(), proxy=None,
                         additional_headers={"Authorization": "Bearer " + relay_key}) as client:
                event = json.loads(client.recv(timeout=5))
                assert set(event) == {"agent_id", "channel_id", "batch_id", "type"}
                assert event["agent_id"] == "lyra" and event["type"] == "inbox.ready"
                client.send(event["batch_id"])
            for name in ["ada", "lyra"]:
                token = keys[name]
                job = claim(token, room, run="combined")
                assert (job["batch_id"] == event["batch_id"]) == (name == "lyra")
                post("inbox_finish", read_one(token, job, message["seq"]), token)

            def rpc(name, **args):
                data = inbox_http.request({"jsonrpc": "2.0", "method": "tools/call", "id": 1,
                                           "params": {"name": name, "arguments": args}}, key)["result"]
                assert not data["isError"]
                return json.loads(data["content"][0]["text"])

            assert rpc("chat_whoami")["id"] == "bot"
            batch = lease(rpc("inbox_claim", run_id="poll"))
            data = rpc("inbox_page", **batch)
            assert [m["seq"] for m in data["messages"]] == [message["seq"]]
            result = rpc("inbox_finish", **batch, receipt=data["receipt"], reply={"body": "poll reply"})
            assert result["reply_seq"] and rpc("inbox_claim", run_id="empty")["status"] == "empty"
            check_site(log, signing_key)
    print("PASS: scoped notification UI + API, private signed Site event, Muse binding and MCP polling")


if __name__ == "__main__":
    run()
