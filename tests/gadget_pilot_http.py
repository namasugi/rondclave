#!/usr/bin/env python3
"""Real localhost Workerd + seeded owner session, with a fake provider. No live connection."""
from contextlib import closing
import hashlib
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

from websockets.sync.client import connect
from websockets.exceptions import InvalidStatus

sys.dont_write_bytecode = True
import e2e  # noqa: E402

ROOM, OTHER = "a"*32, "b"*32
AGENT, DOTS = "muse-pilot-fixture", "fake-dots"
BASE, MARKER = "/connectors/muse/gadget/v1/", "Pilot synthetic marker"

def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()

def fixture(root,browser_token,*,real_relay=False):
    cfg=json.loads((e2e.ROOT/"wrangler.jsonc").read_text())
    cfg.pop("$schema",None)
    cfg.pop("build",None)
    for pattern in ("adapters/muse/relay.js","cloud/*.js", "cloud/build/*", "src/*.sql", "web/*.html", "web/*.webmanifest", "web/*.css", "web/*.png", "web/*.svg"):
        for src in e2e.ROOT.glob(pattern):
            dest=root/src.relative_to(e2e.ROOT)
            dest.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(src,dest)
    (root/"node_modules").symlink_to(e2e.ROOT/"node_modules",target_is_directory=True)
    (root/"fixture.js").write_text(f"""
import {{WorkerEntrypoint}} from "cloudflare:workers";
export {{default}} from "./cloud/worker.js";
import {{Hub}} from "./cloud/worker.js";
export class FixtureHub extends Hub {{
  constructor(ctx,env) {{
    super(ctx,env);
    // Seed only a synthetic recent session for this localhost fixture.
    ctx.blockConcurrencyWhile(async () => {{
      const enc=new TextEncoder(), token={json.dumps(browser_token)};
      if (token === null) return; // Real browser fixture must sign in normally.
      const key=await crypto.subtle.importKey("raw",enc.encode(await this.owner),
        {{name:"HMAC",hash:"SHA-256"}},false,["sign"]);
      const mac=await crypto.subtle.sign("HMAC",key,enc.encode(JSON.stringify(["browser-session",token])));
      const hash=Array.from(new Uint8Array(mac),x=>x.toString(16).padStart(2,"0")).join("");
      const now=Math.floor(Date.now()/1000);
      ctx.storage.transactionSync(() => {{
        ctx.storage.sql.exec("INSERT OR IGNORE INTO passkeys(id,identity_id,user_id,credential,stamp,created_at) VALUES('fixture','boss','fixture','fixture','fixture',?)",now);
        ctx.storage.sql.exec("INSERT OR IGNORE INTO browser_sessions(hash,passkey_id,created_at,expires) VALUES(?,'fixture',?,?)",hash,now,now+600);
      }});
    }});
    ctx.storage.transactionSync(() => {{
      for (const room of {json.dumps([ROOM,OTHER])}) {{
        ctx.storage.sql.exec("INSERT OR IGNORE INTO rooms(id,name,topic,created_by,created_at,client_room_id) VALUES(?,'Synthetic','','boss',0,?)",room,room);
        ctx.storage.sql.exec("INSERT OR IGNORE INTO room_policy VALUES(?,'private')",room);
      }}
    }});
  }}
}}
async function note(req,url,label) {{
  if(req.url!==url || req.headers.has("Authorization") || req.headers.has("Cookie"))
    return new Response(null,{{status:400}});
  console.log(label+JSON.stringify(await req.json()));
  // An ambiguous pilot response must not trigger a second wake.
  return new Response(null,{{status:label==="PILOT=" ? 502 : 204}});
}}
export class Pilot extends WorkerEntrypoint {{
  fetch(req) {{
    if (req.url==="https://pilot.internal/listen" && req.method==="GET" &&
        req.headers.get("Upgrade")==="websocket" && req.headers.has("Authorization") &&
        !req.headers.has("Cookie") && !req.headers.has("Origin")) {{
      const [client, server]=Object.values(new WebSocketPair());
      server.accept();
      server.send("fixture-ws");
      return new Response(null,{{status:101, webSocket:client}});
    }}
    return note(req,"https://pilot.internal/wake","PILOT=");
  }}
}}
export class Old extends WorkerEntrypoint {{
  fetch(req) {{return note(req,"https://inbox.internal/wake","OLD=");}}
}}
""")
    cfg.update(main="fixture.js",name="muse-pilot-fixture",services=[
        {"binding":"MUSE_PILOT_WAKE","service":"muse-pilot-fixture","entrypoint":"Pilot"},
        {"binding":"INBOX_WAKE","service":"muse-pilot-fixture","entrypoint":"Old"},
    ])
    cfg["vars"]["INBOX_WAKE_AGENTS"]=[DOTS]
    cfg["durable_objects"]["bindings"][0]["class_name"]="FixtureHub"
    cfg["migrations"][0]["new_sqlite_classes"]=["FixtureHub"]
    if real_relay:
        wrapper=root/"fixture.js"
        text=wrapper.read_text()
        start=text.index("export class Pilot extends")
        end=text.index("export class Old extends",start)
        wrapper.write_text(text[:start]+
            'export {MusePilotWake as Pilot,MuseBridge} from "./adapters/muse/relay.js";\n'+text[end:])
        cfg["durable_objects"]["bindings"].append({"name":"MUSE_BRIDGE","class_name":"MuseBridge"})
        cfg["migrations"][0]["new_sqlite_classes"].append("MuseBridge")
    path=root/"wrangler.json"
    path.write_text(json.dumps(cfg))
    return path

def pilot(op,data,*,key=None,owner=False,want=200):
    hdr={"Content-Type":"application/json"}
    if key: hdr["Authorization"]="Bearer "+key
    if owner: hdr.update(Origin=e2e.origin,Cookie=e2e.cookie)
    with closing(e2e.fixture_connection(10)) as conn:
        conn.request("POST",BASE+op,json.dumps(data),hdr)
        r=conn.getresponse()
        raw=r.read()
        assert r.status==want,(op,r.status,raw)
        assert not r.getheader("X-Rondclave-Gadget-ABI")
        if key: assert key.encode() not in raw
        return json.loads(raw)

def events(log,label,n):
    end=time.monotonic()+12
    while True:
        hits=[json.loads(s.split(label,1)[1]) for s in log.read_text().splitlines() if label in s]
        if len(hits)==n: return hits
        assert len(hits)<n and time.monotonic()<end,(label,len(hits),n)
        time.sleep(.1)

def send(room,draft,mention,body=MARKER):
    return e2e.post("chat_send",{"room_id":room,"body":body,"client_msg_id":draft,
        "epoch":0,"mentions":[mention]})

def native_form(*, origin=None, body="", use_cookie=True, content_type="application/x-www-form-urlencoded", target="prepare-form"):
    hdr={"Content-Type":content_type}
    if origin is not None:
        hdr["Origin"]=origin
    if use_cookie:
        hdr["Cookie"]=e2e.cookie
    with closing(e2e.fixture_connection(10)) as conn:
        conn.request("POST",BASE+target,body,hdr)
        r=conn.getresponse()
        return r.status, r.getheader("Content-Type"), r.read()

def socket(credential,*,receive=True,expect=101):
    url=e2e.origin.replace("https://","wss://",1)+BASE+"listen"
    try:
        with connect(url,ssl=ssl._create_unverified_context(),proxy=None,
                     additional_headers={"Authorization":"Bearer "+credential}) as ws:
            assert expect==101
            if receive: assert ws.recv(timeout=5)=="fixture-ws"
    except InvalidStatus as err:
        assert err.response.status_code==expect,(err.response.status_code,expect)

def setup_ui(cookie=None):
    with closing(e2e.fixture_connection(10)) as conn:
        conn.request("GET",BASE+"setup",headers={"Cookie":cookie} if cookie else {})
        r=conn.getresponse()
        return r.status,r.read()

def smoke(log, key, relay_key):
    assert setup_ui()[0]==401
    status,html=setup_ui(e2e.cookie)
    assert status==200 and b"pilot-prepare" in html and relay_key.encode() not in html
    assert b"prepare-form" in html and b"setup.js" not in html
    assert native_form()[0]==403
    assert native_form(origin="https://wrong.invalid")[0]==403
    assert native_form(origin="null")[0]==403
    assert native_form(origin=e2e.origin,use_cookie=False)[0]==401
    assert native_form(origin=e2e.origin,body="ignored=value")[0]==400
    assert native_form(origin=e2e.origin,content_type="application/json")[0]==400
    assert native_form(origin=e2e.origin,target="prepare-form?room_id=fixture")[0]==400
    ready, ctype, receipt=native_form(origin=e2e.origin)
    assert ready==200 and ctype.startswith("text/html")
    assert b"pilot-channel-id" in receipt and b"pilot-route-id" in receipt
    assert relay_key.encode() not in receipt and key.encode() not in receipt
    socket(relay_key)
    pilot("prepare",{},want=403)
    pilot("prepare",{"room_id":OTHER},owner=True,want=400)
    prepared=pilot("prepare",{},owner=True)
    assert set(prepared)=={"prepared","channel_id","route_id"} and prepared["prepared"] is True
    assert pilot("prepare",{},owner=True)==prepared
    assert e2e.post("admin_inbox",{"id":AGENT})["mode"]=="poll"
    token=e2e.post("admin_add",{"id":DOTS,"display_name":"Fixture Dots"})["token"]
    e2e.post("admin_grant",{"id":DOTS,"room_id":OTHER,"permission":"read"})
    e2e.post("admin_grant",{"id":DOTS,"room_id":ROOM,"permission":"read"})
    e2e.post("admin_inbox",{"id":DOTS,"enabled":True,"rooms":[OTHER,ROOM],"mode":"notify"})
    old_muse="old-muse-fixture"
    old_token=e2e.post("admin_add",{"id":old_muse,"display_name":"Fixture Muse V2","kind":"muse"})["token"]
    e2e.post("admin_grant",{"id":old_muse,"room_id":ROOM,"permission":"read"})
    e2e.post("admin_inbox",{"id":old_muse,"enabled":True,"rooms":[ROOM],"mode":"poll"})
    send(OTHER,"unrelated",DOTS)
    assert events(log,"OLD=",1)[0]["agent_id"]==DOTS and events(log,"PILOT=",0)==[]
    pilot("claim",{"run_id":"sample","batch_id":"d"*64},key=token,want=401)
    e2e.post("chat_whoami",agent=key,want=401)
    send(ROOM,"new approved",AGENT)
    event=events(log,"PILOT=",1)[0]
    assert set(event)=={"type","agent_id","channel_id","batch_id"} and event["agent_id"]==AGENT
    args={"run_id":"local","batch_id":event["batch_id"]}
    pilot("claim",dict(args,batch_id="e"*64),key=key,want=409)
    claim=pilot("claim",args,key=key)
    assert set(claim)=={"status","batch_id","claim_id","route_id","side_chat_hash"} and claim["batch_id"]==event["batch_id"]
    assert event["channel_id"]==prepared["channel_id"] and claim["route_id"]==prepared["route_id"]
    args["claim_id"]=claim["claim_id"]
    authorized=pilot("authorize",args,key=key)
    assert authorized==dict(claim,status="authorized")
    pilot("authorize",dict(args,claim_id="1"*64),key=key,want=409)
    page=pilot("page",args,key=key)
    assert page=={"status":"page","body":MARKER,"receipt":page["receipt"]}
    args["receipt"]=page["receipt"]
    pilot("finish",dict(args,reply={"body":"denied"}),key=key,want=400)
    for _ in range(2): assert pilot("finish",args,key=key)=={"status":"finished"}
    pilot("authorize",{k:v for k,v in args.items() if k!="receipt"},key=key,want=409)
    assert len(events(log,"PILOT=",1))==1 and len(events(log,"OLD=",1))==1
    assert e2e.post("inbox_claim",{"room_id":ROOM,"run_id":"muse before normal"},agent=old_token)["status"]=="empty"
    send(ROOM,"normal same room",DOTS,"Ordinary conversation still reaches same-room subscriptions")
    assert events(log,"OLD=",2)[1]["agent_id"]==DOTS
    assert e2e.post("inbox_claim",{"room_id":ROOM,"run_id":"muse after normal"},agent=old_token)["status"]=="claimed"
    e2e.post("admin_revoke",{"id":AGENT})
    pilot("finish",args,key=key,want=401)
    time.sleep(1)
    assert len(events(log,"PILOT=",1))==1 and len(events(log,"OLD=",2))==2

if __name__=="__main__":
    subprocess.run(["sh","scripts/build-worker.sh"],check=True)
    with tempfile.TemporaryDirectory(prefix="rclv-gadget-dispatch-") as tmp:
        root=Path(tmp)
        browser_token=secrets.token_hex(32)
        wrapper=fixture(root,browser_token)
        key="mg1_"+secrets.token_hex(32)
        relay_key=secrets.token_hex(32)
        now=int(time.time())
        cfg=dict(agent=AGENT,room=ROOM,marker_hash=sha(MARKER),side_chat_hash=sha("fixture sidechat"),relay_key_hash=sha(relay_key),key_hash=sha(key),issued=now-1,expires=now+300)
        with e2e.server(True,wrangler_config=wrapper):
            pilot("claim",{"run_id":"off","batch_id":"d"*64},key=key,want=404)
            assert setup_ui()[0]==404
        with e2e.server(True,wrangler_config=wrapper,variables={"RCLV_GADGET_PILOT":json.dumps(cfg)},
                        log_path=root/"local.log"):
            e2e.cookie="__Host-rondclave="+browser_token
            smoke(root/"local.log",key,relay_key)
        real=root/"real-relay"
        real.mkdir()
        relay=fixture(real,browser_token,real_relay=True)
        port=e2e.free_port()
        vars=dict(RCLV_GADGET_PILOT=json.dumps(cfg),MUSE_PILOT_ONLY="1",MUSE_PILOT_CHANNEL="a"*64,
                  MUSE_PILOT_EXPIRES=str(cfg["expires"]),MUSE_AGENT=AGENT,MUSE_RELAY_SHA256=sha(relay_key),
                  MUSE_ORIGIN=f"https://localhost:{port}")
        with patch.object(e2e,"free_port",side_effect=[port,e2e.free_port()]):
            with e2e.server(True,wrangler_config=relay,variables=vars,log_path=root/"real-local.log"):
                socket(relay_key,receive=False)
                socket("9"*64,receive=False,expect=401)
    print("PASS: Workerd one-shot pilot, unchanged Dots, and actual private relay WebSocket")
