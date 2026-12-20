#!/usr/bin/env python3
"""Exercise the real pages, passkey auth, Durable Object and private webhook handoff."""
from contextlib import closing
import hashlib
import hmac
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

from playwright.sync_api import expect, sync_playwright

sys.dont_write_bytecode = True
import e2e  # noqa: E402
from ui.passkey_fixture import approve_participant_change, manage_people, participant_page, owner_page, setup_owner  # noqa: E402

SINK = """
import { WorkerEntrypoint } from "cloudflare:workers";
import hub from "./cloud/worker.js";
export { Hub } from "./cloud/worker.js";
// Fixture-only receiver configuration. This source is created only for a local
// isolated test and is never part of an application deployment.
export default {async fetch(req,env,ctx) {
  const u=new URL(req.url);
  if (u.hostname==="localhost" && u.pathname==="/__set_synthetic_receiver_key" && req.method==="POST") {
    const value=await req.text();
    if (!/^[a-f0-9]{64}$/.test(value)) return new Response(null,{status:400});
    await env.SYNTHETIC.put("receiver",value);
    return new Response(null,{status:204});
  }
  return hub.fetch(req,env,ctx);
}};
export class Capture extends WorkerEntrypoint {
  async fetch(req) {
    if (req.method !== "POST" || req.headers.has('Authorization') || req.headers.has('Cookie') ||
        req.url !== "https://rondclave-webhook.internal/v1/deliver")
      return new Response(null,{status:400});
    const packet = await req.json();
    if (Object.keys(packet).sort().join(",") !== "body,signature,timestamp,url" ||
        packet.url !== "https://receiver.example.org/synthetic" ||
        new TextEncoder().encode(packet.body).length > 8192)
      return new Response(null,{status:400});
    console.log('LOCAL_CALLBACK=' + JSON.stringify([packet.timestamp,packet.signature,packet.body]));
    const event=JSON.parse(packet.body);
    const headers={};
    if (event.type === 'webhook.test') {
      const secret=await this.env.SYNTHETIC.get('receiver');
      if (!secret) return new Response(null,{status:400});
      const key=await crypto.subtle.importKey('raw',Uint8Array.from(secret.match(/../g),v=>parseInt(v,16)),
        {name:'HMAC',hash:'SHA-256'},false,['verify','sign']);
      const bytes=new TextEncoder().encode(packet.timestamp+'.'+packet.body);
      const sig=Uint8Array.from(packet.signature.slice(3).match(/../g),v=>parseInt(v,16));
      if (!await crypto.subtle.verify('HMAC',key,sig,bytes)) return new Response(null,{status:400});
      const raw=new TextEncoder().encode('rclv.webhook.probe.v1.'+packet.timestamp+'.'+event.event_id);
      const proof=await crypto.subtle.sign('HMAC',key,raw);
      headers['X-Rclv-Probe-Proof']=Array.from(new Uint8Array(proof),n=>n.toString(16).padStart(2,'0')).join('');
    }
    return new Response(null,{status:204,headers});
  }
}
export class LegacyCapture extends WorkerEntrypoint {
  async fetch(req) {
    if (req.method !== "POST" || req.url !== "https://inbox.internal/wake" ||
        req.headers.has("Authorization") || req.headers.has("Cookie"))
      return new Response(null,{status:400});
    const hint=await req.json();
    if (Object.keys(hint).sort().join(",") !== "agent_id,batch_id,channel_id,type" ||
        hint.type !== "inbox.ready" || hint.agent_id !== "legacy")
      return new Response(null,{status:400});
    console.log('LOCAL_LEGACY=' + JSON.stringify(hint));
    return new Response(null,{status:204});
  }
}
"""


def binding(root):
    config = json.loads((e2e.ROOT / "wrangler.jsonc").read_text())
    config.pop("$schema", None)
    config.pop("build")
    subprocess.run(["sh", "scripts/build-worker.sh"], check=True)
    for pattern in ("cloud/*.js", "cloud/build/*.wasm", "cloud/build/*.bin", "cloud/build/*.js.txt", "cloud/build/web-release.json",
                    "src/*.sql", "web/*.html", "web/*.webmanifest", "web/*.css", "web/*.png", "web/*.svg"):
        for asset in e2e.ROOT.glob(pattern):
            dest = root / asset.relative_to(e2e.ROOT)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(asset, dest)
    (root / "node_modules").symlink_to(e2e.ROOT / "node_modules", target_is_directory=True)
    (root / "fixture.mjs").write_text(SINK)
    config.update(name="rondclave-webhook-fixture", main="fixture.mjs",
                  kv_namespaces=[{"binding":"SYNTHETIC","id":"8"*32}], services=[
        {"binding": "WEBHOOK_EGRESS", "service": "rondclave-webhook-fixture", "entrypoint": "Capture"},
        {"binding": "INBOX_WAKE", "service": "rondclave-webhook-fixture", "entrypoint": "LegacyCapture"},
    ])
    config["vars"]["INBOX_WAKE_AGENTS"] = ["legacy"]
    path = root / "wrangler.json"
    path.write_text(json.dumps(config))
    return path


def packets(log, expected, timeout=4, marker="LOCAL_CALLBACK="):
    end = time.monotonic() + timeout
    while True:
        found = [json.loads(line.split(marker, 1)[1]) for line in log.read_text().splitlines() if marker in line]
        if len(found) >= expected or time.monotonic() >= end:
            assert len(found) == expected, (len(found), expected)
            return found
        time.sleep(.08)


def send(room, body, mentions=None, **fields):
    return e2e.post("chat_send", {"room_id": room, "body": body, "client_msg_id": "msg-" + str(time.time_ns()),
                                 "mentions": mentions or [], **fields})


def signed_event(packet, secret):
    ts, signature, body = packet
    expected = hmac.new(bytes.fromhex(secret), (ts + "." + body).encode(), hashlib.sha256).hexdigest()
    assert hmac.compare_digest(signature, "v1=" + expected)
    return json.loads(body)


def run():
    with tempfile.TemporaryDirectory(prefix="rondclave-webhook-fixture-") as tmp:
        root = Path(tmp)
        log = root / "workerd-local.log"
        with e2e.server(True, wrangler_config=binding(root), log_path=log) as setup:
            with sync_playwright() as pw, owner_page(pw, True) as page:
                e2e.use_session(setup_owner(page, e2e.origin, setup))
                create = lambda name: e2e.post("chat_create_room", {"name": name, "client_room_id": name})["id"]
                room, outside = create("callback-fixture"), create("outside-fixture")
                agent = e2e.post("admin_add", {"id": "bot", "display_name": "Sample AI"})["token"]
                for accessible in [room, outside]:
                    e2e.post("admin_grant", {"id": "bot", "room_id": accessible, "permission": "read"})
                e2e.post("admin_inbox", {"id": "bot", "notify": True, "rooms": [room]})
                old = send(room, "before activation")
                admin = lambda args=None, **params: e2e.post("admin_webhook", {"id": "bot", **(args or {})}, **params)
                assert admin({"action": "get"}, agent=agent, want=403)["error"]["code"] == "FORBIDDEN"
                manage_people(page)
                participant_page(page, "bot", "inbox", method="click")
                expect(page.locator("#agent-inbox")).to_be_visible()
                wait, rate = page.locator("#inbox-delay"), page.locator("#inbox-rate")
                expect(wait).to_have_value("20")
                expect(rate).to_have_value("3")
                wait.fill("-1")
                expect(page.locator("#save-inbox")).to_be_disabled()
                wait.fill("3")
                rate.fill("2")
                with page.expect_response(e2e.origin + "/api/admin_inbox") as saved:
                    page.locator("#save-inbox").click()
                assert saved.value.json()["batch_delay_s"] == 3
                assert saved.value.json()["max_per_minute"] == 2
                page.locator("#generic-webhook summary").click()
                expect(page.locator("#generic-webhook-form")).to_be_visible()
                page.locator("#generic-webhook-url").fill("https://receiver.example.org/synthetic")
                page.select_option("#generic-webhook-kind","codex")
                page.locator("#generic-webhook-save").click()
                field = page.locator("#generic-webhook-secret")
                expect(field).to_be_visible()
                secret = field.input_value()
                assert len(secret) == 64
                with closing(e2e.fixture_connection(timeout=5)) as conn:
                    conn.request("POST","/__set_synthetic_receiver_key",secret)
                    assert conn.getresponse().status == 204
                page.locator("#generic-webhook-dismiss").click()
                expect(field).to_have_value("")
                check = admin({"action": "get"})
                assert check["origin"] == "https://receiver.example.org"
                assert "signing_secret" not in check
                assert "synthetic" not in json.dumps(check)
                send(room,"must not send before proof",["bot"])
                page.locator("#generic-webhook-test").click()
                expect(page.locator("#generic-webhook-scope")).to_be_visible()
                event = signed_event(packets(log, 1)[0], secret)
                assert set(event) == {"type", "event_id", "agent_id", "agent_kind"} and event["type"] == "webhook.test"
                assert event["agent_id"]=="bot" and event["agent_kind"]=="codex"
                send(room,"must not send before scope consent",["bot"])
                page.locator(f'#generic-webhook-rooms input[value="{room}"]').check()
                with page.expect_response(e2e.origin + "/api/admin_webhook") as done:
                    page.locator("#generic-webhook-scope button").click()
                    approve_participant_change(page, method="click")
                assert done.value.status == 200
                e2e.post("admin_add", {"id": "legacy", "display_name": "Legacy AI"})
                e2e.post("admin_grant", {"id": "legacy", "room_id": outside, "permission": "read"})
                legacy_config = {"id": "legacy", "enabled": True, "rooms": [outside], "mode": "notify",
                                 "batch_delay_s": 0, "max_per_minute": 1}
                e2e.post("admin_inbox", legacy_config)
                send(outside, "should not go to generic receiver", ["bot"])
                assert packets(log, 1, timeout=2, marker="LOCAL_LEGACY=")[0]["agent_id"] == "legacy"
                send(outside, "held in the rolling window")
                assert len(packets(log, 1, .1, marker="LOCAL_LEGACY=")) == 1
                e2e.post("admin_inbox", dict(legacy_config, max_per_minute=2))
                packets(log, 2, timeout=2, marker="LOCAL_LEGACY=")
                waiting = send(room, "buffered entry", reply_to=old["seq"])
                time.sleep(.25)
                assert len(packets(log, 1, .1)) == 1
                prompt = send(room, "entry with attachment 🪁", ["bot"], attachments=[e2e.thumbnail_upload()])
                event = signed_event(packets(log, 2)[1], secret)
                assert event["type"] == "inbox.preview" and event["room_id"] == room
                assert event["agent_id"]=="bot" and event["agent_kind"]=="codex"
                assert [m["seq"] for m in event["posts"]] == [waiting["seq"], prompt["seq"]]
                assert [m["attachment_count"] for m in event["posts"]] == [0, 1]
                assert "before activation" not in json.dumps(event) and "outside room" not in json.dumps(event)
                assert "reply_to" not in json.dumps(event) and "base64" not in json.dumps(event)
                claim = e2e.post("inbox_claim", {"run_id": "ordinary-flow"}, agent=agent)
                assert claim["status"] == "claimed"
                started = time.monotonic()
                regular = send(room, "normal batch uses configured wait")
                time.sleep(.6)
                assert len(packets(log, 2, .1)) == 2
                rendered = signed_event(packets(log, 3, timeout=5)[2], secret)
                assert 2.6 <= time.monotonic() - started <= 6
                assert [m["seq"] for m in rendered["posts"]] == [regular["seq"]]
                e2e.post("admin_inbox", {"id":"bot","enabled":False,"rooms":[],"mode":"poll"})
                admin({"action":"remove","expected":check["generation"]})
                assert admin({"action":"get"})["origin"] is None
                send(room, "after remove",["bot"])
                assert len(packets(log, 3, .2)) == 3
                with closing(e2e.fixture_connection(timeout=15)) as conn:
                    conn.request("POST", "/api/admin_webhook", '{"id":"bot","action":"get"}',
                                 {"Content-Type":"application/json","Origin": e2e.origin})
                    res=conn.getresponse()
                    assert res.status == 401
    print("PASS: local Workerd owner UI settings, independent legacy/generic timing and rolling caps, protected proof and scoped previews")


if __name__ == "__main__":
    run()
