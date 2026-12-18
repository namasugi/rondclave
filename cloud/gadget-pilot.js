// Deployment-only pilot. This transport accepts neither browser cookies nor
// the general Muse, Inbox, API and MCP credential families.
import { validOrigin } from "./passkeys.js";

export const GADGET_AUTH = "muse_gadget_pilot_v1";
export const GADGET_OWNER = "muse_gadget_owner_v1";
export const GADGET_PATH = "/connectors/muse/gadget/v1/";
export const GADGET_ABI = "X-Rondclave-Gadget-ABI";
const HEX = /^[a-f0-9]{64}$/u, ROOM = /^[a-f0-9]{32}$/u, AGENT = /^muse-pilot-[a-z0-9-]{1,32}$/u;

export function gadgetScope(env, now = Math.floor(Date.now() / 1000)) {
  const secret = env.RCLV_GADGET_PILOT;
  if ((env.MAINTENANCE || "0") !== "0" || !validOrigin(env.RCLV_ORIGIN) ||
      typeof env.OWNER_SECRET !== "string" || env.OWNER_SECRET.trim().length < 32 ||
      typeof env.MUSE_PILOT_WAKE?.fetch !== "function" ||
      typeof secret !== "string" || secret.length > 768) return null;
  try {
    const o = JSON.parse(secret);
    if (!o || Object.keys(o).length !== 8 || typeof o.agent !== "string" || !AGENT.test(o.agent) ||
        typeof o.room !== "string" || !ROOM.test(o.room) || typeof o.marker_hash !== "string" ||
        !HEX.test(o.marker_hash) || typeof o.side_chat_hash !== "string" || !HEX.test(o.side_chat_hash) || typeof o.key_hash !== "string" || !HEX.test(o.key_hash) ||
        typeof o.relay_key_hash !== "string" || !HEX.test(o.relay_key_hash) ||
        !Number.isSafeInteger(o.issued) || !Number.isSafeInteger(o.expires) || o.issued <= 0 ||
        o.issued > now || o.expires <= now || o.expires - o.issued > 600) return null;
    return o;
  } catch { return null; }
}

async function matchesDigest(value, hash, digest) {
  const actual = await digest(value);
  let mismatch = 0;
  for (let i = 0; i < 64; i++) mismatch |= actual.charCodeAt(i) ^ hash.charCodeAt(i);
  return mismatch === 0;
}

// The form carries no arguments. The same-origin check at the edge and the
// existing owner/recent-passkey check in the Hub apply even with JavaScript off.
async function emptyOwnerForm(req) {
  if (!/^application\/x-www-form-urlencoded(?:;\s*charset=utf-8)?$/iu
      .test(req.headers.get("Content-Type") || "") ||
      req.headers.has("Content-Encoding") ||
      ![null,"0"].includes(req.headers.get("Content-Length"))) return false;
  if (!req.body) return true;
  const reader = req.body.getReader();
  try {
    const first = await reader.read();
    if (first.done) return true;
    await reader.cancel().catch(() => {});
    return false;
  } catch { return false; }
}

function formPage(headers, status, result = null) {
  let line = "準備の結果を確認できませんでした。";
  let receipt = "";
  if (status === 200 && result?.prepared === true &&
      typeof result.channel_id === "string" && HEX.test(result.channel_id) &&
      typeof result.route_id === "string" && HEX.test(result.route_id)) {
    line = "非公開テストの準備ができました。";
    // These are opaque identifiers, not credentials. Never render the raw Hub
    // response or accept arbitrary HTML/attributes from it.
    receipt = '<dl id="pilot-route"><dt>通知チャネル</dt><dd><code id="pilot-channel-id">' +
      result.channel_id + '</code></dd><dt>ルートID</dt><dd><code id="pilot-route-id">' +
      result.route_id + '</code></dd></dl>';
  } else if (status === 200) status = 503;
  else if (status === 401 || result?.error?.code === "REAUTH_REQUIRED")
    line = "Rondclaveでパスキーでログインし直してから、テストの準備を開いてください。";
  else if (status === 403) line = "オーナーのパスキーでログインしてください。";
  else if (status === 409) line = "現在の設定では、この非公開テストを準備できません。";
  return new Response('<!doctype html><html lang="ja"><head><meta charset="utf-8">' +
    '<meta name="viewport" content="width=device-width,initial-scale=1"><title>Museの接続テスト · Rondclave</title>' +
    '</head><body><main><h1>Museの接続テスト</h1><p id="pilot-status" role="status">' +
    line + '</p>' + receipt + '<p><a href="/">Rondclave</a> · ' +
    '<a href="/connectors/muse/gadget/v1/setup">テストの準備に戻る</a></p></main></body></html>',
    { status, headers:{...headers,"Content-Type":"text/html; charset=utf-8"} });
}

export async function gadgetEdge(req, url, env, parse, send, digest, fail, cookie, page, headers) {
  const scope = gadgetScope(env);
  const op = url.pathname.slice(GADGET_PATH.length);
  const asset = op === "setup";
  const form = op === "prepare-form";
  const owner = op === "prepare" || asset || form;
  if (!scope) return fail(404,"NOT_FOUND");
  if (op === "listen") {
    if (req.method !== "GET" || url.search || req.body ||
        req.headers.get("Upgrade")?.toLowerCase() !== "websocket" ||
        ["Origin","Cookie","Sec-WebSocket-Protocol","Content-Encoding"].some(h=>req.headers.has(h)))
      return fail(404,"NOT_FOUND");
    const key = /^Bearer ([a-f0-9]{64})$/u.exec(req.headers.get("Authorization") || "")?.[1];
    if (!key || !await matchesDigest(key,scope.relay_key_hash,digest)) return fail(401,"UNAUTHORIZED");
    try {
      // Preserve the WebSocket on the actual binding response. Never wrap or
      // forward browser state, protocols, path options or the mg1 credential.
      return await env.MUSE_PILOT_WAKE.fetch("https://pilot.internal/listen", {
        method:"GET",redirect:"manual",headers:{Upgrade:"websocket",Authorization:"Bearer "+key},
      });
    } catch { return fail(503,"UNAVAILABLE"); }
  }
  if (req.method !== (asset ? "GET" : "POST") ||
      !["setup","prepare","prepare-form","claim","authorize","page","finish"].includes(op))
    return fail(404,"NOT_FOUND");
  if (url.search) return fail(400,"INVALID_INPUT");
  let token;
  if (owner) {
    if (req.headers.has("Authorization") || (!asset && req.headers.get("Origin") !== url.origin))
      return fail(403,"FORBIDDEN");
    token = cookie(req);
    if (!token) return form ? formPage(headers,401) : fail(401,"UNAUTHORIZED");
    const unlock = req.headers.get("X-Rondclave-Screen");
    if (unlock !== null) {
      if (!HEX.test(unlock)) return fail(401,"UNAUTHORIZED");
      token += unlock;
    }
  } else {
    if (req.headers.has("Cookie")) return fail(401,"UNAUTHORIZED");
    const header = req.headers.get("Authorization") || "";
    if (!/^Bearer mg1_[a-f0-9]{64}$/u.test(header)) return fail(401,"UNAUTHORIZED");
    token = header.slice(7);
    if (!await matchesDigest(token,scope.key_hash,digest)) return fail(401,"UNAUTHORIZED");
  }
  let args = {};
  if (asset) {
    if (req.body) return fail(400,"INVALID_INPUT");
  } else if (form) {
    if (!await emptyOwnerForm(req)) return formPage(headers,400);
  } else {
    if (req.headers.get("Content-Type")?.split(";")[0] !== "application/json")
      return fail(400,"INVALID_INPUT");
    try { args = await parse(req,"gadget_pilot"); }
    catch (e) { return e instanceof RangeError ? fail(413,"TOO_LONG") : fail(400,"INVALID_INPUT"); }
  }
  try {
    const response = await send({auth:owner ? GADGET_OWNER : GADGET_AUTH, token, op:asset ? "shell" : form ? "prepare" : op, args,
      gadget_expected:await digest(env.RCLV_GADGET_PILOT)});
    if (response.headers.get(GADGET_ABI) !== "1")
      return form ? formPage(headers,503) : fail(503,"UNAVAILABLE");
    if (form) {
      const result = await response.json().catch(() => null);
      return formPage(headers,response.status,result);
    }
    if (asset && response.status === 200) {
      await response.body?.cancel();
      // The native HTML form still sends the exact Origin. Cross-origin
      // referrals remain suppressed; same-origin URLs here contain no secrets.
      return new Response(page,{headers:{...headers,"Content-Type":"text/html; charset=utf-8",
        "Referrer-Policy":"same-origin"}});
    }
    const forwarded = new Headers(response.headers);
    forwarded.delete(GADGET_ABI);
    return new Response(response.body,{status:response.status,headers:forwarded});
  } catch { return form ? formPage(headers,503) : fail(503,"UNAVAILABLE"); }
}
