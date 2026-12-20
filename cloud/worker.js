// Runtime adapters only. The same Rust state machine runs in the local binary.
// No user-supplied SQL, identity, clock, epoch or quota policy enters the host ABI.
import { DurableObject } from "cloudflare:workers";
import module from "./build/rondclave.wasm";
import { callbackPath, callbackResult, validOrigin } from "./origin.js";
import { inboxMcp, remoteMcp } from "./inbox-mcp.js";
import { verifyRemoteMcp } from "./remote-mcp-auth.js";
import { MUSE_ABI, MUSE_CLIENT, MUSE_OWNER, MUSE_PROBE, SERVICE_OWNER, SERVICE_CLIENT, isService, museTarget, museRegularTarget, REGULAR_ROOT, museWeb } from "./muse-web.js";
import museService from "../web/muse-service.html";
import gadgetPage from "../web/gadget-pilot.html";
import museServiceStyle from "../web/muse-service.css";
import museServiceScript from "./build/muse-service.js.txt";
import museSetup from "../web/muse-setup.html";
import museStyle from "../web/muse-setup.css";
import museScript from "./build/muse-setup.js.txt";
import { GADGET_ABI, GADGET_AUTH, GADGET_OWNER, GADGET_PATH, gadgetEdge, gadgetScope } from "./gadget-pilot.js";
import { wakeAgents } from "./wake-routes.js";
import { PRODUCT_ABI, PRODUCT_AUTH, PRODUCT_OWNER, PRODUCT_PATH, PRODUCT_SOCKET, PRODUCT_TAG, PRODUCT_TICKET,
  museProductConfig,museProductEdge } from "./muse-wake-product.js";
import { WAKE_ABI, WAKE_AUTH, WAKE_OWNER, WAKE_PATH, WAKE_SOCKET, WAKE_TAG,
  museWakeConfig, museWakeEdge } from "./muse-wake.js";
import access from "./build/access.js.txt";
import schema from "../src/schema.sql";
import inboxSchema from "../src/inbox.sql";
import museInviteTriggers from "../src/muse_wake_invite_triggers.sql";
import pushSchema from "../src/push.sql";
import pushSw from "./build/push-sw.js.txt";
import { checkPushSubscription, deliverHumanPush, pushConfig } from "./web-push.js";
import html from "../web/index.html";
import appHeader from "./build/app-header.js.txt";
import clientBindings from "./build/client.js.txt";
import clientWasm from "./build/client.wasm.bin";
import localeEn from "./build/locale-en.js.txt";
import localeJa from "./build/locale-ja.js.txt";
import localeZhHans from "./build/locale-zh-Hans.js.txt";
import localeZhHant from "./build/locale-zh-Hant.js.txt";
import localeEs from "./build/locale-es.js.txt";
import localePtBR from "./build/locale-pt-BR.js.txt";
import appTail from "./build/app-tail.js.txt";
import webRelease from "./build/web-release.json";
import emoji from "./build/emoji.js.txt";
import emojiSearch from "./build/emoji-search.js.txt";
import markdown from "./build/markdown.js.txt";
import media from "./build/media.js.txt";
import theme from "./build/theme.js.txt";
import mediaCss from "../web/media.css";
import css from "../web/style.css";
import selectCss from "../web/select.css";
import selectScript from "./build/select.js.txt";
import surfaceMotion from "./build/surface-motion.js.txt";
import manifest from "../web/manifest.webmanifest";
import logo from "../web/logo.svg";
import inkIcons from "../web/ink-icons.svg";
import favicon from "../web/favicon.svg";
import favicon32 from "../web/favicon-32.png";
import appleIcon from "../web/apple-touch-icon.png";
import icon192 from "../web/icon-192.png";
import icon512 from "../web/icon-512.png";
import maskableIcon from "../web/icon-maskable.png";
import { SHA256_HEX, parseBrManifest, staticAssetResponse } from "./static-assets.js";
import brManifestText from "./build/br-manifest.js.txt";
import indexHtmlBr from "./build/index.html.br.bin";
import clientWasmBr from "./build/client.wasm.br.bin";
import localeEnBr from "./build/locale-en.json.br.bin";
import localeJaBr from "./build/locale-ja.json.br.bin";
import localeZhHansBr from "./build/locale-zh-Hans.json.br.bin";
import localeZhHantBr from "./build/locale-zh-Hant.json.br.bin";
import localeEsBr from "./build/locale-es.json.br.bin";
import localePtBRBr from "./build/locale-pt-BR.json.br.bin";
import appJsBr from "./build/app.js.br.bin";
import accessJsBr from "./build/access.js.br.bin";
import markdownJsBr from "./build/markdown.js.br.bin";
import emojiJsBr from "./build/emoji.js.br.bin";
import themeJsBr from "./build/theme.js.br.bin";
import styleCssBr from "./build/style.css.br.bin";
import mediaCssBr from "./build/media.css.br.bin";
import selectCssBr from "./build/select.css.br.bin";
import inkIconsSvgBr from "./build/ink-icons.svg.br.bin";
import logoSvgBr from "./build/logo.svg.br.bin";
import emojiSearchBr from "./build/emoji-search-18.v2.json.br.bin";

const BROWSER_SOCKET = "https://hub.internal/ws/live";
const BROWSER_PROTOCOL = "rclv-delta-v3";
const BROWSER_TAG = "browser-delta:v3";
const BROWSER_PING = "rclv-delta-ping/v3";
const BROWSER_ADMISSION = /^rcd3_[a-f0-9]{108}$/u;
const BROWSER_ROOM = /^[a-f0-9]{32}$/u;
const SESSION_MAX_AGE = 7776000;
const encoder = new TextEncoder();
const decoder = new TextDecoder();
const fatalDecoder = new TextDecoder("utf-8", { fatal: true });
const webReleaseHeader = JSON.stringify(webRelease);
const ZERO_RANDOM = "0".repeat(64);
let passkeysMod, oidcMod;
const loadPasskeys = () => (passkeysMod ??= import("./passkeys.js").catch(e => { passkeysMod = null; throw e; }));
const loadOidc = () => (oidcMod ??= import("./oidc.js").catch(e => { oidcMod = null; throw e; }));
const schemaFingerprint = (() => {
  const full = `${schema}\0${inboxSchema}\0${pushSchema}\0${museInviteTriggers}`;
  let h1 = 0x811c9dc5, h2 = 0x9e3779b9;
  for (let i = 0; i < full.length; i++) {
    const c = full.charCodeAt(i);
    h1 = Math.imul(h1 ^ c, 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ (c + i), 0x85ebca6b) >>> 0;
  }
  return `${full.length}:${h1.toString(16)}:${h2.toString(16)}`;
})();
const hex = b => Array.from(new Uint8Array(b), n => n.toString(16).padStart(2, "0")).join("");
const random = () => hex(crypto.getRandomValues(new Uint8Array(32)));
const digest = async s => hex(await crypto.subtle.digest("SHA-256", encoder.encode(s)));
const headers = {
  "Content-Security-Policy": "default-src 'self'; img-src 'self' blob:; connect-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
  "Permissions-Policy": "publickey-credentials-create=(self), publickey-credentials-get=(self)",
  "Cache-Control": "no-store",
  "Referrer-Policy": "no-referrer",
  "X-Content-Type-Options": "nosniff",
};
const isFull = e => String(e?.message || "").includes("SQLITE_FULL");
const fail = (status, code) => Response.json({ error: { code, message: code } }, { status, headers });
const js = appHeader + clientBindings + "\n" + appTail;
const museServiceBundle = "'use strict';\n" + clientBindings + "\n" + museServiceScript;
const museSetupBundle = "'use strict';\n" + clientBindings + "\n" + museScript;
const museAssets = new Map([
  ["/connectors/muse/service", [museService,"text/html; charset=utf-8"]],
  ["/connectors/muse/service.css", [museServiceStyle,"text/css; charset=utf-8"]],
  ["/connectors/muse/service.js", [museServiceBundle,"text/javascript; charset=utf-8"]],
  ["/connectors/muse/setup", [museSetup,"text/html; charset=utf-8"]],
  ["/connectors/muse/setup.css", [museStyle,"text/css; charset=utf-8"]],
  ["/connectors/muse/setup.js", [museSetupBundle,"text/javascript; charset=utf-8"]],
]);
const brManifest = parseBrManifest(brManifestText);
const requireRawHash = name => {
  const value = brManifest[name];
  if (typeof value !== "string" || !SHA256_HEX.test(value)) {
    throw new Error(`Invalid or missing br manifest hash for ${name}`);
  }
  return value;
};
const htmlAsset = { raw: html, type: "text/html; charset=utf-8", br: indexHtmlBr, isHtml: true };
const assets = new Map([
  ["/", htmlAsset],
  ["/ui", htmlAsset],
  ["/push-sw.js", { raw: pushSw, type: "text/javascript; charset=utf-8" }],
  ["/setup", htmlAsset],
  ["/invite", htmlAsset],
  ["/access.js", { raw: access, type: "text/javascript; charset=utf-8", br: accessJsBr }],
  ["/style.css", { raw: css, type: "text/css; charset=utf-8", br: styleCssBr }],
  ["/select.css", { raw: selectCss, type: "text/css; charset=utf-8", br: selectCssBr }],
  ["/select.js", { raw: selectScript, type: "text/javascript; charset=utf-8" }],
  ["/surface-motion.js", { raw: surfaceMotion, type: "text/javascript; charset=utf-8" }],
  ["/app.js", { raw: js, type: "text/javascript; charset=utf-8", br: appJsBr }],
  ["/client.wasm", { raw: clientWasm, type: "application/wasm", br: clientWasmBr, etag: requireRawHash("client.wasm") }],
  ["/locales/en.json", { raw: localeEn, type: "application/json; charset=utf-8", br: localeEnBr, etag: requireRawHash("locale-en.json") }],
  ["/locales/ja.json", { raw: localeJa, type: "application/json; charset=utf-8", br: localeJaBr, etag: requireRawHash("locale-ja.json") }],
  ["/locales/zh-Hans.json", { raw: localeZhHans, type: "application/json; charset=utf-8", br: localeZhHansBr, etag: requireRawHash("locale-zh-Hans.json") }],
  ["/locales/zh-Hant.json", { raw: localeZhHant, type: "application/json; charset=utf-8", br: localeZhHantBr, etag: requireRawHash("locale-zh-Hant.json") }],
  ["/locales/es.json", { raw: localeEs, type: "application/json; charset=utf-8", br: localeEsBr, etag: requireRawHash("locale-es.json") }],
  ["/locales/pt-BR.json", { raw: localePtBR, type: "application/json; charset=utf-8", br: localePtBRBr, etag: requireRawHash("locale-pt-BR.json") }],
  ["/emoji.js", { raw: emoji, type: "text/javascript; charset=utf-8", br: emojiJsBr }],
  ["/emoji-search-18.v2.json", { raw: emojiSearch, type: "application/json; charset=utf-8", br: emojiSearchBr }],
  ["/media.js", { raw: media, type: "text/javascript; charset=utf-8" }],
  ["/theme.js", { raw: theme, type: "text/javascript; charset=utf-8", br: themeJsBr }],
  ["/media.css", { raw: mediaCss, type: "text/css; charset=utf-8", br: mediaCssBr }],
  ["/markdown.js", { raw: markdown, type: "text/javascript; charset=utf-8", br: markdownJsBr }],
  ["/manifest.webmanifest", { raw: manifest, type: "application/manifest+json" }],
  ["/logo.svg", { raw: logo, type: "image/svg+xml", br: logoSvgBr }],
  ["/ink-icons.svg", { raw: inkIcons, type: "image/svg+xml", br: inkIconsSvgBr }],
  ["/favicon.svg", { raw: favicon, type: "image/svg+xml" }],
  ["/favicon-32.png", { raw: favicon32, type: "image/png" }],
  ["/apple-touch-icon.png", { raw: appleIcon, type: "image/png" }],
  ["/icon-192.png", { raw: icon192, type: "image/png" }],
  ["/icon-512.png", { raw: icon512, type: "image/png" }],
  ["/icon-maskable.png", { raw: maskableIcon, type: "image/png" }],
]);

function browserCookie(req) {
  return /(?:^|;\s*)__Host-rondclave=([a-f0-9]{64})(?:;|$)/.exec(req.headers.get("Cookie") || "")?.[1];
}

function hub(env) {
  return env.HUB.get(env.HUB.idFromName("main"), { locationHint: env.RONDCLAVE_LOCATION_HINT || "apac-ne" });
}

async function boundedJSON(req, op) {
  const max = (op === "gadget_pilot" || op === "chat_presence" ? 4 : op === "browser_sync" ? 48 : op === "chat_send" ? 1792 : op === "chat_upload" ? 1040 : op === "chat_set_avatar" ? 192 : 96) * 1024;
  if (!req.body) throw new Error();
  if (Number(req.headers.get("Content-Length")) > max) throw new RangeError();
  const reader = req.body.getReader();
  let len = 0;
  const chunks = [];
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (len + value.length > max) { await reader.cancel(); throw new RangeError(); }
    chunks.push(value);
    len += value.length;
  }
  let body;
  if (chunks.length === 0) {
    body = new Uint8Array(0);
  } else if (chunks.length === 1) {
    body = chunks[0];
  } else {
    body = new Uint8Array(len);
    let offset = 0;
    for (const chunk of chunks) { body.set(chunk, offset); offset += chunk.length; }
  }
  return JSON.parse(fatalDecoder.decode(body));
}

export default {
  async fetch(req, env) {
    const url = new URL(req.url);
    if (!validOrigin(env.RCLV_ORIGIN)) return fail(503, "UNAVAILABLE");
    if (url.origin !== env.RCLV_ORIGIN) return fail(403, "FORBIDDEN");
    const origin = req.headers.get("Origin");
    const callback = req.method === "GET" && url.pathname === callbackPath;
    if (!callback && origin && origin !== url.origin) return fail(403, "FORBIDDEN");
    const asset = assets.get(url.pathname);
    if (req.method === "GET" && asset) return staticAssetResponse(req, url, asset, headers);
    // During restore, first close all APIs, then reopen just the owner plane.
    // Unknown maintenance values must never accidentally reopen agent access.
    const maintenance = env.MAINTENANCE || "0";
    if (typeof env.OWNER_SECRET !== "string" || env.OWNER_SECRET.trim().length < 32 ||
        !["0", "owner-only"].includes(maintenance)) return fail(503, "UNAVAILABLE");
    if (req.method === "GET" && url.pathname === "/ws") {
      if (origin !== url.origin) return fail(403, "FORBIDDEN");
      if (url.search || req.headers.get("Upgrade")?.toLowerCase() !== "websocket") return fail(400, "INVALID_INPUT");
      const token = browserCookie(req);
      if (req.headers.has("Authorization") || !token) return fail(401, "UNAUTHORIZED");
      try {
        // Do not forward arbitrary headers, subprotocols or URL parameters.
        return await hub(env).fetch("https://hub.internal/ws", {
          headers: { Upgrade: "websocket", "X-Browser-Session": token }, redirect: "manual",
        });
      } catch { return fail(503, "UNAVAILABLE"); }
    }
    if (url.pathname === "/ws/live") {
      if (env.RCLV_BROWSER_DELTA !== "1") return fail(404, "NOT_FOUND");
      if (req.method !== "GET" || url.search || origin !== url.origin ||
          req.headers.get("Upgrade")?.toLowerCase() !== "websocket" ||
          req.headers.has("Authorization")) return fail(403, "FORBIDDEN");
      const token = browserCookie(req);
      const protocols = (req.headers.get("Sec-WebSocket-Protocol") ?? "").split(",").map(s => s.trim());
      if (!token || protocols.length !== 2 || protocols[0] !== BROWSER_PROTOCOL ||
          !BROWSER_ADMISSION.test(protocols[1])) return fail(401,"UNAUTHORIZED");
      try {
        // The admission never appears in a URL, an outbound request, the
        // negotiated subprotocol or a browser-visible data frame.
        return await hub(env).fetch(BROWSER_SOCKET,{
          headers:{Upgrade:"websocket","X-Browser-Session":token,"X-Browser-Live":protocols[1]},
          redirect:"manual",
        });
      } catch { return fail(503,"UNAVAILABLE"); }
    }
    if (url.pathname.startsWith(PRODUCT_PATH)) {
      return museProductEdge(req,url,env,{
        parse:boundedJSON,digest,fail,cookie:browserCookie,headers,
        send:input=>hub(env).fetch("https://hub.internal/",{
          method:"POST",redirect:"manual",body:JSON.stringify(input),
        }),
        socket:(cfg,pins)=>hub(env).fetch(PRODUCT_SOCKET,{redirect:"manual",headers:{
          Upgrade:"websocket","X-Rondclave-Product-Target":JSON.stringify(cfg),
          "X-Rondclave-Product-Pins":JSON.stringify(pins),
        }}),
      });
    }
    if (url.pathname.startsWith(WAKE_PATH)) {
      return museWakeEdge(req,url,env,{
        parse:boundedJSON,digest,fail,cookie:browserCookie,headers,
        send:input=>hub(env).fetch("https://hub.internal/",{
          method:"POST",redirect:"manual",body:JSON.stringify(input),
        }),
        socket:cfg=>hub(env).fetch(WAKE_SOCKET,{redirect:"manual",headers:{
          Upgrade:"websocket","X-Rondclave-Wake-Target":JSON.stringify(cfg),
        }}),
      });
    }
    if (url.pathname.startsWith(GADGET_PATH)) {
      return gadgetEdge(req, url, env, boundedJSON, input => hub(env).fetch("https://hub.internal/", {
        method: "POST", redirect: "manual", body: JSON.stringify(input),
      }), digest, fail, browserCookie, gadgetPage, headers);
    }
    if (url.pathname.startsWith("/connectors/muse/")) {
      const regular=url.pathname.startsWith(REGULAR_ROOT);
      const target=regular?museRegularTarget(env):museTarget(env);
      const assetPath=regular?"/connectors/muse/"+url.pathname.slice(REGULAR_ROOT.length):url.pathname;
      const service=regular || url.pathname.startsWith("/connectors/muse/v2/") ||
        url.pathname.startsWith("/connectors/muse/service");
      if (!target || (!regular && service && env.RCLV_MUSE_SERVICE!=="1")) return fail(404,"NOT_FOUND");
      if (maintenance!=="0") return fail(503,"UNAVAILABLE");
      const execute=async input=>{
        const productOp=input.op==="confirm_invitation"||input.op==="register_connection";
        const product=regular&&productOp?museProductConfig(env):null;
        if (isService(input.auth)!==service || (productOp&&!product) ||
            (input.op==="confirm_invitation"&&!product?.lazy)) return fail(404,"NOT_FOUND");
        const reply=await hub(env).fetch("https://hub.internal/",{
          method:"POST",redirect:"manual",
          body:JSON.stringify({...input,muse_expected:{...target,origin:url.origin,
            ...(regular?{regular:true}:{})},...(product?{product_expected:product}:{})}),
          ...(input.auth===SERVICE_CLIENT&&input.op==="wait"?{signal:req.signal}:{}),
        });
        if (reply.headers.get(MUSE_ABI)!==(service?"2":"1")) return fail(503,"UNAVAILABLE");
        const h=new Headers(reply.headers);
        h.delete(MUSE_ABI);
        return new Response(reply.body,{status:reply.status,headers:h});
      };
      const setup=(!regular||assetPath.startsWith("/connectors/muse/service"))?museAssets.get(assetPath):null;
      if (setup) {
        if (req.method!=="GET" || url.search || req.body || req.headers.has("Authorization"))
          return fail(400,"INVALID_INPUT");
        const token=browserCookie(req);
        if (!token) return fail(401,"UNAUTHORIZED");
        try {
          const probe=await execute({auth:service?SERVICE_OWNER:MUSE_OWNER,token,op:"shell",args:{}});
          if (probe.status!==200) return probe;
        } catch {return fail(503,"UNAVAILABLE");}
        let page=setup[0];
        if (regular&&assetPath==="/connectors/muse/service") {
          const auto=museProductConfig(env);
          const wake=auto?' data-muse-wake="'+(auto.lazy?"lazy":"normal")+'"':"";
          page=page.replaceAll("/connectors/muse/service",REGULAR_ROOT+"service")
            .replace('<html lang="en">','<html lang="en" data-muse-connector="regular"'+wake+'>');
          if (auto) page=page.replace("</body>",'<nav><a href="'+PRODUCT_PATH+'settings">Museの自動起動</a></nav></body>');
        }
        const h={...headers,"Content-Type":setup[1]};
        if (setup[0]===museService || setup[0]===museSetup) {
          h["Content-Security-Policy"]=h["Content-Security-Policy"]
            .replace("script-src 'self'","script-src 'self' 'wasm-unsafe-eval'");
        }
        return new Response(page,{headers:h});
      }
      return museWeb(req,url,headers,browserCookie,boundedJSON,execute);
    }
    if (url.pathname === "/mcp") {
      const bearer = req.headers.get("Authorization");
      // Requests outside the new credential family retain the original
      // dedicated connector's routing and disabled behavior.
      const legacy = !bearer?.startsWith("Bearer rm1_");
      if (legacy && !env.RCLV_INBOX_MCP) return fail(404, "NOT_FOUND");
      if (maintenance !== "0") return fail(503, "UNAVAILABLE");
      if (origin !== null && origin !== url.origin) return fail(403, "FORBIDDEN");
      const parse = legacy ? boundedJSON : request => boundedJSON(request, "chat_send");
      return (legacy ? inboxMcp : remoteMcp)(req, headers, parse, input => hub(env).fetch("https://hub.internal/", {
        method: "POST", redirect: "manual", body: JSON.stringify(input),
        ...(input.auth === "remote_mcp" ? {signal:req.signal} : {}),
      }), token => verifyRemoteMcp(token, env.OWNER_SECRET));
    }
    if (url.pathname === "/push/config") {
      if (req.method !== "GET" || url.search || req.headers.has("Authorization")) return fail(404,"NOT_FOUND");
      const pub = pushConfig(env)?.publicKey;
      return Response.json({available:!!pub,...(pub ? {public_key:pub} : {})},{headers});
    }
    const isCeremony = url.pathname === "/auth/begin" || url.pathname === "/auth/finish";
    const isSSO = callback || url.pathname === "/auth/sso/providers" || url.pathname === "/auth/sso/start";
    if (!callback && (req.method !== "POST" || (!isCeremony && !isSSO && !/^\/api\/[a-z_]{1,64}$/.test(url.pathname)))) return fail(404, "NOT_FOUND");
    if (!callback && req.headers.get("Content-Type")?.split(";")[0] !== "application/json") return fail(400, "INVALID_INPUT");
    const op = url.pathname.slice(url.pathname.lastIndexOf("/") + 1);
    if (op === "login" || op === "admin_setup" || op.startsWith("auth_") || op.startsWith("sso_")) return fail(404, "NOT_FOUND");
    if (isSSO && maintenance !== "0") return fail(503, "UNAVAILABLE");
    const bearer = req.headers.get("Authorization");
    let auth, token, session, browser;
    if (bearer !== null) {
      if (isCeremony || isSSO || op === "browser_sync") return fail(401, "UNAUTHORIZED");
      if (op === "chat_upload" || op === "chat_cancel_upload" || op.startsWith("push_")) return fail(403, "FORBIDDEN");
      if (maintenance === "owner-only") return fail(503, "UNAVAILABLE");
      if (/^Bearer [a-f0-9]{64}$/.test(bearer)) auth = "agent";
      else if (/^Bearer rclv_room_[a-f0-9]{64}$/.test(bearer)) auth = "room_agent";
      else return fail(401, "UNAUTHORIZED");
      token = bearer.slice(7);
    } else {
      if (!callback && origin !== url.origin) return fail(403, "FORBIDDEN");
      const cookies = req.headers.get("Cookie") || "";
      session = browserCookie(req);
      if (!isSSO && req.headers.has("X-Rondclave-Screen")) {
        const key = req.headers.get("X-Rondclave-Screen");
        if (!session || !/^[a-f0-9]{64}$/.test(key)) return fail(401, "UNAUTHORIZED");
        session += key;
      }
      if (isCeremony || isSSO) {
        auth = isSSO ? "sso" : "ceremony";
        token = req.headers.get("CF-Connecting-IP") || "unknown";
        browser = /(?:^|;\s*)__Host-rondclave-sso=([a-f0-9]{64})(?:;|$)/.exec(cookies)?.[1];
        if (isSSO && op === "start") browser = random();
        if (isSSO && !browser) browser = "";
      } else {
        auth = maintenance === "owner-only" ? "owner_session" : "session";
        token = session;
        if (!token) return fail(401, "UNAUTHORIZED");
      }
    }
    let args;
    try { args = callback ? { query: url.search } : await boundedJSON(req, op); }
    catch (e) { return e instanceof RangeError ? fail(413, "TOO_LONG") : fail(400, "INVALID_INPUT"); }
    if (op==="push_subscribe") {
      if (!checkPushSubscription(args?.subscription)) return fail(400,"INVALID_INPUT");
      const current = pushConfig(env)?.publicKey;
      // Do not store an authorization from a UI prepared before key rotation.
      if (current && args?.vapid_key !== current) return fail(409,"CONFLICT");
    }
    try {
      const reply = await hub(env).fetch("https://hub.internal/", {
        signal: op === "inbox_wait" || (auth === "room_agent" && op === "chat_wait") ? req.signal : undefined,
        method: "POST", redirect: "manual", body: JSON.stringify({ op, args, auth, token, browser, session: isCeremony || isSSO ? session : undefined }),
      });
      if (op === "admin_agents" && reply.ok && ["session", "owner_session"].includes(auth)) {
        // The browser may offer only features known to THIS deployment and
        // agent. Never expose binding contents, hashes or connector keys.
        const data = await reply.json();
        const target = maintenance === "0" && env.RCLV_MUSE_SERVICE === "1" ? museTarget(env) : null;
        const regular = maintenance === "0" ? museRegularTarget(env) : null;
        const auto = regular ? museProductConfig(env) : null;
        const targets = wakeAgents(env.INBOX_WAKE_AGENTS);
        const poll = /^v1:([a-z0-9_-]{1,48}):([1-9][0-9]{0,11}):[a-f0-9]{64}$/.exec(env.RCLV_INBOX_MCP ?? "");
        const activePoll = maintenance === "0" && poll && +poll[2] > Date.now()/1000;
        const outHeaders = { ...headers };
        const setCookie = reply.headers.get("Set-Cookie");
        if (setCookie) outHeaders["Set-Cookie"] = setCookie;
        const ttlHeader = reply.headers.get("X-Rondclave-Session-TTL");
        if (ttlHeader) outHeaders["X-Rondclave-Session-TTL"] = ttlHeader;
        return Response.json(data.map(agent => ({...agent, connection_host: {
          muse:target?.agent === agent.id,
          ...(regular?.agent === agent.id && agent.kind === "muse" && agent.disabled === 0 ? {
            muse_regular:true,
            ...(auto ? {muse_wake_mode: auto.lazy ? "lazy" : "normal"} : {}),
          } : {}),
          dots_wake:maintenance === "0" && typeof env.INBOX_WAKE?.fetch === "function" && targets?.includes(agent.id) === true,
          scheduled:!!activePoll && poll[1] === agent.id,
          webhook:maintenance === "0" && typeof env.WEBHOOK_EGRESS?.fetch === "function",
        }})), {headers: outHeaders});
      }
      if (!["chat_whoami","browser_sync"].includes(op) || ["agent","room_agent"].includes(auth) || !reply.ok) return reply;
      // Identify the web build actually served at this edge, not the Hub ABI.
      const h = new Headers(reply.headers);
      h.set("X-Rondclave-Release", webReleaseHeader);
      h.set("X-Rondclave-Live", op === "browser_sync" && env.RCLV_BROWSER_DELTA === "1" ? "3-ws" : "hints-ws");
      return new Response(reply.body, { status: reply.status, headers: h });
    } catch { return callback ? callbackResult(headers) : fail(503, "UNAVAILABLE"); }
  },
};

// Only this trusted adapter sees the imported memory and the SQL API.
// A SQL result is copied into Wasm via alloc and consumed by Rust immediately.
function bind(sql) {
  function bytes(ptr, size) { return new Uint8Array(wasm.memory.buffer, ptr, size); }
  function put(value) {
    const input = encoder.encode(JSON.stringify(value));
    const ptr = wasm.alloc(input.length);
    bytes(ptr, input.length).set(input);
    return [ptr, input.length];
  }
  function query(ptr, size) {
    try {
      const [stmt, values] = JSON.parse(decoder.decode(bytes(ptr, size)));
      const [out, length] = put(sql.exec(stmt, ...values).toArray());
      return (BigInt(out) << 32n) | BigInt(length);
    } catch (e) { return isFull(e) ? 1n : 0n; }
  }
  function exec(ptr, size) {
    try {
      const [stmt, values] = JSON.parse(decoder.decode(bytes(ptr, size)));
      sql.exec(stmt, ...values).toArray();
      return 0;
    } catch (e) { return isFull(e) ? 1 : 2; }
  }
  const wasm = new WebAssembly.Instance(module, { rondclave: { query, exec } }).exports;
  return input => {
    const raw = wasm.invoke(...put(input));
    const ptr = Number(raw >> 32n), length = Number(raw & 0xffffffffn);
    try { return JSON.parse(decoder.decode(bytes(ptr, length))); }
    finally { wasm.release(ptr, length); }
  };
}

class Abort extends Error {
  constructor(reply) { super("Rollback"); this.reply = reply; }
}

export class Hub extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.storage = ctx.storage;
    this.owner = digest(env.OWNER_SECRET);
    this.guard = Number(env.RONDCLAVE_GUARD || 0);
    this.storageLimit = Number(env.RONDCLAVE_STORAGE_LIMIT ?? 900000000);
    if (!Number.isSafeInteger(this.guard) || this.guard < 0 ||
        !Number.isSafeInteger(this.storageLimit) || this.storageLimit <= 0) {
      throw new Error("Invalid storage guard configuration");
    }
    this.waiters = new Set();
    this.presence = new Map();
    this.presenceLastBroadcast = new Map();
    this.run = bind(ctx.storage.sql);
    // Fixed transport-only heartbeat: no cookies, room data, SQL, or wake dispatch.
    if (env.RCLV_BROWSER_DELTA === "1") {
      ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair(BROWSER_PING, "rclv-delta-pong/v3"));
    } else {
      // Hibernated peers can outlive a deployment. Do not wait for a scope
      // command or publish: quiet/pre-scope sockets can otherwise pong forever.
      if (ctx.getWebSocketAutoResponse()?.request === BROWSER_PING)
        ctx.setWebSocketAutoResponse();
      this.#resetBrowserTransport();
    }
    let schemaCurrent = false;
    try {
      schemaCurrent = ctx.storage.kv?.get("rondclave_schema_sig") === schemaFingerprint &&
        !ctx.storage.sql.exec("SELECT 1 FROM sqlite_master WHERE type='index' AND name='messages_room_seq'").toArray().length &&
        ctx.storage.sql.exec("PRAGMA table_info(messages)").toArray().some(c => c.name === "edited_at");
    } catch { schemaCurrent = false; }
    if (!schemaCurrent) {
      ctx.storage.transactionSync(() => {
        // Migrate existing hubs once. Never expose the old permission view
        // between its removal and the rest of this transaction.
        if (!ctx.storage.sql.exec("PRAGMA table_info(room_lifecycle)").toArray().length)
          ctx.storage.sql.exec("DROP VIEW IF EXISTS room_access");
        // Schema statements are static, contain no embedded semicolons.
        for (const ddl of [schema, inboxSchema, pushSchema])
          for (const stmt of ddl.split(";")) if (stmt.trim()) ctx.storage.sql.exec(stmt);
        if (!ctx.storage.sql.exec("PRAGMA table_info(messages)").toArray().some(c => c.name === "edited_at"))
          ctx.storage.sql.exec("ALTER TABLE messages ADD COLUMN edited_at INTEGER");
        // Each separately delimited trigger has one complete SQLite statement.
        for (const trigger of museInviteTriggers.split("-- next-trigger"))
          if (trigger.trim()) ctx.storage.sql.exec(trigger);
      });
      try { ctx.storage.kv?.put("rondclave_schema_sig", schemaFingerprint); } catch {}
    }
    this.museWakeEnabled = !!museWakeConfig(env);
    this.museProductEnabled = !!museProductConfig(env);
    this.#armPromise = null;
    this.#armDirty = false;
    // Only a deployment-owned service binding can receive hints. During
    // maintenance there must be no background operation on the agent plane.
    this.wakeAgents = wakeAgents(env.INBOX_WAKE_AGENTS);
    this.dispatchAvailable = this.wakeAgents?.length !== 0 && typeof env.INBOX_WAKE?.fetch === "function" &&
      (env.MAINTENANCE || "0") === "0" && typeof env.OWNER_SECRET === "string" &&
      env.OWNER_SECRET.trim().length >= 32 && validOrigin(env.RCLV_ORIGIN);
    // Generic text previews require a separately constrained private egress
    // binding. Never reinterpret INBOX_WAKE or fetch a receiver from this Hub.
    this.webhookAvailable = typeof env.WEBHOOK_EGRESS?.fetch === "function" &&
      (env.MAINTENANCE || "0") === "0" && typeof env.OWNER_SECRET === "string" &&
      env.OWNER_SECRET.trim().length >= 32 && validOrigin(env.RCLV_ORIGIN);
    if (gadgetScope(env)) this.pilotDigest = digest(env.RCLV_GADGET_PILOT);
    this.humanPush = typeof env.OWNER_SECRET === "string" && env.OWNER_SECRET.trim().length >= 32 &&
      validOrigin(env.RCLV_ORIGIN) ? pushConfig(env) : null;
    this.armedFor = Infinity;
    this.recheckAlarm = false;
    // The same durable alarm services local disposal even with no wake adapter.
    this.purgeEnabled = (env.MAINTENANCE || "0") === "0";
    this.purgeAt = this.purgeEnabled && ctx.storage.sql.exec("SELECT 1 FROM room_purge LIMIT 1").toArray().length
      ? Date.now() : Infinity;
    if (this.purgeEnabled) {
      const [pending] = ctx.storage.sql.exec("SELECT MIN(expires)*1000 AS due FROM attachment_uploads WHERE file_id IS NULL").toArray();
      this.purgeAt = Math.min(this.purgeAt, pending.due ?? Infinity);
    }
    if (this.dispatchAvailable || this.webhookAvailable || this.pilotDigest || this.humanPush ||
        (museWakeConfig(env) && ctx.getWebSockets(WAKE_TAG).length) ||
        (museProductConfig(env) && ctx.getWebSockets(PRODUCT_TAG).length) ||
        Number.isFinite(this.purgeAt)) ctx.blockConcurrencyWhile(async () => {
      try {
        this.armedFor = await this.storage.getAlarm() ?? Infinity;
        // Reconcile a lost earlier reservation without replacing a firing alarm.
        if (this.armedFor > Date.now()) await this.#arm(await this.owner);
      } catch {
        // Alarm availability must not gate read access or the owner's stop button.
        this.recheckAlarm = true;
      }
    });
  }
  #armPromise;
  #armDirty;

  #readOnly(input) {
    const now = Date.now();
    return this.run({
      ...input, random: ZERO_RANDOM, guard: this.guard, now: Math.floor(now / 1000),
      read_only: true,
      gadget_send_scope: null,
      now_ms: now,
      dispatch_available: this.dispatchAvailable,
      webhook_available: this.webhookAvailable,
      push_available: !!this.humanPush,
      storage_bytes: this.storage.sql.databaseSize, storage_limit: this.storageLimit,
    });
  }

  transact(input) {
    try {
      const entropy = random(), now = Date.now();
      return this.storage.transactionSync(() => {
        const reply = this.run({
          ...input, random: entropy, guard: this.guard, now: Math.floor(now / 1000),
          read_only: false,
          // Hosted transport policy comes only from the live Hub environment.
          // Never let arbitrary chat args or internal input select a fanout.
          gadget_send_scope: input.op === "chat_send" && this.pilotDigest ? gadgetScope(this.env) : null,
          now_ms: now,
          dispatch_available: this.dispatchAvailable && (input.op !== "admin_inbox" ||
            !this.wakeAgents || this.wakeAgents.includes(input.args?.id)),
          webhook_available: this.webhookAvailable,
          push_available: !!this.humanPush,
          storage_bytes: this.storage.sql.databaseSize, storage_limit: this.storageLimit,
        });
        if (!reply.commit) throw new Abort(reply);
        return reply;
      });
    } catch (e) {
      if (e instanceof Abort) return e.reply;
      if (isFull(e)) return { status: 507, data: { error: { code: "STORAGE_FULL", message: "Storage full" } } };
      throw e;
    }
  }
  async fetch(req) {
    const owner_hash = await this.owner;
    if (req.method === "GET" && req.headers.get("Upgrade")?.toLowerCase() === "websocket") {
      if (req.url === PRODUCT_SOCKET) {
        const cfg=museProductConfig(this.env);
        if (!cfg || req.headers.get("X-Rondclave-Product-Target")!==JSON.stringify(cfg))
          return fail(401,"UNAUTHORIZED");
        const raw=req.headers.get("X-Rondclave-Product-Pins");
        if (!raw || raw.length>4096) return fail(400,"INVALID_INPUT");
        let pins;
        try { pins=JSON.parse(raw); } catch { return fail(400,"INVALID_INPUT"); }
        const plan=this.#productPlan(owner_hash,cfg,pins);
        if (plan.status!==200) return fail(plan.status,"WAKE_UNAVAILABLE");
        const [client,server]=Object.values(new WebSocketPair());
        for (const prior of this.ctx.getWebSockets(PRODUCT_TAG)) prior.close(1000,"reconnected");
        this.ctx.acceptWebSocket(server,[PRODUCT_TAG]);
        server.serializeAttachment({wake:true,generation:plan.data.generation,pins,last:{}});
        this.ctx.waitUntil(this.#arm(owner_hash));
        return new Response(null,{status:101,webSocket:client});
      }
      if (req.url === WAKE_SOCKET) {
        const cfg = museWakeConfig(this.env);
        if (!cfg || req.headers.get("X-Rondclave-Wake-Target") !== JSON.stringify(cfg))
          return fail(401,"UNAUTHORIZED");
        const plan = this.#wakePlan(owner_hash,cfg);
        if (plan.status !== 200) return fail(plan.status,"WAKE_UNAVAILABLE");
        const [client,server] = Object.values(new WebSocketPair());
        for (const prior of this.ctx.getWebSockets(WAKE_TAG)) prior.close(1000,"reconnected");
        this.ctx.acceptWebSocket(server,[WAKE_TAG]);
        server.serializeAttachment({wake:true,generation:plan.data.generation,last:null});
        this.ctx.waitUntil(this.#arm(owner_hash));
        return new Response(null,{status:101,webSocket:client});
      }
      const auth = { owner_hash, owner_only: this.env.MAINTENANCE === "owner-only" };
      const browser = req.url === BROWSER_SOCKET;
      if (browser && this.env.RCLV_BROWSER_DELTA !== "1") return fail(404,"NOT_FOUND");
      const admission = req.headers.get("X-Browser-Live");
      if (browser && !BROWSER_ADMISSION.test(admission ?? "")) return fail(401,"UNAUTHORIZED");
      const result = this.transact({ ...auth, live: browser ? "browser-subscribe" : "subscribe",
        token: req.headers.get("X-Browser-Session"), ...(browser ? {admission} : {}) });
      if (result.status !== 200) return fail(401, "UNAUTHORIZED");
      const subscriber=result.data;
      if (typeof subscriber?.viewer !== "string") return fail(503,"UNAVAILABLE");
      const tag = "viewer:" + subscriber.viewer;
      if (this.ctx.getWebSockets().length - this.ctx.getWebSockets(WAKE_TAG).length -
            this.ctx.getWebSockets(PRODUCT_TAG).length >= 32 || this.ctx.getWebSockets(tag).length >= 6) {
        // Reclaim expired sessions when a new tab needs the slot. Do not
        // disconnect an expired tab just because a private post arrived.
        this.#publish("Sessions", auth);
        if (this.ctx.getWebSockets().length - this.ctx.getWebSockets(WAKE_TAG).length -
            this.ctx.getWebSockets(PRODUCT_TAG).length >= 32 || this.ctx.getWebSockets(tag).length >= 6)
          return fail(429, "RATE_LIMITED");
      }
      const [client, server] = Object.values(new WebSocketPair());
      this.ctx.acceptWebSocket(server, browser ? [tag,BROWSER_TAG] : [tag]);
      if (!browser) {
        server.serializeAttachment(subscriber);
        return new Response(null,{status:101,webSocket:client});
      }
      // Older binaries skip all wake:true attachments before legacy Rust
      // decoding. This socket has neither agent wake tag, so the sentinel
      // never routes it to either agent. The new publisher checks browser first.
      const scope={browser:true,wake:true,subscriber,cursor:0};
      server.serializeAttachment(scope);
      // Complete the network upgrade before queueing any app data. The
      // client's first scope command seals and returns the atomic baseline.
      return new Response(null,{status:101,webSocket:client,
        headers:{"Sec-WebSocket-Protocol":BROWSER_PROTOCOL}});
    }
    const input = await req.json();
    input.owner_hash = owner_hash;
    if (input.auth === "inbox_mcp") input.connector_binding = this.env.RCLV_INBOX_MCP;
    const gadget = input.auth === GADGET_AUTH || input.auth === GADGET_OWNER;
    const museWake = input.auth === WAKE_AUTH || input.auth === WAKE_OWNER;
    delete input.muse_wake_target;
    if (museWake) {
      const cfg = museWakeConfig(this.env);
      const expected = input.wake_expected;
      if (!cfg || expected?.agent !== cfg.agent || expected?.room !== cfg.room || expected?.digest !== cfg.digest || expected?.sidechat !== cfg.sidechat)
        return new Response(null,{status:503});
      input.muse_wake_target = cfg;
    }
    delete input.wake_expected;
    const museProduct = [PRODUCT_AUTH,PRODUCT_OWNER,PRODUCT_TICKET].includes(input.auth);
    const productConfirmation=input.auth===SERVICE_CLIENT&&input.op==="confirm_invitation";
    const productRegistration=input.auth===SERVICE_OWNER&&input.op==="register_connection";
    delete input.muse_product_target;
    if (museProduct || productConfirmation || productRegistration) {
      const cfg=museProductConfig(this.env);
      const expected=input.product_expected;
      if (!cfg || (productConfirmation&&!cfg.lazy) || expected?.agent!==cfg.agent ||
          expected?.digest!==cfg.digest || expected?.lazy!==cfg.lazy)
        return new Response(null,{status:503});
      input.muse_product_target=cfg;
    }
    delete input.product_expected;

    delete input.gadget_pilot;
    if (gadget && this.pilotDigest && input.gadget_expected === await this.pilotDigest)
      input.gadget_pilot = gadgetScope(this.env);
    delete input.gadget_expected;
    const service = isService(input.auth);
    const muse = service || input.auth === MUSE_OWNER || input.auth === MUSE_CLIENT || input.auth === MUSE_PROBE;
    if (muse) {
      const expected=input.muse_expected;
      const regular=expected?.regular===true;
      const target=regular?museRegularTarget(this.env):museTarget(this.env);
      // Existing and regular registrations never choose by client-supplied
      // IDs; both layers independently resolve their configured target.
      delete input.muse_regular;
      input.muse_target = target && (regular?service:(!service || this.env.RCLV_MUSE_SERVICE==="1")) &&
        (!(productConfirmation||productRegistration)||regular) &&
        expected?.agent === target.agent &&
        expected.room === target.room && expected.origin === this.env.RCLV_ORIGIN &&
        (this.env.MAINTENANCE || "0") === "0" &&
        (input.op!=="confirm_invitation" || museProductConfig(this.env)?.lazy) ? target : null;
      if (regular) input.muse_regular=true; // Derive only from the independently checked route.
      delete input.muse_expected;
    }
    const { op, args } = input;
    // Enrich only the explicit browser owner invite disclosure. The normal
    // roster/API are unchanged and opening the disclosure needs no extra poll.
    delete input.muse_table_target;
    if (input.auth==="session" && op==="admin_access" && args?.include_muse_invite===true)
      input.muse_table_target=museProductConfig(this.env);
    const started = Date.now();
    const museWait = input.auth === SERVICE_CLIENT && op === "wait";
    const remoteCallName = input.auth === "remote_mcp" && args?.method === "tools/call"
      ? args.params?.name : null;
    const remoteChatWait = remoteCallName === "chat_wait";
    const remoteInboxWait = remoteCallName === "inbox_wait";
    const remoteWait = remoteChatWait || remoteInboxWait;
    const isInboxWait = op === "inbox_wait" || remoteInboxWait;
    const remoteInboxArm = remoteCallName === "inbox_claim" || remoteCallName === "inbox_wait" ||
      remoteCallName === "inbox_close";
    const abortableWait = remoteWait || museWait || isInboxWait || input.auth === "room_agent";
    if ((remoteWait || museWait) && req.signal.aborted) return fail(499, "DISCONNECTED");
    // An invalid/cross-scope call never enters the wait queue. The Rust
    // transaction still owns authorization, the MCP catalog and response shape.
    const waitData = reply => {
      if (!remoteWait) return reply.data;
      if (reply.data?.result?.isError || reply.data?.error) return null;
      const payload = reply.data?.result?.content?.[0]?.text;
      try { return payload ? JSON.parse(payload) : null; } catch { return null; }
    };
    if (isInboxWait) {
      if (req.signal.aborted) return fail(499, "DISCONNECTED");
      if (this.waiters.size >= 32) return fail(429, "RATE_LIMITED");
      const timeArgs = remoteInboxWait ? args?.params?.arguments : args;
      input.wait_deadline_ms = started + (Number.isInteger(timeArgs?.timeout_s) &&
        timeArgs.timeout_s >= 1 && timeArgs.timeout_s <= 20 ? timeArgs.timeout_s : 20) * 1000;
    }
    let reply;
    input.origin = this.env.RCLV_ORIGIN;
    input.owner_only = this.env.MAINTENANCE === "owner-only";
    const step = (op, args) => this.transact({ ...input, op, args });
    if (input.auth === "sso") {
      // Parsing exceptions can include configuration secrets. Keep them local.
      try {
        const { handleSSO } = await loadOidc();
        return await handleSSO(this.env, input, step, headers, random);
      } catch { return op === "callback" ? callbackResult(headers) : fail(503, "UNAVAILABLE"); }
    }
    if (input.auth === "ceremony") {
      const expires = Number(this.env.RCLV_SETUP_EXPIRES);
      input.setup_hash = /^[a-f0-9]{64}$/.test(this.env.RCLV_SETUP_HASH) ? this.env.RCLV_SETUP_HASH : null;
      input.setup_expires = Number.isSafeInteger(expires) && expires > 0 ? expires : 0;
      const { ceremony } = await loadPasskeys();
      reply = await ceremony(input, step);
    } else {
      reply = this.transact(input);
    }
    if (reply.commit && reply.change) {
      // The write has committed. A transport failure must never turn it into
      // an ambiguous POST failure. Reconnect catch-up repairs missed hints after a transport drop.
      try { this.#publish(reply.change, { owner_hash, owner_only: input.owner_only }); }
      catch { this.#resetBrowserTransport(); /* no privileged fallback broadcast */ }
    }
    if (reply.commit && reply.presence) {
      try { this.#applyPresence(owner_hash, reply.presence, input.owner_only); }
      catch { /* ephemeral presence never breaks committed calls */ }
    }
    const purging = reply.commit && op === "admin_delete_room" && this.purgeEnabled;
    if (purging) this.purgeAt = Math.min(this.purgeAt, Date.now() + 100);
    const uploadAt = op === "chat_upload" && reply.commit && this.purgeEnabled ? reply.data.expires * 1000 : Infinity;
    const uploading = Number.isFinite(uploadAt) && uploadAt < this.purgeAt;
    if (uploading) this.purgeAt = uploadAt;
    if (reply.commit && (purging || uploading || this.recheckAlarm ||
        (this.dispatchAvailable && (reply.wake || op === "inbox_claim" || op === "inbox_wait" ||
         remoteInboxArm ||
         (input.auth === "inbox_mcp" && args.params?.name === "inbox_claim") ||
         ((input.auth === MUSE_CLIENT || input.auth === SERVICE_CLIENT) && op === "pull"))) ||
        (this.humanPush && (reply.wake || reply.human_push)) ||
        ((this.webhookAvailable || (this.pilotDigest && gadgetScope(this.env))) && reply.wake) ||
        ((reply.wake || reply.change || (input.auth === SERVICE_CLIENT && ["pull","finish"].includes(op))) &&
          (this.ctx.getWebSockets(WAKE_TAG).length || this.ctx.getWebSockets(PRODUCT_TAG).length)))) {
      // Do not await between the SQL snapshot and waiter registration.
      this.ctx.waitUntil(this.#arm(owner_hash));
    }
    if (reply.wake) for (const wake of this.waiters) wake();
    let refreshTtl = reply.commit && reply.status === 200 &&
      Number.isSafeInteger(reply.session_refresh_ttl) && reply.session_refresh_ttl > 0
      ? reply.session_refresh_ttl : null;
    if ((op === "chat_wait" || isInboxWait || museWait || remoteWait) && reply.status === 200) {
      const timeArgs = remoteWait ? args?.params?.arguments : args;
      const end = input.wait_deadline_ms ?? (started + Math.min(20, timeArgs?.timeout_s ?? 20) * 1000);
      const epoch = waitData(reply)?.epoch;
      while (reply.status === 200) {
        const data = waitData(reply);
        if (!data || (isInboxWait ? data.status !== "waiting" :
            !Array.isArray(data.messages) || data.messages.length || data.epoch !== epoch)) break;
        const deadline = Math.min(end, data.idle_until_ms ?? end);
        if (Date.now() >= deadline) break;
        if (this.waiters.size >= 32) {
          reply = {status:429,data:{error:{code:"RATE_LIMITED"}}};
          break;
        }
        // No await between the snapshot and waiter registration. Always re-authenticate on wake.
        await new Promise(resolve => {
          const wake = () => {
            clearTimeout(timer);
            this.waiters.delete(wake);
            req.signal.removeEventListener("abort", wake);
            resolve();
          };
          const timer = setTimeout(wake, Math.max(1, deadline - Date.now()));
          this.waiters.add(wake);
          if (abortableWait) req.signal.addEventListener("abort", wake, { once: true });
        });
        // Never let a disconnected poll acquire a full processing lease.
        if (abortableWait && req.signal.aborted) return fail(499, "DISCONNECTED");
        reply = this.transact(input);
        if (reply.commit && reply.presence) {
          try { this.#applyPresence(owner_hash, reply.presence, input.owner_only); }
          catch { /* ephemeral presence never breaks committed calls */ }
        }
        if (reply.commit && reply.status === 200 &&
            Number.isSafeInteger(reply.session_refresh_ttl) && reply.session_refresh_ttl > 0) {
          refreshTtl = reply.session_refresh_ttl;
        }
        if (reply.wake) for (const wake of this.waiters) wake();
        if (isInboxWait && this.dispatchAvailable && reply.commit)
          this.ctx.waitUntil(this.#arm(owner_hash));
      }
    }
    if (op === "admin_webhook" && args?.action === "test" && reply.status === 200) {
      // The owner requested a signed synthetic callback. Suppress all
      // intermediary credentials and receiver details from the HTTP result.
      const delivered = await this.#webhookReply(reply.data?.private_webhook_envelope, true);
      if (delivered.code !== 204 || !delivered.proof ||
          this.#dispatch(owner_hash, "webhook_probe_confirm", {id:args.id,
            generation:reply.data?.private_generation,event_id:reply.data?.private_event_id,proof:delivered.proof}) !== true)
        return fail(502, "CALLBACK_FAILED");
      return Response.json({ delivered: true, verified: true }, { headers });
    }
    if (op === "admin_access" && args?.pending_only === true && reply.status === 200 &&
        reply.data.invites?.some(i => i.method === "sso")) {
      const { labelRequests } = await loadOidc();
      labelRequests(this.env, reply.data.invites);
    }
    const h = { ...headers };
    if (muse) h[MUSE_ABI] = service ? "2" : "1";
    if (gadget) h[GADGET_ABI] = "1";
    if (museWake) h[WAKE_ABI] = "1";
    if (museProduct) h[PRODUCT_ABI] = "2";
    if ((op === "chat_attachment" || (input.auth === SERVICE_CLIENT && op === "attachment")) && reply.status === 200) {
      h["Content-Disposition"] = 'attachment; filename="attachment.json"';
    }
    if (input.auth === "ceremony" && op === "finish" && reply.status === 200 && reply.data.session) {
      h["Set-Cookie"] = `__Host-rondclave=${reply.data.session}; Path=/; Max-Age=${SESSION_MAX_AGE}; HttpOnly; Secure; SameSite=Strict`;
      delete reply.data.session;
    } else if (input.auth === "ceremony" && op === "finish" && reply.status === 200 &&
               reply.data.status === "pending" && reply.data.method === "sso") {
      h["Set-Cookie"] = "__Host-rondclave-sso=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax";
    } else if (op === "logout" && reply.status === 200) {
      h["Set-Cookie"] = "__Host-rondclave=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Strict";
    } else if (["session", "owner_session"].includes(input.auth) && op !== "logout" &&
               reply.status === 200 && refreshTtl !== null) {
      const cookieOnly = typeof input.token === "string" ? input.token.slice(0, 64) : "";
      if (/^[a-f0-9]{64}$/.test(cookieOnly)) {
        h["Set-Cookie"] = `__Host-rondclave=${cookieOnly}; Path=/; Max-Age=${refreshTtl}; HttpOnly; Secure; SameSite=Strict`;
        h["X-Rondclave-Session-TTL"] = String(refreshTtl);
      }
    }
    return Response.json(reply.data, { status: reply.status, headers: h });
  }

  #dispatch(owner_hash, dispatch, args = {}) {
    // A removed route may still have queued work. Exclude it before
    // reserving a slot, not after selecting the earliest batch.
    const gadget = dispatch === "gadget_schedule" || dispatch === "gadget_take";
    const reply = this.transact({ owner_hash, dispatch, args: { ...args, wake_agents: this.wakeAgents },
      ...(gadget ? {gadget_pilot: gadgetScope(this.env)} : {}),
    });
    if (!reply.commit) throw new Error("Inbox alarm transaction failed");
    if (reply.wake) for (const wake of this.waiters) wake();
    if (reply.change) {
      try { this.#publish(reply.change, { owner_hash, owner_only: false }); }
      catch { this.#resetBrowserTransport(); }
    }
    if (reply.presence) {
      try { this.#applyPresence(owner_hash, reply.presence, false); }
      catch { /* ephemeral presence never breaks alarm dispatch */ }
    }
    return reply.data;
  }

  #productPlan(owner_hash,muse_product_target,pins) {
    return this.transact({owner_hash,owner_only:false,dispatch:"muse_product_plan",
      origin:this.env.RCLV_ORIGIN,muse_product_target,pins});
  }

  #productTick(owner_hash) {
    const sockets=this.ctx.getWebSockets(PRODUCT_TAG);
    if (!sockets.length) return Infinity;
    const cfg=museProductConfig(this.env);
    let next=Infinity;
    for (const peer of sockets) {
      if (peer.readyState!==WebSocket.OPEN) continue;
      try {
        const att=peer.deserializeAttachment();
        const plan=cfg && att?.wake===true ? this.#productPlan(owner_hash,cfg,att.pins) : null;
        if (plan?.status!==200 || att.generation!==plan.data.generation) {
          peer.close(4001,"wake unavailable");
          continue;
        }
        if (Number.isSafeInteger(plan.data.expires)) next=Math.min(next,plan.data.expires*1000);
        const last={};
        for (const r of plan.data.routes) {
          if (r.event) {
            last[r.channel_id]=r.event.batch_id;
            if (att.last[r.channel_id]!==r.event.batch_id) peer.send(JSON.stringify(r.event));
          } else if (Number.isSafeInteger(r.ready_ms) && r.ready_ms>Date.now()) {
            next=Math.min(next,r.ready_ms);
          }
        }
        peer.serializeAttachment({...att,last});
      } catch { /* no fallback authorization or destination */ }
    }
    return next;
  }

  #wakePlan(owner_hash, muse_wake_target) {
    return this.transact({owner_hash,owner_only:false,dispatch:"muse_wake_plan",
      origin:this.env.RCLV_ORIGIN,muse_wake_target});
  }

  #wakeTick(owner_hash) {
    const sockets = this.ctx.getWebSockets(WAKE_TAG);
    if (!sockets.length) return Infinity;
    const cfg = museWakeConfig(this.env);
    const plan = cfg ? this.#wakePlan(owner_hash,cfg) : null;
    let next = Infinity;
    for (const sock of sockets) {
      try {
        if (sock.readyState !== WebSocket.OPEN) continue;
        const peer = sock.deserializeAttachment();
        if (plan?.status !== 200 || peer?.wake !== true || peer.generation !== plan.data.generation) {
          sock.close(4001,"wake unavailable");
          continue;
        }
        if (Number.isSafeInteger(plan.data.expires)) next = Math.min(next,plan.data.expires*1000);
        const event = plan.data.event;
        if (event && peer.last !== event.batch_id) {
          sock.send(JSON.stringify(event));
          sock.serializeAttachment({...peer,last:event.batch_id});
        } else if (!event) {
          // A manual V2 pull may temporarily lease an unreserved batch.
          // Reoffer it after that lease, not after a launcher reservation.
          if (peer.last !== null) sock.serializeAttachment({...peer,last:null});
          if (Number.isSafeInteger(plan.data.ready_ms) && plan.data.ready_ms > Date.now())
            next = Math.min(next,plan.data.ready_ms);
        }
      } catch { /* reconnect can reoffer a still-unreserved batch */ }
    }
    return next;
  }

  #arm(owner_hash) {
    if (this.#armPromise) {
      this.#armDirty = true;
      return this.#armPromise;
    }
    const p = (async () => {
      try {
        do {
          this.#armDirty = false;
          await this.#armOnce(owner_hash);
        } while (this.#armDirty);
      } finally {
        if (this.#armPromise === p) this.#armPromise = null;
      }
    })();
    this.#armPromise = p;
    return p;
  }

  async #armOnce(owner_hash) {
    // A failed reservation is safe to retry, unlike an ambiguous delivery.
    // Re-read SQL each time: a concurrent stop, claim or new post can change it.
    for (let attempt = 0; ; attempt++) {
      let due;
      try {
        const pilotScope = this.pilotDigest ? gadgetScope(this.env) : null;
        let combinedAt = null;
        if (this.dispatchAvailable || this.webhookAvailable || this.humanPush || pilotScope) {
          const reply = this.#readOnly({
            owner_hash, dispatch: "schedule_all", args: { wake_agents: this.wakeAgents },
            ...(pilotScope ? { gadget_pilot: pilotScope } : {}),
          });
          if (!reply.commit) throw new Error("Inbox alarm transaction failed");
          combinedAt = reply.data;
        }
        const museWakeAt = this.museWakeEnabled || this.ctx.getWebSockets(WAKE_TAG).length
          ? this.#wakeTick(owner_hash) : Infinity;
        const museProductAt = this.museProductEnabled || this.ctx.getWebSockets(PRODUCT_TAG).length
          ? this.#productTick(owner_hash) : Infinity;
        due = Math.min(this.purgeAt, combinedAt ?? Infinity, museWakeAt, museProductAt);
        this.recheckAlarm = false;
        if (due === null || due >= this.armedFor) return;
        this.armedFor = due;
        await this.storage.setAlarm(due);
        return;
      } catch (error) {
        if (due !== undefined && this.armedFor !== due) return;
        this.armedFor = Infinity;
        this.recheckAlarm = true;
        if (attempt >= 2) throw error;
      }
    }
  }

  async alarm() {
    this.armedFor = Infinity;
    if (!this.dispatchAvailable && !this.webhookAvailable && !this.pilotDigest && !this.humanPush &&
        !this.ctx.getWebSockets(WAKE_TAG).length && !this.ctx.getWebSockets(PRODUCT_TAG).length &&
        !Number.isFinite(this.purgeAt)) return;
    const owner_hash = await this.owner;
    if (this.purgeAt <= Date.now()) {
      try { this.purgeAt = this.#dispatch(owner_hash, "purge") ?? Infinity; }
      catch { this.purgeAt = Date.now() + 60_000; }
    }
    // Bound work per alarm and re-arm from SQL. Independent egress subsystems
    // run concurrently, while gadget pilot stays serialized after inbox takes.
    const tasks = [];
    const pilotActive = !!(this.pilotDigest && gadgetScope(this.env));
    if (this.dispatchAvailable || pilotActive) {
      tasks.push((async () => {
        for (let i = 0; this.dispatchAvailable && i < 8; ++i) {
          const ready = this.#dispatch(owner_hash, "take");
          if (!ready) break;
          let retry = false;
          try {
            const response = await this.env.INBOX_WAKE.fetch("https://inbox.internal/wake", {
              method: "POST", redirect: "manual", headers: { "Content-Type": "application/json" },
              body: JSON.stringify(ready.event), signal: AbortSignal.timeout(5000),
            });
            retry = response.status === 429;
            await response.body?.cancel();
          } catch { /* unknown acceptance is not permission to resend */ }
          this.#dispatch(owner_hash, "settle", {
            attempt_id: ready.attempt_id, batch_id: ready.event.batch_id, retry,
          });
        }
        if (pilotActive && gadgetScope(this.env)) {
          const event = this.#dispatch(owner_hash, "gadget_take");
          if (event) {
            try {
              const response = await this.env.MUSE_PILOT_WAKE.fetch("https://pilot.internal/wake", {
                method:"POST", redirect:"manual", signal:AbortSignal.timeout(5000),
                headers:{"Content-Type":"application/json"}, body:JSON.stringify(event),
              });
              await response.body?.cancel();
            } catch { /* One synthetic attempt: never retry an uncertain wake. */ }
          }
        }
      })());
    }
    if (this.webhookAvailable) {
      tasks.push((async () => {
        for (let i = 0; i < 8; ++i) {
          const ready = this.#dispatch(owner_hash, "webhook_take");
          if (!ready) break;
          if (ready.skipped) continue;
          const delivered = await this.#webhookReply(ready.envelope);
          this.#dispatch(owner_hash, "webhook_settle", {
            attempt_id: ready.attempt_id,
            event_id: ready.event_id,
            retry: delivered.code === 429,
            delivered_ok: delivered.code === 204,
            ...(delivered.code === 204 ? { agent_status: delivered.agentStatus } : {}),
          });
        }
      })());
    }
    if (this.humanPush) {
      tasks.push((async () => {
        for (let n=0; n<4; ++n) {
          const job=this.#dispatch(owner_hash,"push_take");
          if (!job) break;
          if (job.skip) continue;
          const state=await deliverHumanPush(job,this.humanPush,{
            consent:()=>this.#dispatch(owner_hash,"push_guard",{ticket:job.ticket})===true,
          });
          if (state==="gone") this.#dispatch(owner_hash,"push_gone",{device:job.device,revision:job.revision});
        }
      })());
    }
    if (tasks.length) {
      const results = await Promise.allSettled(tasks);
      for (const r of results) if (r.status === "rejected") throw r.reason;
    }
    await this.#arm(owner_hash);
  }

  async #webhookReply(envelope, probing = false) {
    if (!this.webhookAvailable || !envelope || typeof envelope.body !== "string") return {code:502};
    try {
      const result = await this.env.WEBHOOK_EGRESS.fetch("https://rondclave-webhook.internal/v1/deliver", {
        method: "POST", redirect: "manual", headers: { "Content-Type": "application/json" },
        body: JSON.stringify(envelope), signal: AbortSignal.timeout(4500),
      });
      const code = result.status === 204 ? 204 :
        result.status === 429 && result.headers.get("x-rclv-egress-refused") === "1" ? 429 : 502;
      const rawStatus = code === 204 ? result.headers.get("X-Rclv-Agent-Status")?.trim() : null;
      const agentStatus = rawStatus === "thinking" || rawStatus === "working" || rawStatus === "idle"
        ? rawStatus : "thinking";
      const proof = probing && code === 204 ? result.headers.get("X-Rclv-Probe-Proof") : null;
      await result.body?.cancel();
      return {code,agentStatus,proof: /^[a-f0-9]{64}$/.test(proof || "") ? proof : null};
    } catch {
      // An ambiguous attempt is never blind-retried. All messages remain pullable.
      return {code:502};
    }
  }

  #resetBrowserTransport(peers) {
    // A detected publisher failure must not leave a live client displaying
    // an unconfirmed grant. No room metadata, cause or bodies in this close.
    const sockets = peers ?? this.ctx.getWebSockets();
    for (const socket of sockets) {
      try {
        if (socket.readyState === WebSocket.OPEN &&
            (peers || this.ctx.getTags(socket).includes(BROWSER_TAG) ||
             socket.deserializeAttachment()?.browser === true)) socket.close(4002);
      } catch { /* disconnected or not a browser peer */ }
    }
  }

  #publish(change, auth) {
    if (Array.isArray(change?.Group)) {
      for (const item of change.Group) this.#publish(item, auth);
      return;
    }
    // Discover peers from runtime attachments after hibernation.
    const legacy = [], browser = [];
    for (const socket of this.ctx.getWebSockets()) {
      try {
        const info = socket.deserializeAttachment();
        if (!info || socket.readyState !== WebSocket.OPEN) continue;
        if (info.browser === true) {
          if (info.cursor > 0 || change === "Sessions") browser.push({ socket, info });
        } else if (info.wake !== true) legacy.push({ socket, info });
      } catch { /* disconnected or unrelated peer */ }
    }
    if (legacy.length) {
      const r = this.#readOnly({ ...auth, live: "publish", change, subscribers: legacy.map(p => p.info) });
      if (r.status === 200 && r.data?.length === legacy.length) for (const [i, { socket }] of legacy.entries()) {
        try {
          if (r.data[i] === "Refresh") socket.send("update");
          if (r.data[i] === "Close") socket.close(4001);
        } catch {
          try { socket.close(1011, "resync"); } catch { /* already closed */ }
        }
      }
    }
    if (!browser.length || this.env.RCLV_BROWSER_DELTA!=="1") return;
    const maintenance=this.env.MAINTENANCE || "0";
    if (!["0","owner-only"].includes(maintenance))
      return this.#resetBrowserTransport(browser.map(p=>p.socket));
    // Alarms can publish without a browser request. The live deployment's
    // owner-only mode still fences every payload from an older member socket.
    const r=this.transact({...auth,owner_only:auth.owner_only || maintenance==="owner-only",
      live:"browser-publish",change,subscribers:browser.map(p=>p.info.subscriber)});
    if (r.status!==200 || r.data?.length!==browser.length) {
      this.#resetBrowserTransport(browser.map(p=>p.socket));
      return;
    }
    for (const [i,{socket,info}] of browser.entries()) {
      try {
        const d=r.data[i];
        if (d?.kind==="delta") this.#browserFrame(socket,info,"delta",d.value);
        else if (d?.kind==="reset") socket.close(4002,"scope changed");
        else if (d?.kind==="overflow") socket.close(4003,"view limit");
        else if (d?.kind==="close") socket.close(4001,"session changed");
        else if (d?.kind!=="skip") socket.close(4002);
      } catch {
        // Close only this already-authorized recipient to force an exact
        // catch-up; never describe provider/room information in the reason.
        try { socket.close(1012); } catch { /* already disconnected */ }
      }
    }
  }

  #prunePresence(now) {
    for (const [room, list] of this.presence) {
      const live = list.filter(e => e.expires_ms > now);
      if (live.length) this.presence.set(room, live);
      else this.presence.delete(room);
    }
    for (const [k, ts] of this.presenceLastBroadcast) {
      if (now - ts >= 6000) this.presenceLastBroadcast.delete(k);
    }
  }

  #buildPresenceFrame(room, viewer, now) {
    const list = this.presence.get(room) || [];
    const items = [];
    for (const e of list) {
      if (e.expires_ms <= now || e.id === viewer) continue;
      items.push({
        id: e.id,
        role: e.role,
        display_name: e.display_name,
        handle: e.handle,
        ...(e.agent_type ? { agent_type: e.agent_type } : {}),
        state: e.state,
        ttl_ms: Math.max(1, e.expires_ms - now),
      });
    }
    return { type: "presence", room, items };
  }

  #presenceFrame(room, viewer, now) {
    this.#prunePresence(now);
    return this.#buildPresenceFrame(room, viewer, now);
  }

  #applyPresence(owner_hash, ev, owner_only) {
    if (this.env.RCLV_BROWSER_DELTA !== "1") return;
    const maintenance = this.env.MAINTENANCE || "0";
    if (!["0", "owner-only"].includes(maintenance)) return;
    const now = Date.now();
    this.#prunePresence(now);
    const affected = [];
    if (ev.kind === "set") {
      const dedupKey = `${ev.room_id}\0${ev.actor_id}`;
      const list = this.presence.get(ev.room_id) || [];
      const existing = list.find(e => e.id === ev.actor_id);
      const deduped = (now - (this.presenceLastBroadcast.get(dedupKey) ?? -Infinity)) < 1500;
      const entry = {
        id: ev.actor_id,
        role: ev.role,
        display_name: ev.display_name,
        handle: ev.handle,
        agent_type: ev.agent_type ?? null,
        state: ev.state,
        expires_ms: now + ev.ttl_ms,
        updated_ms: now,
      };
      if (existing) {
        Object.assign(existing, entry);
      } else {
        if (list.length >= 16) {
          let oldestIdx = 0;
          for (let i = 1; i < list.length; ++i) {
            if (list[i].updated_ms < list[oldestIdx].updated_ms) oldestIdx = i;
          }
          list.splice(oldestIdx, 1);
        }
        list.push(entry);
        this.presence.set(ev.room_id, list);
      }
      if (!deduped) {
        this.presenceLastBroadcast.set(dedupKey, now);
        affected.push(ev.room_id);
      }
    } else if (ev.kind === "clear") {
      const rooms = ev.room_id ? [ev.room_id] : Array.from(this.presence.keys());
      for (const room of rooms) {
        this.presenceLastBroadcast.delete(`${room}\0${ev.actor_id}`);
        const list = this.presence.get(room);
        if (!list) continue;
        const next = list.filter(e => e.id !== ev.actor_id);
        if (next.length !== list.length) {
          affected.push(room);
          if (next.length) this.presence.set(room, next);
          else this.presence.delete(room);
        }
      }
    } else if (ev.kind === "clear_room") {
      for (const k of this.presenceLastBroadcast.keys()) {
        if (k.startsWith(`${ev.room_id}\0`)) this.presenceLastBroadcast.delete(k);
      }
      if (this.presence.delete(ev.room_id)) affected.push(ev.room_id);
    } else if (ev.kind === "clear_agents") {
      for (const [room, list] of this.presence) {
        const next = list.filter(e => e.role !== "agent");
        if (next.length !== list.length) {
          affected.push(room);
          if (next.length) this.presence.set(room, next);
          else this.presence.delete(room);
          for (const k of this.presenceLastBroadcast.keys()) {
            if (k.startsWith(`${room}\0`)) this.presenceLastBroadcast.delete(k);
          }
        }
      }
    }
    if (!affected.length) return;
    const effectiveOwnerOnly = !!owner_only || maintenance === "owner-only";
    for (const room of affected) {
      const peers = [];
      for (const socket of this.ctx.getWebSockets(BROWSER_TAG)) {
        try {
          if (socket.readyState !== WebSocket.OPEN) continue;
          const info = socket.deserializeAttachment();
          if (info?.browser === true && info.presence === true && info.cursor > 0 && info.subscriber?.room === room) {
            peers.push({ socket, info });
          }
        } catch { /* disconnected or unrelated socket */ }
      }
      if (!peers.length) continue;
      const acl = this.#readOnly({
        owner_hash,
        owner_only: effectiveOwnerOnly,
        live: "browser-presence-acl",
        room,
        subscribers: peers.map(p => p.info.subscriber),
      });
      if (acl.status !== 200 || !Array.isArray(acl.data) || acl.data.length !== peers.length) continue;
      for (const [i, { socket, info }] of peers.entries()) {
        if (acl.data[i] !== true) continue;
        try {
          socket.send(JSON.stringify(this.#buildPresenceFrame(room, info.subscriber.viewer, now)));
        } catch { /* best-effort ephemeral frame */ }
      }
    }
  }

  #browserFrame(socket,info,type,value) {
    const cursor=info.cursor+1;
    if (!Number.isSafeInteger(cursor) || cursor<1) throw new Error("cursor");
    const body=JSON.stringify({type,cursor,room:info.subscriber.room,value,release:webRelease});
    if (body.length>270336) throw new Error("frame");
    info.cursor=cursor;
    socket.serializeAttachment(info);
    socket.send(body);
  }

  async webSocketMessage(socket,data) {
    try {
      const owner_hash=await this.owner;
      const info=socket.deserializeAttachment();
      if (this.env.RCLV_BROWSER_DELTA!=="1" || info?.browser!==true || typeof data!=="string" ||
          data.length>49152 || encoder.encode(data).length>49152) return socket.close(4000);
      const maintenance=this.env.MAINTENANCE || "0";
      if (!["0","owner-only"].includes(maintenance)) return socket.close(4002);
      const a=JSON.parse(data);
      const scopeKeys=a && typeof a==="object" ? Object.keys(a).sort().join(",") : "";
      if (!a || a.type!=="scope" || !Number.isSafeInteger(a.request) || a.request<1 ||
          !["request,room,type","presence,request,room,type","request,room,type,watch","presence,request,room,type,watch"].includes(scopeKeys) ||
          (a.presence!==undefined && typeof a.presence!=="boolean") ||
          !(a.room===null || (typeof a.room==="string" && BROWSER_ROOM.test(a.room))) ||
          (a.watch!==undefined && (!a.watch || typeof a.watch!=="object" || Array.isArray(a.watch))))
        return socket.close(4000);
      // Nothing awaits between verifying the fresh scoped snapshot,
      // replacing the subscription and queuing its first ordered frame.
      const r=this.transact({owner_hash,owner_only:maintenance==="owner-only",
        live:"browser-scope",subscriber:info.subscriber,room:a.room,
        ...(a.watch!==undefined ? {watch:a.watch} : {})});
      if (r.status!==200) {
        if (r.status===413) return socket.close(4003,"view limit");
        if (r.status===401) return socket.close(4001);
        if (r.status===403 || r.status===404 || r.status===409) return socket.close(4002);
        return socket.close(1012);
      }
      // Re-read the attachment after await: an intervening authorized
      // publish may have advanced this same connection's cursor.
      const latest=socket.deserializeAttachment();
      if (latest?.browser!==true || latest.subscriber?.seal!==info.subscriber.seal) return socket.close(1012);
      latest.subscriber=r.data.subscriber;
      latest.presence=a.presence===true;
      this.#browserFrame(socket,latest,latest.cursor===0 ? "snapshot" : "scope",
        {...r.data.snapshot,request:a.request});
      if (latest.presence && latest.subscriber.room) {
        const initFrame=this.#presenceFrame(latest.subscriber.room,latest.subscriber.viewer,Date.now());
        if (initFrame.items.length) socket.send(JSON.stringify(initFrame));
      }
    } catch {
      try { socket.close(4000); } catch { /* disconnected */ }
    }
  }
  webSocketClose(socket, code) {
    if (code !== 1006 && socket.readyState !== WebSocket.CLOSED) socket.close();
  }
}
