import { validAgent } from "../wake-routes.js";

const INTERNAL = "https://inbox.internal/wake";
const utf8 = new TextEncoder();
const fatalUtf8 = new TextDecoder("utf-8", { fatal: true });
const hex = bytes => Array.from(new Uint8Array(bytes), n => n.toString(16).padStart(2, "0")).join("");
const response = status => new Response(null, { status });
const opaque = id => typeof id === "string" && /^[a-f0-9]{64}$/.test(id);
const DOTS_ORIGIN_RE = /^https:\/\/[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.chatgpt\.site$/;
let cachedAgent, cachedSiteAccess, cachedSigningKey, cachedDotsAccess;

async function readHint(request) {
  if (request.method !== "POST" || request.url !== INTERNAL ||
      request.headers.get("Content-Type") !== "application/json" ||
      ["Authorization", "Cookie", "OAI-Sites-Authorization", "Content-Encoding"].some(h => request.headers.has(h)) ||
      !request.body || Number(request.headers.get("Content-Length")) > 512) return null;
  const input = request.body.getReader(), buffer = new Uint8Array(512);
  let size = 0;
  for (;;) {
    const { done, value } = await input.read();
    if (done) break;
    if (size + value.length > buffer.length) { await input.cancel(); return null; }
    buffer.set(value, size);
    size += value.length;
  }
  const hint = JSON.parse(fatalUtf8.decode(buffer.subarray(0, size)));
  return hint?.type === "inbox.ready" && Object.keys(hint).length === 4 &&
    validAgent(hint.agent_id) && opaque(hint.channel_id) && opaque(hint.batch_id) ? hint : null;
}

function siteAccess(env) {
  // Keep the origin and agent pin with the Site-specific bearer. Editing a route
  // or an incoming hint alone must never send that token to another Site.
  if (cachedDotsAccess && env.DOTS_AGENT === cachedAgent &&
      env.DOTS_SITE_ACCESS === cachedSiteAccess && env.DOTS_SIGNING_KEY === cachedSigningKey) {
    return cachedDotsAccess;
  }
  const { agent_id, origin, token } = JSON.parse(env.DOTS_SITE_ACCESS);
  if (agent_id !== env.DOTS_AGENT || typeof origin !== "string" || !DOTS_ORIGIN_RE.test(origin) ||
      typeof token !== "string" || !/^[!-~]{1,8192}$/.test(token)) throw new Error();
  const raw = atob(env.DOTS_SIGNING_KEY);
  if (raw.length !== 32 || btoa(raw) !== env.DOTS_SIGNING_KEY) throw new Error();
  const key = Uint8Array.from(raw, c => c.charCodeAt(0));
  const agent = env.DOTS_AGENT, siteRaw = env.DOTS_SITE_ACCESS, signingKey = env.DOTS_SIGNING_KEY;
  const signerPromise = crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"])
    .catch(e => {
      if (cachedAgent === agent && cachedSiteAccess === siteRaw && cachedSigningKey === signingKey) {
        cachedAgent = cachedSiteAccess = cachedSigningKey = cachedDotsAccess = undefined;
      }
      throw e;
    });
  cachedAgent = agent;
  cachedSiteAccess = siteRaw;
  cachedSigningKey = signingKey;
  cachedDotsAccess = { origin, token, signerPromise };
  return cachedDotsAccess;
}

async function sendDots(hint, env) {
  const { origin, token, signerPromise } = siteAccess(env);
  const tuple = JSON.stringify(["rondclave.inbox.v1", hint.agent_id, hint.channel_id, hint.batch_id]);
  const event_id = hex(await crypto.subtle.digest("SHA-256", utf8.encode(tuple)));
  const body = JSON.stringify({ type: "inbox.ready", event_id });
  const timestamp = String(Math.floor(Date.now() / 1000));
  const signer = await signerPromise;
  const signature = hex(await crypto.subtle.sign("HMAC", signer, utf8.encode(`${timestamp}.${body}`)));
  return fetch(origin + "/api/wake", {
    method: "POST", redirect: "manual", signal: AbortSignal.timeout(4000), body,
    headers: {
      "Content-Type": "application/json",
      "OAI-Sites-Authorization": "Bearer " + token,
      "x-rclv-timestamp": timestamp,
      "x-rclv-signature": "v1=" + signature,
    },
  });
}

export async function routeWake(request, env) {
  let hint;
  try { hint = await readHint(request); } catch { return response(400); }
  if (!hint) return response(400);
  const dots = hint.agent_id === env.DOTS_AGENT, muse = hint.agent_id === env.MUSE_AGENT;
  if (dots === muse) return response(403); // Neither or both. Never broadcast or fall back.
  try {
    const result = dots ? await sendDots(hint, env) : await env.MUSE_WAKE.fetch(INTERNAL, {
      method: "POST", redirect: "manual", signal: AbortSignal.timeout(4000),
      headers: { "Content-Type": "application/json" }, body: JSON.stringify(hint),
    });
    // The Hub reserves a slot before every call. Only an explicit refusal permits
    // retries; a Site edge 429 without the application marker is ambiguous.
    const refused = result.status === 429 && (muse || result.headers.get("x-rclv-accepted") === "0");
    await result.body?.cancel();
    return response(result.status === 204 ? 204 : refused ? 429 : 502);
  } catch {
    // No response text, exception details, credentials or identifiers in logs.
    return response(502);
  }
}
