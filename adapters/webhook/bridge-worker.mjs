import { authBytes, AUTH_NONCE, AUTH_SIGNATURE, AUTH_TIME, blank, bridgeKey,
  HUB_REQUEST, INGRESS_PATH, readEnvelope, sparseDeliveryResponse, toHex } from "./bridge-protocol.mjs";

function fixedEndpoint(value) {
  if (typeof value !== "string") throw new Error("missing ingress");
  const url=new URL(value);
  if (url.protocol!=="https:" || url.pathname!==INGRESS_PATH || url.search || url.hash ||
      url.username || url.password || url.port || url.href!==value ||
      !/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/.test(url.hostname) ||
      /\.(?:local|internal|localhost|test|example|arpa)$/.test(url.hostname)) throw new Error("bad ingress");
  return url.href;
}

/** Invoked only by the deployment-owned service binding, never as a public route. */
export async function bridge(req,env,{send=fetch,now=Date.now,nonce=()=>crypto.getRandomValues(new Uint8Array(16))}={}) {
  if (req.url!==HUB_REQUEST || req.method!=="POST" || req.headers.get("content-type")!=="application/json" ||
      ["Authorization","Cookie","Content-Encoding"].some(k=>req.headers.has(k))) return blank(400);
  try {
    const endpoint=fixedEndpoint(env.RCLV_EGRESS_ENDPOINT);
    const key=await bridgeKey(env.RCLV_EGRESS_HMAC_KEY);
    const body=await readEnvelope(req);
    if (!body) return blank(413);
    const ts=String(Math.floor(now()/1000)), n=toHex(nonce());
    const signature=toHex(new Uint8Array(await crypto.subtle.sign("HMAC",key,authBytes(ts,n,body))));
    const headers={
      "Content-Type":"application/json",[AUTH_TIME]:ts,[AUTH_NONCE]:n,[AUTH_SIGNATURE]:signature,
    };
    const id=env.RCLV_EGRESS_ACCESS_ID, value=env.RCLV_EGRESS_ACCESS_SECRET;
    if ((id || value) && !(typeof id==="string" && id && typeof value==="string" && value)) return blank(503);
    if (id && value) { headers["CF-Access-Client-Id"]=id; headers["CF-Access-Client-Secret"]=value; }
    const result=await send(endpoint,{
      method:"POST",redirect:"manual",headers,body,signal:AbortSignal.any([req.signal,AbortSignal.timeout(4200)]),
    });
    const response=sparseDeliveryResponse(result.status,result.headers.get("X-Rclv-Egress-Refused"), result.headers.get("X-Rclv-Probe-Proof"));
    await result.body?.cancel();
    return response;
  } catch { return blank(502); }
}
