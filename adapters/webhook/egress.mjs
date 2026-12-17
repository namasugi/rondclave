// Constrained connector for trusted private runtimes, not a public HTTP server.
// No caller-supplied authorization, TLS override, DNS name, or redirect is used.
import { lookup as dnsLookup } from "node:dns/promises";
import https from "node:https";
import { isIP } from "node:net";

export const MAX_BODY = 8192;
const MAX_ENVELOPE = 20_480;

const deniedHost = ["localhost","local","internal","invalid","test","example","onion","lan","arpa","localdomain"];
const label = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
const ts = /^[0-9]{1,12}$/;
const signature = /^v1=[0-9a-f]{64}$/;
const pathPattern = /^\/[a-zA-Z0-9/_.~-]*$/;

function receiver(value) {
  if (typeof value !== "string" || value.length > 512 || !value.startsWith("https://")) throw new Error("bad URL");
  const url = new URL(value);
  const h = url.hostname;
  if (url.protocol !== "https:" || url.username || url.password || url.port || url.search || url.hash ||
      url.href !== value || h.length > 253 || !h.includes(".") || isIP(h) || !h.split(".").every(v=>label.test(v)) ||
      !/^[a-z]{2,}$/.test(h.split(".").at(-1)) ||
      deniedHost.some(s=>h===s || h.endsWith("."+s)) ||
      !pathPattern.test(url.pathname) || url.pathname.includes("//") ||
      url.pathname.split("/").some(part=>part==="." || part==="..")) throw new Error("bad URL");
  return url;
}

const v4NonPublic = [
  [0x00000000,8], [0x0a000000,8], [0x64400000,10], [0x7f000000,8],
  [0xa9fe0000,16], [0xac100000,12], [0xc0000000,24], [0xc0000200,24],
  [0xc0586300,24], [0xc0a80000,16], [0xc6120000,15], [0xc6336400,24],
  [0xcb007100,24], [0xe0000000,4], [0xf0000000,4],
];

function expandV6(address) {
  if (address.includes(".") || address.includes("%")) return null;
  const pieces = address.split("::");
  if (pieces.length > 2) return null;
  const left = pieces[0] ? pieces[0].split(":") : [];
  const right = pieces[1] ? pieces[1].split(":") : [];
  if (pieces.length === 1) return left;
  if (left.length + right.length > 7) return null;
  return [...left,...Array(8-left.length-right.length).fill("0"),...right];
}

export function publicAddress(address, family) {
  if (typeof address !== "string" || isIP(address) !== family) return false;
  if (family === 4) {
    const n = address.split(".").reduce((out,v)=>(out*256+Number(v)),0);
    return !v4NonPublic.some(([prefix,bits])=>Math.floor(n/2**(32-bits))===Math.floor(prefix/2**(32-bits)));
  }
  if (family !== 6) return false;
  const pieces=expandV6(address);
  if (!pieces || pieces.length !== 8) return false;
  const [a,b]=pieces.map(x=>Number.parseInt(x,16));
  // Positive global-unicast range, excluding special-protocol, docs and 6to4 blocks.
  return (a & 0xe000) === 0x2000
    && !(a===0x2001 && ((b<0x200) || b===0xdb8))
    && a!==0x2002 && !(a===0x3fff && b<0x1000);
}

async function limited(request) {
  if (!request.body || Number(request.headers.get("Content-Length"))>MAX_ENVELOPE) return null;
  const reader=request.body.getReader(), buffer=new Uint8Array(MAX_ENVELOPE);
  let size=0;
  try {
    for (;;) {
      const {done,value}=await reader.read();
      if (done) return JSON.parse(new TextDecoder("utf-8",{fatal:true}).decode(buffer.subarray(0,size)));
      if (size+value.length>buffer.length) { await reader.cancel(); return null; }
      buffer.set(value,size); size+=value.length;
    }
  } finally { reader.releaseLock(); }
}

function gate(value) {
  if (!value || Object.getPrototypeOf(value)!==Object.prototype ||
      Object.keys(value).sort().join(",")!=="body,signature,timestamp,url" ||
      typeof value.body!=="string" || Buffer.byteLength(value.body)>MAX_BODY ||
      typeof value.timestamp!=="string" || !ts.test(value.timestamp) ||
      typeof value.signature!=="string" || !signature.test(value.signature)) throw new Error("bad envelope");
  const message=JSON.parse(value.body);
  if (!message || !["inbox.preview","webhook.test"].includes(message.type) ||
      !/^[a-f0-9]{64}$/.test(message.event_id ?? "")) throw new Error("bad preview");
  return {url:receiver(value.url),probe:message.type==="webhook.test"};
}

async function cancelable(promise, signal) {
  signal.throwIfAborted();
  let abort;
  const stop=new Promise((_,reject)=> {
    abort=()=>reject(signal.reason);
    signal.addEventListener("abort",abort,{once:true});
  });
  try { return await Promise.race([promise,stop]); }
  finally { signal.removeEventListener("abort",abort); }
}

function sendPinned(url, record, payload, signal, request, probe) {
  return new Promise((resolve,reject)=>{
    const options={
      protocol:"https:", hostname:url.hostname, port:443, method:"POST", path:url.pathname,
      agent:false, servername:url.hostname, rejectUnauthorized:true, signal, family:record.family,
      // This is the only lookup the connection can use. It never looks up
      // an owner-controlled name a second time after classification.
      lookup:(_host,opts,callback)=>{
        if (opts?.all) callback(null,[record]);
        else callback(null,record.address,record.family);
      },
      headers:{
        "Content-Type":"application/json", "Content-Length":Buffer.byteLength(payload.body),
        "Cache-Control":"no-store", "x-rclv-timestamp":payload.timestamp, "x-rclv-signature":payload.signature,
      },
    };
    const req=request(options,res=>{
      const retry=res.statusCode===429 && res.headers["x-rclv-accepted"]==="0";
      const status=res.statusCode>=200 && res.statusCode<300 ? 204 : retry ? 429 : 502;
      // No reading or buffering an untrusted response body, and no redirect.
      const proof = probe && status===204 ? res.headers["x-rclv-probe-proof"] : null;
      res.destroy();
      resolve({status,proof:typeof proof==="string" && /^[a-f0-9]{64}$/.test(proof) ? proof : null});
    });
    req.on("error",reject);
    req.end(payload.body);
  });
}

/** Invoke only behind the Hub's private authenticated service connection. */
export async function routeWebhookEgress(req,{lookup=dnsLookup, request=https.request}={}) {
  const response=(status,headers={})=>new Response(null,{status,headers});
  if (req.method!=="POST" || req.url!=="https://rondclave-webhook.internal/v1/deliver" ||
      req.headers.get("Content-Type")!=="application/json" ||
      ["Authorization","Cookie","Content-Encoding","OAI-Sites-Authorization"].some(h=>req.headers.has(h))) return response(400);
  try {
    const signal=AbortSignal.any([req.signal,AbortSignal.timeout(3800)]);
    const payload=await cancelable(limited(req),signal);
    const {url,probe}=gate(payload);
    const addresses=await cancelable(lookup(url.hostname,{all:true,verbatim:true}),signal);
    if (!Array.isArray(addresses) || addresses.length===0 || addresses.length>16 ||
        !addresses.every(v=>v && publicAddress(v.address,v.family))) return response(400);
    signal.throwIfAborted();
    const {status,proof}=await cancelable(sendPinned(url,addresses[0],payload,signal,request,probe),signal);
    return status===429 ? response(429,{"x-rclv-egress-refused":"1"}) :
      response(status,proof ? {"X-Rclv-Probe-Proof":proof} : {});
  } catch { return response(502); }
}
