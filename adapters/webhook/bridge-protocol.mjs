export const HUB_REQUEST = "https://rondclave-webhook.internal/v1/deliver";
export const INGRESS_PATH = "/rclv-egress/v1/submit";
export const MAX_ENVELOPE = 20_480;
export const AUTH_TIME = "X-Rclv-Bridge-Time";
export const AUTH_NONCE = "X-Rclv-Bridge-Nonce";
export const AUTH_SIGNATURE = "X-Rclv-Bridge-Signature";
export const KEY_PATTERN = /^[a-f0-9]{64}$/;
export const NONCE_PATTERN = /^[a-f0-9]{32}$/;
export const TIME_PATTERN = /^[0-9]{1,12}$/;
const encode = new TextEncoder();

export async function bridgeKey(secret) {
  if (typeof secret !== "string" || !KEY_PATTERN.test(secret)) throw new Error("missing ingress key");
  return crypto.subtle.importKey("raw", Uint8Array.from(secret.match(/../g), v=>Number.parseInt(v,16)),
    {name:"HMAC",hash:"SHA-256"}, false, ["sign","verify"]);
}

export const toHex = bytes => Array.from(bytes,v=>v.toString(16).padStart(2,"0")).join("");
export const fromHex = hex => Uint8Array.from(hex.match(/../g),v=>Number.parseInt(v,16));
export function authBytes(timestamp,nonce,body) {
  const prefix=encode.encode("rondclave.webhook.bridge.v1\nPOST\n"+INGRESS_PATH+"\n"+timestamp+"\n"+nonce+"\n");
  const out=new Uint8Array(prefix.length+body.length);
  out.set(prefix); out.set(body,prefix.length);
  return out;
}

export async function readEnvelope(req) {
  if (!req.body || Number(req.headers.get("content-length"))>MAX_ENVELOPE) return null;
  const reader=req.body.getReader(), out=new Uint8Array(MAX_ENVELOPE);
  let at=0;
  try {
    for (;;) {
      const {done,value}=await reader.read();
      if (done) return at ? out.subarray(0,at) : null;
      if (at+value.length>out.length) { await reader.cancel(); return null; }
      out.set(value,at); at+=value.length;
    }
  } finally { reader.releaseLock(); }
}

export const blank = (status,headers) => new Response(null,{status,headers});
export function sparseDeliveryResponse(status,refused,proof) {
  return status === 204 ? blank(204, KEY_PATTERN.test(proof??"") ? {"X-Rclv-Probe-Proof":proof} : {}) : status === 429 && refused === "1"
    ? blank(429,{"X-Rclv-Egress-Refused":"1"}) : blank(502);
}
