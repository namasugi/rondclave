import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import test from "node:test";
import { MAX_BODY, publicAddress, routeWebhookEgress } from "../adapters/webhook/egress.mjs";

const handoff = "https://rondclave-webhook.internal/v1/deliver";
const endpoint = "https://receiver.example.org/opaque/callback";
const body = JSON.stringify({type:"inbox.preview",event_id:"a".repeat(64),posts:[{text:"fixtures only 🐚"}]});
const envelope={url:endpoint,body,timestamp:"1800000000",signature:"v1="+"b".repeat(64)};
function inbound(value=envelope, extras={}) {
  return new Request(handoff,{method:"POST",headers:{"Content-Type":"application/json",...extras},
    body:JSON.stringify(value)});
}
const ip={address:"1.1.1.1",family:4};
const publicLookup=async () => [ip];
const notCalled=()=>assert.fail("must not connect");
function fakePeer(status, headers={}, inspect=null) {
  const stats={called:0,destroyed:0,body:null};
  const request=(opts, receive)=>{
    stats.called++;
    inspect?.(opts);
    const req=new EventEmitter();
    req.end=payload=>{
      stats.body=payload;
      receive({statusCode:status,headers,destroy:()=>{stats.destroyed++;}});
    };
    return req;
  };
  return {request,stats};
}

test("validates one DNS snapshot, pins that address and still verifies the original TLS hostname",async()=>{
  let resolutions=0;
  const peer=fakePeer(201,{},opts=>{
    assert.equal(opts.hostname,"receiver.example.org");
    assert.equal(opts.servername,opts.hostname);
    assert.equal(opts.rejectUnauthorized,true);
    assert.equal(opts.agent,false);
    assert.equal(opts.family,4);
    assert.equal(opts.port,443);
    assert.equal(opts.path,"/opaque/callback");
    assert.equal(opts.method,"POST");
    assert.deepEqual(Object.keys(opts.headers).sort(),
      ["Cache-Control","Content-Length","Content-Type","x-rclv-signature","x-rclv-timestamp"]);
    assert.equal(opts.headers["Content-Length"],Buffer.byteLength(body));
    opts.lookup(opts.hostname,{},(e,address,family)=>{
      assert.ifError(e); assert.equal(address,"1.1.1.1"); assert.equal(family,4);
    });
    opts.lookup(opts.hostname,{all:true},(e,all)=>{
      assert.ifError(e); assert.deepEqual(all,[ip]);
    });
  });
  const response=await routeWebhookEgress(inbound(envelope,{"X-Unknown-Secret":"synthetic marker"}),
    {lookup:async(host,flags)=>{
      assert.equal(host,"receiver.example.org"); assert.equal(flags.all,true);
      return ++resolutions===1?[ip]:[];
    },request:peer.request});
  assert.equal(response.status,204);
  assert.equal(resolutions,1);
  assert.deepEqual(peer.stats,{called:1,destroyed:1,body});
});

test("refuses non-public and mixed DNS answers, on IPv4 and IPv6, before connecting",async()=>{
  const blocked=[
    ["0.0.0.0",4],["10.0.0.1",4],["127.0.0.2",4],["100.64.0.1",4],["169.254.1.2",4],
    ["172.16.32.1",4],["192.0.0.1",4],["192.168.10.1",4],["192.0.2.1",4],["198.18.0.1",4],
    ["203.0.113.1",4],["224.1.1.1",4],["255.255.255.255",4],["::",6],["::1",6],["::ffff:127.0.0.1",6],
    ["::ffff:7f00:1",6],["64:ff9b::1",6],["2001:db8::1",6],["2002:7f00:1::",6],
    ["3fff:33::1",6],["fc00::1",6],["fe80::1",6],["ff00::1",6],["2001:20::1",6],
  ];
  assert.equal(publicAddress("2606:4700:4700::1111",6),true);
  for(const [address,family] of blocked){
    assert.equal(publicAddress(address,family),false,address);
    const response=await routeWebhookEgress(inbound(),{lookup:async()=>[ip,{address,family}],request:notCalled});
    assert.equal(response.status,400,address);
  }
});

test("does not contact receivers with non-canonical URL or constrained transport errors",async()=>{
  for(const url of ["http://receiver.example.org/a","https://cloud.local/a","https://127.0.0.1/a",
      "https://receiver.example.org:443/a","https://receiver.example.org/a?key=synthetic",
      "https://receiver.example.org/a#f","https://receiver.example.org/a/../b","https://receiver.example.org/a//b",
      "https://user@receiver.example.org/a","https://receiver.example.org/%2f"]){
    const response=await routeWebhookEgress(inbound({...envelope,url}),{lookup:notCalled,request:notCalled});
    assert.ok(!response.ok);
  }
  for (const h of ["Cookie","Authorization","Content-Encoding"]){
    assert.equal((await routeWebhookEgress(inbound(envelope,{[h]:"synthetic"}),{lookup:notCalled,request:notCalled})).status,400);
  }
  for (const value of [{...envelope,body:"a".repeat(MAX_BODY+1)},{...envelope,token:"synthetic"},{...envelope,body:"x".repeat(50000)}]) {
    assert.ok(!(await routeWebhookEgress(inbound(value),{lookup:notCalled,request:notCalled})).ok);
  }
});

test("does not follow redirects, and retries only an explicit application refusal",async()=>{
  for (const [status,headers,want] of [
    [302,{location:"https://other.example.org/not-contacted"},502],
    [429,{},502],
    [429,{"x-rclv-accepted":"0"},429],
    [500,{},502],
  ]){
    const peer=fakePeer(status,headers);
    const r=await routeWebhookEgress(inbound(),{lookup:publicLookup,request:peer.request});
    assert.equal(r.status,want);
    assert.equal(r.headers.get("x-rclv-egress-refused"),want===429?"1":null);
    assert.equal(peer.stats.called,1);
    assert.equal(peer.stats.destroyed,1);
  }
});
