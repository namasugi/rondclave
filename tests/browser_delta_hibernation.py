#!/usr/bin/env python3
"""Loopback Workerd lifecycle gate, with actual hibernatable sockets.

The temporary test wrapper keeps a fixture phase in its own KV, so the next
real constructor can receive another deployment binding without restarting
the runtime (which would disconnect all sockets). It verifies a new instance
and the sockets restored into it. It doesn't model the edge deployment plane.
Optionally run direct downgrade against a prebuilt, stock --legacy-worker too.
"""
import argparse
from contextlib import ExitStack, closing, contextmanager
import json
import os
from pathlib import Path
import ssl
import sys
import tempfile
import time

from websockets.exceptions import ConnectionClosedError, InvalidStatus
from websockets.sync.client import connect

sys.dont_write_bytecode = True
from browser_delta_workerd_wire import e2e, read, register, snapshot

TAG = "browser-delta:v3"
PING = "rclv-delta-ping/v3"
PONG = "rclv-delta-pong/v3"


@contextmanager
def config(legacy):
    """Only this generated test bundle contains any fixture route or controls."""
    with tempfile.TemporaryDirectory(prefix="rclv-hibernation-fixture-") as folder:
        folder = Path(folder)
        cfg = json.loads((e2e.ROOT / "wrangler.jsonc").read_text())
        cfg.pop("$schema", None)
        cfg.pop("build", None)
        cfg.update(name="rondclave-hibernation-fixture", main="test.mjs")
        (folder / "wrangler.jsonc").write_text(json.dumps(cfg))
        source = json.dumps(str(e2e.ROOT / "cloud/worker.js"))
        old_import = ("import Old, {Hub as OldHub} from " + json.dumps(str(legacy)) + ";"
                      if legacy else "const Old = undefined, OldHub = undefined;")
        (folder / "test.mjs").write_text("""
import {DurableObject} from "cloudflare:workers";
import App,{Hub as RealHub} from SOURCE;
LEGACY_IMPORT
const TAG = "browser-delta:v3";
const PHASE = "_fixture_browser_phase";
class MeasuredHub extends DurableObject {
  constructor(ctx, env) {
    super(ctx,env);
    this.phase=ctx.storage.kv.get(PHASE) ?? "on";
    this.before=ctx.getWebSockets().filter(s=>s.readyState===WebSocket.OPEN).length;
    this.instance=crypto.randomUUID();
    this.inner=this.phase==="legacy" ? new OldHub(ctx,env) :
      new RealHub(ctx,{...env,RCLV_BROWSER_DELTA:this.phase==="off"?"0":"1",
                      ...(this.phase==="maintenance" ? {MAINTENANCE:"closed"} : {})});
  }
  alarm(...args){return this.inner.alarm(...args);}
  webSocketMessage(...args){return this.inner.webSocketMessage(...args);}
  webSocketClose(...args){return this.inner.webSocketClose(...args);}
  async fetch(req) {
    const path=new URL(req.url).pathname;
    if (path==="/_fixture/state") return Response.json({
      phase:this.phase,instance:this.instance,before:this.before,
      open:this.ctx.getWebSockets().filter(s=>s.readyState===WebSocket.OPEN).length,
      tagged:this.ctx.getWebSockets(TAG).filter(s=>s.readyState===WebSocket.OPEN).length,
      auto:this.ctx.getWebSocketAutoResponse()?.request ?? null
    });
    if (path.startsWith("/_fixture/phase/")) {
      const next=path.split("/").at(-1);
      if (!["off","legacy","maintenance"].includes(next) || next==="legacy" && !OldHub)
        return new Response(null,{status:400});
      this.ctx.storage.kv.put(PHASE,next);
      return Response.json({instance:this.instance});
    }
    if (path==="/_fixture/untagged") {
      const wire=this.ctx.getWebSockets(TAG).find(s=>s.readyState===WebSocket.OPEN);
      const {subscriber}=wire.deserializeAttachment();
      const [client,server]=Object.values(new WebSocketPair());
      this.ctx.acceptWebSocket(server,["viewer:"+subscriber.viewer]);
      // Prior staging shape with no protocol tag and no legacy exclusion.
      server.serializeAttachment({browser:true,subscriber,cursor:0});
      return new Response(null,{status:101,webSocket:client});
    }
    if (path==="/_fixture/adapter") {
      // Non-browser, independently tagged attached peer. No agent or writes.
      const [client,server]=Object.values(new WebSocketPair());
      this.ctx.acceptWebSocket(server,["fixture-adapter"]);
      server.serializeAttachment({wake:true});
      return new Response(null,{status:101,webSocket:client});
    }
    const response=await this.inner.fetch(req);
    if (response.status===101) return response;
    const h=new Headers(response.headers);
    h.set("x-fixture-do-hops","1");
    h.set("x-fixture-hub-phase",this.phase);
    return new Response(response.body,{status:response.status,headers:h});
  }
}
export {MeasuredHub as Hub};
export default {fetch(req,env,ctx) {
  const url=new URL(req.url);
  if (url.origin!==env.RCLV_ORIGIN) return new Response(null,{status:403});
  if (url.pathname.startsWith("/_fixture/")) {
    const upgrade=req.headers.get("Upgrade")==="websocket";
    return env.HUB.get(env.HUB.idFromName("main")).fetch("https://hub.internal"+url.pathname,{
      ...(upgrade ? {headers:{Upgrade:"websocket"}} : {})});
  }
  const phase=req.headers.get("x-fixture-edge");
  return phase==="legacy" ? Old.fetch(req,env,ctx) :
    App.fetch(req,{...env,RCLV_BROWSER_DELTA:phase==="off"?"0":"1"},ctx);
}};
""".replace("SOURCE", source).replace("LEGACY_IMPORT", old_import))
        yield folder / "wrangler.jsonc"


def request(path, method="GET", body=None, phase=None, expected=200):
    h = {"Origin": e2e.origin, "Cookie": e2e.cookie}
    if body is not None:
        h["Content-Type"] = "application/json"
    if phase is not None:
        h["x-fixture-edge"] = phase
    with closing(e2e.fixture_connection(8)) as conn:
        conn.request(method, path, json.dumps(body) if body is not None else None, h)
        r = conn.getresponse()
        raw = r.read()
        assert r.status == expected, (path, r.status, expected, raw[:120])
        return json.loads(raw), r.headers


def status():
    return request("/_fixture/state")[0]


def ws(path, protocols=None, phase=None):
    h = {"Cookie": e2e.cookie}
    if phase:
        h["x-fixture-edge"] = phase
    # Synthetic fixture only, paired with Wrangler's temporary loopback TLS.
    return connect(f"wss://localhost:{e2e.port}{path}", origin=e2e.origin,
                   additional_headers=h, ssl=ssl._create_unverified_context(),
                   proxy=None, compression=None, open_timeout=8, close_timeout=3,
                   subprotocols=protocols)


def no_frame(wire):
    try:
        wire.recv(timeout=.15)
        raise AssertionError("unexpected frame")
    except TimeoutError:
        pass


def close_code(wire, expect):
    try:
        wire.recv(timeout=4)
        raise AssertionError("peer remained open")
    except ConnectionClosedError as e:
        assert e.rcvd is not None and e.rcvd.code == expect, (expect, e.rcvd)


def change(phase, old_instance):
    reply, _ = request("/_fixture/phase/" + phase)
    assert reply["instance"] == old_instance
    # Wait for actual Workerd idle eviction with the same live network peers.
    # No test client sends a scope command during the idle interval.
    time.sleep(13)


def run(phase, legacy=None):
    log_home = os.environ.get("RCLV_HIBERNATION_LOG_DIR")
    log = Path(log_home, "hibernation-" + phase + ".log") if log_home else None
    with config(legacy) as cfg, e2e.server(True, wrangler_config=cfg, log_path=log) as setup, ExitStack() as peers:
        register(setup)
        a = e2e.post("chat_create_room", {"name":"Hibernation fixture","client_room_id":"hibernate-fixture"})["id"]
        boot, release = snapshot()
        protocol = ["rclv-delta-v3", boot["live_admission"]]
        native_legacy = peers.enter_context(ws("/ws"))
        active = peers.enter_context(ws("/ws/live", protocol))
        quiet = peers.enter_context(ws("/ws/live", protocol))
        adapter = peers.enter_context(ws("/_fixture/adapter"))
        active.send(json.dumps({"type":"scope","request":1,"room":a}))
        read(active,"snapshot",1,a,release)
        quiet.send(PING)
        assert quiet.recv(timeout=4) == PONG
        no_frame(quiet)
        none_tag = peers.enter_context(ws("/_fixture/untagged")) if phase=="off" else None
        for meta_peer in (adapter,none_tag):
            if meta_peer is not None:
                meta_peer.send(PING)
                assert meta_peer.recv(timeout=4)==PONG
        before = status()
        assert before["phase"]=="on" and before["tagged"]==2
        assert before["open"]==(5 if none_tag else 4) and before["auto"]==PING

        change(phase, before["instance"])

        if phase == "off":
            reply, h = request("/api/browser_sync","POST",{},phase="off")
            assert reply["person"]["id"]=="boss"
            assert h["x-rondclave-live"]=="hints-ws" and h["x-fixture-hub-phase"]=="off"
            after = status()
            assert after["instance"]!=before["instance"], "must test a real constructor after eviction"
            assert after["before"]==5 and after["auto"] is None
            for label,socket in (("active",active),("quiet",quiet),("untagged",none_tag)):
                try:
                    close_code(socket,4002)
                except (TimeoutError, AssertionError) as e:
                    raise AssertionError((label,after,status())) from e
            assert status()["open"]==2
            try:
                with ws("/ws/live",protocol,phase="off"):
                    raise AssertionError("OFF accepted a fresh v3 peer")
            except InvalidStatus as denied:
                assert denied.response.status_code==404
            request("/api/chat_send","POST",{"room_id":a,"body":"off commit","client_msg_id":"off"},
                    phase="off")
            assert native_legacy.recv(timeout=4)=="update"
            no_frame(adapter)
            with ws("/ws",phase="off") as reconnect:
                request("/api/chat_send","POST",{"room_id":a,"body":"legacy reconnect","client_msg_id":"hint"},
                        phase="off")
                assert reconnect.recv(timeout=4)=="update"
            print("PASS real Workerd reinit ON→OFF: active/quiet/untagged v3 closed, heartbeat cleared, existing and reconnected legacy fanout, unrelated peer preserved",flush=True)
        elif phase == "legacy":
            # Intentionally skip OFF to test only the backwards sentinel,
            # not a supported rollback procedure.
            request("/api/chat_send","POST",{"room_id":a,"body":"old binary commit","client_msg_id":"old"},
                    phase="legacy")
            after=status()
            assert after["phase"]=="legacy" and after["instance"]!=before["instance"]
            assert after["before"]==4 and after["tagged"]==2
            assert native_legacy.recv(timeout=4)=="update"
            for socket in (active,quiet,adapter):
                no_frame(socket)
            quiet.send(json.dumps({"type":"scope","request":1,"room":a}))
            close_code(quiet,4000)
            print("PASS exact older Workerd fanout remains usable with already-hibernated hardened v3 attachments",flush=True)
        else:
            # This scope command wakes the object on its next phase; no HTTP
            # calls or stale application frame act as its wake-up trigger.
            active.send(json.dumps({"type":"scope","request":2,"room":a}))
            close_code(active,4002)
            after=status()
            assert after["phase"]=="maintenance" and after["instance"]!=before["instance"]
            native_legacy.send("scope")
            close_code(native_legacy,4000)
            print("PASS reinitialized prior v3 client cannot rescope when Hub maintenance is closed; legacy control behavior unchanged",flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--legacy-worker", type=Path)
    args = parser.parse_args()
    run("off")
    run("maintenance")
    if args.legacy_worker:
        worker = args.legacy_worker.resolve(strict=True)
        assert worker.is_file() and (worker.parent/"build/rondclave.wasm").is_file()
        run("legacy", worker)
