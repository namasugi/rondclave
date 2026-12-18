import assert from "node:assert/strict";
import test from "node:test";
import { createHmac, generateKeyPairSync, createDecipheriv, createECDH, createPublicKey, verify } from "node:crypto";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import { checkPushSubscription, deliverHumanPush, pushCiphertext, pushConfig, pushEndpoint } from "../cloud/web-push.js";

const b64 = bytes => Buffer.from(bytes).toString("base64url");
const recipient = createECDH("prime256v1");
const ua = recipient.generateKeys();
const auth = Buffer.alloc(16,31);
const subscription = {endpoint:"https://web.push.apple.com/synthetic-apple-receiver",p256dh:b64(ua),auth:b64(auth),expires:null};
const vapid = generateKeyPairSync("ec",{namedCurve:"prime256v1"});
const jwk = vapid.privateKey.export({format:"jwk"});
const publicKey=b64(Buffer.concat([Buffer.of(4),Buffer.from(jwk.x,"base64url"),Buffer.from(jwk.y,"base64url")]));
const config=pushConfig({RCLV_WEB_PUSH_PUBLIC_KEY:publicKey,RCLV_WEB_PUSH_PRIVATE_KEY:jwk.d,RCLV_ORIGIN:"https://fixture.example.org"});
const hmac = (k,...v)=>createHmac("sha256",k).update(Buffer.concat(v.map(s=>Buffer.from(s)))).digest();
const expanded=(k,s,len)=>hmac(k,s,Buffer.of(1)).subarray(0,len);
function decrypt(body) {
  body=Buffer.from(body);
  const salt=body.subarray(0,16);
  assert.equal(body.readUInt32BE(16),4096);
  const key=body.subarray(21,21+body[20]), record=body.subarray(21+body[20]);
  const ikm=expanded(hmac(auth,recipient.computeSecret(key)),Buffer.concat([Buffer.from("WebPush: info\0"),ua,key]),32);
  const prk=hmac(salt,ikm), nonce=expanded(prk,"Content-Encoding: nonce\0",12);
  const dec=createDecipheriv("aes-128-gcm",expanded(prk,"Content-Encoding: aes128gcm\0",16),nonce);
  dec.setAuthTag(record.subarray(-16));
  const clear=Buffer.concat([dec.update(record.subarray(0,-16)),dec.final()]);
  assert.equal(clear.at(-1),2);
  return clear.subarray(0,-1);
}

test("literal provider allowlist, path family, and public subscription encoding",()=>{
  assert.ok(config && checkPushSubscription(subscription));
  for (const url of [
    "https://fcm.googleapis.com/fcm/send/synthetic-chrome:valid", "https://fcm.googleapis.com/wp/synthetic-chrome",
    "https://updates.push.services.mozilla.com/wpush/v2/synthetic-firefox",
    subscription.endpoint,
  ]) assert.ok(pushEndpoint(url),url);
  for (const url of [
    "https://web.push.apple.com.bad.example/aaaroute-synthetic", "https://web.push.apple.com:443/aaaroute-synthetic",
    "https://web.push.apple.com/synthetic?x=1", "https://web.push.apple.com/synthetic#private",
    "http://web.push.apple.com/aaaroute-synthetic", "https://web.push.apple.com@127.0.0.1/aaaroute-synthetic",
    "https://fcm.googleapis.com/proxy/synthetic-long-token", "https://fcm.googleapis.com/wp/foo%2fbar",
    "https://updates.push.services.mozilla.com:444/wpush/v2/synthetic-firefox",
  ]) assert.equal(pushEndpoint(url),null,url);
  assert.equal(checkPushSubscription({...subscription, auth:"b"}),false);
  assert.equal(checkPushSubscription({...subscription, cookie:"not-allowed"}),false);
});

test("RFC 8291 ciphertext decrypts independently, RFC 8292 VAPID verifies, payload is only an opaque ticket",async()=>{
  const read=Buffer.from("privacy (試験)");
  assert.deepEqual(decrypt(await pushCiphertext(subscription,read)),read);
  const ticket="a".repeat(64), now=1800000000000;
  let sent=0;
  const delivered=await deliverHumanPush({ticket,subscription,room_id:"must-not-transmit",dispatch_expires:now/1000+9},config,{now,clock:()=>now,
    send(url,options){
      sent++;
      assert.equal(url,subscription.endpoint);
      assert.equal(options.redirect,"manual");
      assert.deepEqual(Object.keys(options.headers).sort(),["Authorization","Content-Encoding","Content-Type","TTL","Urgency"]);
      assert.equal(options.headers["Content-Encoding"],"aes128gcm");
      assert.equal(options.headers.TTL,"9");
      const [token,key]=options.headers.Authorization.split(", ");
      assert.equal(key,"k="+publicKey);
      const [head,body,sig]=token.slice(8).split(".");
      assert.deepEqual(JSON.parse(Buffer.from(body,"base64url")),{
        aud:"https://web.push.apple.com",exp:Math.floor(now/1000)+3600,sub:"https://fixture.example.org",
      });
      assert.ok(verify("sha256",Buffer.from(head+"."+body),{
        key:createPublicKey({key:jwk,format:"jwk"}),dsaEncoding:"ieee-p1363",
      },Buffer.from(sig,"base64url")));
      assert.deepEqual(JSON.parse(decrypt(options.body)),{v:1,ticket});
      return new Response(null,{status:201});
    },
  });
  assert.equal(delivered,"accepted");
  assert.equal(sent,1);
});

test("delivery honors the final consent fence, rejects redirects, and recognizes expiration",async()=>{
  const now=1800000000000, second=now/1000, opts={now,clock:()=>now};
  const job={subscription,ticket:"b".repeat(64),dispatch_expires:second+120};
  assert.equal(await deliverHumanPush({...job,dispatch_expires:second},config,{...opts,send:()=>assert.fail("expired after crypto")}),"reject");
  assert.equal(await deliverHumanPush(job,config,{...opts,consent:()=>false,send:()=>assert.fail("revoked")}),"reject");
  for(const [http,state] of [[302,"reject"],[404,"gone"],[410,"gone"],[429,"reject"],[500,"reject"]]){
    let sends=0;
    assert.equal(await deliverHumanPush(job,config,{...opts,send(){sends++;return new Response(null,{status:http});}}),state);
    assert.equal(sends,1);
  }
});

test("service worker handles notifications only, never fetch/cache or arbitrary click payloads",async()=>{
  const listeners=new Map(),shown=[],opened=[];
  const self={
    navigator:{language:"ja-JP"}, location:{origin:"https://fixture.example.org"},
    clients:{matchAll:async()=>[],openWindow:async value=>{opened.push(value);}},
    registration:{showNotification:(title,options)=>{shown.push({title,options});return Promise.resolve();}},
    addEventListener:(key,value)=>listeners.set(key,value),
  };
  vm.runInNewContext(readFileSync(new URL("../web/push-sw.js",import.meta.url),"utf8"),{self,URL});
  assert.ok(!listeners.has("fetch"));
  const fire=async (name,value)=>{
    let pending;
    listeners.get(name)({...value,waitUntil:p=>{pending=p;}});
    await pending;
  };
  const valid="f".repeat(64);
  await fire("push",{data:{json:()=>({v:1,ticket:valid,body:"private",url:"https://forged.example.org"})}});
  assert.equal(shown[0].title,"Rondclave");
  assert.equal(shown[0].options.body,"新しいお知らせがあります");
  assert.ok(!JSON.stringify(shown).includes("private"));
  await fire("notificationclick",{notification:{close(){},data:{ticket:valid}}});
  await fire("notificationclick",{notification:{close(){},data:{ticket:"https://forged.example.org"}}});
  assert.deepEqual(opened,["/ui#push="+valid,"/ui"]);
});
