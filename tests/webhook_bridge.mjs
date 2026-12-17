import assert from "node:assert/strict";
import http from "node:http";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { HUB_REQUEST, INGRESS_PATH } from "../adapters/webhook/bridge-protocol.mjs";
import { bridge } from "../adapters/webhook/bridge-worker.mjs";
import { webhookIngress } from "../adapters/webhook/ingress.mjs";

const endpoint = "https://bridge.example.org"+INGRESS_PATH;
const secret = "41".repeat(32);
const now = 1800000000000;
const config = {RCLV_EGRESS_ENDPOINT:endpoint,RCLV_EGRESS_HMAC_KEY:secret,
  RCLV_EGRESS_ACCESS_ID:"fake-id",RCLV_EGRESS_ACCESS_SECRET:"fake-secret"};
const env = {url:"https://callback.example.org/synthetic",body:"fixture only",timestamp:"1800000000",signature:"v1="+"9".repeat(64)};
const pending = () => new Request(HUB_REQUEST,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(env)});
const noCall = () => assert.fail("must not forward");

test("optional bridge targets only the fixed ingress; ingress authenticates raw bytes and strips all hops",async()=>{
  let delivered=0, signed;
  const handler=await webhookIngress(secret,{now:()=>now, deliver:async request=>{
    delivered++;
    assert.equal(request.url,HUB_REQUEST);
    assert.deepEqual([...request.headers.keys()],["content-type"]);
    assert.deepEqual(await request.json(),env);
    return new Response(null,{status:204,headers:{"X-Rclv-Probe-Proof":"e".repeat(64)}});
  }});
  const send=async (url, init)=>{
    assert.equal(url,endpoint);
    assert.equal(init.redirect,"manual");
    assert.equal(init.headers["CF-Access-Client-Id"],"fake-id");
    assert.equal(init.headers["CF-Access-Client-Secret"],"fake-secret");
    const request=new Request(url,init);
    signed=request.clone();
    return handler(request);
  };
  const got=await bridge(pending(),config,{send,now:()=>now,nonce:()=>new Uint8Array(16).fill(21)});
  assert.equal(got.status,204);
  assert.equal(got.headers.get("X-Rclv-Probe-Proof"),"e".repeat(64));
  assert.equal((await handler(signed.clone())).status,409);
  const tampered=new Request(endpoint,{method:"POST",headers:signed.headers,body:"changed-body"});
  assert.equal((await handler(tampered)).status,401);
  assert.equal(delivered,1);
});

test("rejects unconfigured/noncanonical ingress, signature expiry, and redirect responses",async()=>{
  for (const url of [undefined,"http://bridge.example.org"+INGRESS_PATH,
    "https://127.0.0.1"+INGRESS_PATH,"https://bridge.example.org/not-fixed","https://bridge.example.org"+INGRESS_PATH+"?x"]){
    assert.ok(!(await bridge(pending(),{...config,RCLV_EGRESS_ENDPOINT:url},{send:noCall})).ok);
  }
  const handler=await webhookIngress(secret,{now:()=>now+31000,deliver:noCall});
  const old=await bridge(pending(),config,{now:()=>now,send:(url,init)=>handler(new Request(url,init))});
  assert.equal(old.status,502);
  const redirect=await bridge(pending(),config,{now:()=>now,send:()=>{
    return new Response(null,{status:307,headers:{Location:"https://other.example.org/never"}});
  }});
  assert.equal(redirect.status,502);
});

test("optional Node entry point starts on loopback and refuses unauthenticated ingress",async()=>{
  const reservation=http.createServer();
  reservation.listen(0,"127.0.0.1");
  await once(reservation,"listening");
  const port=reservation.address().port;
  await new Promise(resolve=>reservation.close(resolve));
  const child=spawn(process.execPath,[fileURLToPath(new URL("../adapters/webhook/run-egress.mjs",import.meta.url))],
    {env:{...process.env,RCLV_EGRESS_HMAC_KEY:secret,RCLV_EGRESS_PORT:String(port)},stdio:["ignore","pipe","ignore"]});
  const exited=once(child,"exit");
  try {
    const started=await Promise.race([once(child.stdout,"data"),exited]);
    assert.match(String(started[0]),/listening on loopback/);
    const local="http://127.0.0.1:"+port;
    assert.equal((await fetch(local+INGRESS_PATH,{method:"POST",headers:{"Content-Type":"application/json"},body:"{}"})).status,401);
    assert.equal((await fetch(local+"/")).status,404);
  } finally { child.kill(); await exited; }
});
