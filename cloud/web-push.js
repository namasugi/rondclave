// RFC 8030, RFC 8291 and RFC 8292. The destination allowlist is deliberately
// literals only: an app user cannot choose a host, port, path family or redirect.
const PUSH_ROUTES = new Map([
  ["web.push.apple.com", /^\/[A-Za-z0-9_-]{16,1500}$/],
  ["fcm.googleapis.com", /^\/(?:fcm\/send|wp)\/[A-Za-z0-9_:.-]{16,1500}$/],
  ["updates.push.services.mozilla.com", /^\/wpush\/v2\/[A-Za-z0-9_-]{16,1500}$/],
]);
const encoder = new TextEncoder();
const bytes = str => encoder.encode(str);
const concat = (...parts) => {
  const out = new Uint8Array(parts.reduce((n,p) => n+p.length,0));
  let at = 0;
  for (const part of parts) { out.set(part,at); at += part.length; }
  return out;
};
const dec = value => {
  if (typeof value !== 'string' || !/^[a-zA-Z0-9_-]+$/.test(value)) throw new Error('Invalid push key');
  return Uint8Array.from(atob(value.replace(/-/g,'+').replace(/_/g,'/')), c => c.charCodeAt(0));
};
const b64 = value => btoa(String.fromCharCode(...value)).replace(/=/g,'').replace(/\+/g,'-').replace(/\//g,'_');

export function pushEndpoint(raw) {
  try {
    if (typeof raw !== 'string' || raw.length > 1700) return null;
    const u = new URL(raw);
    return u.href === raw && u.protocol === "https:" && !u.port && !u.username && !u.password &&
      !u.search && !u.hash && PUSH_ROUTES.get(u.hostname)?.test(u.pathname) ? u : null;
  } catch { return null; }
}

export function pushConfig(env) {
  try {
    if ((env.MAINTENANCE || "0") !== "0") return null;
    const publicKey = env.RCLV_WEB_PUSH_PUBLIC_KEY, d = env.RCLV_WEB_PUSH_PRIVATE_KEY;
    const publicBytes = dec(publicKey), privateBytes = dec(d);
    if (publicBytes.length !== 65 || publicBytes[0] !== 4 || privateBytes.length !== 32) return null;
    const subject = env.RCLV_WEB_PUSH_CONTACT || env.RCLV_ORIGIN;
    const u = new URL(subject);
    if (!["https:","mailto:"].includes(u.protocol) || subject.length > 254 || u.username || u.password ||
        u.hash || u.search || (u.protocol==="mailto:" && !u.pathname.includes("@"))) return null;
    return {publicKey,subject,jwk:{kty:"EC",crv:"P-256",x:b64(publicBytes.subarray(1,33)),
      y:b64(publicBytes.subarray(33)),d}};
  } catch { return null; }
}

function checkSubscription(s, parsedUrl) {
  try {
    if (!s || Object.keys(s).sort().join(",") !== "auth,endpoint,expires,p256dh" || !(parsedUrl || pushEndpoint(s.endpoint)))
      return false;
    const p = dec(s.p256dh), a = dec(s.auth);
    return p.length === 65 && p[0] === 4 && a.length === 16 &&
      (s.expires === null || Number.isSafeInteger(s.expires) && s.expires > 0);
  } catch { return false; }
}

export function checkPushSubscription(s) {
  return checkSubscription(s, null);
}

async function mac(key, data) {
  const k = await crypto.subtle.importKey("raw",key,{name:"HMAC",hash:"SHA-256"},false,["sign"]);
  return new Uint8Array(await crypto.subtle.sign("HMAC",k,data));
}
const expand = async (key, info, len) => (await mac(key,concat(info,Uint8Array.of(1)))).subarray(0,len);

export async function pushCiphertext(subscription, plaintext, material = {}) {
  const receiver = dec(subscription.p256dh), auth = dec(subscription.auth);
  if (receiver.length !== 65 || receiver[0] !== 4 || auth.length !== 16 || plaintext.length > 1024)
    throw new Error("Invalid push subscription");
  const pair = material.pair || await crypto.subtle.generateKey({name:"ECDH",namedCurve:"P-256"},true,["deriveBits"]);
  const salt = material.salt || crypto.getRandomValues(new Uint8Array(16));
  const sender = new Uint8Array(await crypto.subtle.exportKey("raw",pair.publicKey));
  const u = await crypto.subtle.importKey("raw",receiver,{name:"ECDH",namedCurve:"P-256"},false,[]);
  const shared = new Uint8Array(await crypto.subtle.deriveBits({name:"ECDH",public:u},pair.privateKey,256));
  const ikm = await expand(await mac(auth,shared),concat(bytes("WebPush: info\0"),receiver,sender),32);
  const prk = await mac(salt,ikm);
  const cek = await expand(prk,bytes("Content-Encoding: aes128gcm\0"),16);
  const nonce = await expand(prk,bytes("Content-Encoding: nonce\0"),12);
  const k = await crypto.subtle.importKey("raw",cek,"AES-GCM",false,["encrypt"]);
  const record = new Uint8Array(await crypto.subtle.encrypt({name:"AES-GCM",iv:nonce}, k, concat(plaintext,Uint8Array.of(2))));
  return concat(salt,Uint8Array.of(0,0,16,0,sender.length),sender,record);
}

const vapidKeyCache = new WeakMap();
const vapidHeaderCache = new WeakMap();
const VAPID_JWT_HEAD = b64(bytes('{"typ":"JWT","alg":"ES256"}'));

function vapidKey(cfg) {
  let promise = vapidKeyCache.get(cfg);
  if (!promise) {
    promise = crypto.subtle.importKey("jwk", cfg.jwk, { name: "ECDSA", namedCurve: "P-256" }, false, ["sign"])
      .catch(e => { if (vapidKeyCache.get(cfg) === promise) vapidKeyCache.delete(cfg); throw e; });
    vapidKeyCache.set(cfg, promise);
  }
  return promise;
}

async function vapid(url, cfg, now) {
  const nowSec = Math.floor(now / 1000);
  let byOrigin = vapidHeaderCache.get(cfg);
  const cached = byOrigin?.get(url.origin);
  if (cached && nowSec >= cached.iat && cached.exp - nowSec > 600) {
    return cached.header;
  }
  const key = await vapidKey(cfg);
  const exp = nowSec + 3600;
  const base = VAPID_JWT_HEAD + "." +
    b64(bytes(JSON.stringify({ aud: url.origin, exp, sub: cfg.subject })));
  const signature = new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, key, bytes(base)));
  const header = `vapid t=${base}.${b64(signature)}, k=${cfg.publicKey}`;
  if (!byOrigin) {
    byOrigin = new Map();
    vapidHeaderCache.set(cfg, byOrigin);
  } else if (byOrigin.size >= 16) {
    byOrigin.clear();
  }
  byOrigin.set(url.origin, { iat: nowSec, exp, header });
  return header;
}

// Exactly one generic encrypted click ticket, with no room/identity data sent
// as a path, topic, request header, payload or application log.
export async function deliverHumanPush(job, cfg, {send=fetch, now=Date.now(), clock=Date.now, consent=()=>true}={}) {
  const subscription = job?.subscription;
  const url = pushEndpoint(subscription?.endpoint);
  if (!cfg || !url || !checkSubscription(subscription, url) || !/^[a-f0-9]{64}$/.test(job.ticket || "")) return "reject";
  try {
    const body = await pushCiphertext(subscription,bytes(JSON.stringify({v:1,ticket:job.ticket})));
    const authorization=await vapid(url,cfg,now);
    if (!consent()) return "reject";
    const ttl = Math.min(120, job.dispatch_expires - Math.floor(clock()/1000));
    if (!Number.isSafeInteger(ttl) || ttl <= 0) return "reject";
    const response = await send(url.href,{
      method:"POST",redirect:"manual",headers:{
        "Content-Encoding":"aes128gcm","Content-Type":"application/octet-stream",
        "Authorization":authorization,"TTL":String(ttl),"Urgency":"normal",
      },body,signal:AbortSignal.timeout(4500),
    });
    const status=response.status;
    await response.body?.cancel();
    return status===404||status===410 ? "gone" : status>=200&&status<300 ? "accepted" : "reject";
  } catch { return "reject"; }
}
