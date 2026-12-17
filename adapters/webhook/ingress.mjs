import { authBytes, AUTH_NONCE, AUTH_SIGNATURE, AUTH_TIME, blank, bridgeKey, fromHex,
  HUB_REQUEST, INGRESS_PATH, KEY_PATTERN, NONCE_PATTERN, readEnvelope, TIME_PATTERN } from "./bridge-protocol.mjs";
import { routeWebhookEgress } from "./egress.mjs";

const MAX_RECENT = 1024;
const MAX_INFLIGHT = 8;
const CLOCK_WINDOW = 30;

// Only expose via a deployment-owned HTTPS reverse proxy / tunnel. HTTP from
// it stays on loopback; accept no request without a fresh body-bound signature.
export async function webhookIngress(secret,{deliver=routeWebhookEgress,now=Date.now}={}) {
  const key=await bridgeKey(secret);
  const nonces=new Map();
  let inflight=0;
  return async req=>{
    const url=new URL(req.url);
    if (req.method!=="POST" || url.pathname!==INGRESS_PATH || url.search ||
        req.headers.get("content-type")!=="application/json" || req.headers.has("content-encoding"))
      return blank(404);
    const ts=req.headers.get(AUTH_TIME)??"", n=req.headers.get(AUTH_NONCE)??"", sig=req.headers.get(AUTH_SIGNATURE)??"";
    const clock=Math.floor(now()/1000);
    if (!TIME_PATTERN.test(ts) || !NONCE_PATTERN.test(n) || !KEY_PATTERN.test(sig) || Math.abs(clock-Number(ts))>CLOCK_WINDOW)
      return blank(401);
    if (inflight>=MAX_INFLIGHT) return blank(503);
    ++inflight;
    try {
      const body=await readEnvelope(req);
      if (!body) return blank(413);
      if (!await crypto.subtle.verify("HMAC",key,fromHex(sig),authBytes(ts,n,body))) return blank(401);
      const arrived=Math.floor(now()/1000);
      if (Math.abs(arrived-Number(ts))>CLOCK_WINDOW) return blank(401);
      for (const [nonce,expiry] of nonces) if (expiry<arrived) nonces.delete(nonce);
      if (nonces.has(n)) return blank(409);
      if (nonces.size>=MAX_RECENT) return blank(503);
      nonces.set(n,Number(ts)+CLOCK_WINDOW);
      // Rebuild the request: no bridge or Access headers reach DNS/HTTPS.
      return await deliver(new Request(HUB_REQUEST,{method:"POST",
        headers:{"Content-Type":"application/json"},body,signal:req.signal}));
    } catch { return blank(502); }
    finally { --inflight; }
  };
}
