// Runtime adapters only. The same Rust state machine runs in the local binary.
// No user-supplied SQL, identity, clock, epoch or quota policy enters the host ABI.
import { DurableObject } from "cloudflare:workers";
import module from "./build/rondclave.wasm";
import { ceremony, validOrigin } from "./passkeys.js";
import { callbackPath, callbackResult, handleSSO, labelRequests } from "./oidc.js";
import { inboxMcp, remoteMcp } from "./inbox-mcp.js";
import { verifyRemoteMcp } from "./remote-mcp-auth.js";
import { MUSE_ABI, MUSE_CLIENT, MUSE_OWNER, MUSE_PROBE, SERVICE_OWNER, SERVICE_CLIENT, isService, museTarget, museWeb } from "./muse-web.js";
import museService from "../web/muse-service.html";
import museServiceStyle from "../web/muse-service.css";
import museServiceScript from "./build/muse-service.js.txt";
import museSetup from "../web/muse-setup.html";
import museStyle from "../web/muse-setup.css";
import museScript from "./build/muse-setup.js.txt";
import { wakeAgents } from "./wake-routes.js";
import access from "./build/access.js.txt";
import schema from "../src/schema.sql";
import inboxSchema from "../src/inbox.sql";
import html from "../web/index.html";
import js from "./build/app.js.txt";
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

const encoder = new TextEncoder();
const decoder = new TextDecoder();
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
const museAssets = new Map([
  ["/connectors/muse/service", [museService,"text/html; charset=utf-8"]],
  ["/connectors/muse/service.css", [museServiceStyle,"text/css; charset=utf-8"]],
  ["/connectors/muse/service.js", [museServiceScript,"text/javascript; charset=utf-8"]],
  ["/connectors/muse/setup", [museSetup,"text/html; charset=utf-8"]],
  ["/connectors/muse/setup.css", [museStyle,"text/css; charset=utf-8"]],
  ["/connectors/muse/setup.js", [museScript,"text/javascript; charset=utf-8"]],
]);
const assets = new Map([
  ["/", [html, "text/html; charset=utf-8"]],
  ["/ui", [html, "text/html; charset=utf-8"]],
  ["/setup", [html, "text/html; charset=utf-8"]],
  ["/invite", [html, "text/html; charset=utf-8"]],
  ["/access.js", [access, "text/javascript; charset=utf-8"]],
  ["/style.css", [css, "text/css; charset=utf-8"]],
  ["/select.css", [selectCss, "text/css; charset=utf-8"]],
  ["/select.js", [selectScript, "text/javascript; charset=utf-8"]],
  ["/surface-motion.js", [surfaceMotion, "text/javascript; charset=utf-8"]],
  ["/app.js", [js, "text/javascript; charset=utf-8"]],
  ["/emoji.js", [emoji, "text/javascript; charset=utf-8"]],
  ["/emoji-search-18.json", [emojiSearch, "application/json; charset=utf-8"]],
  ["/media.js", [media, "text/javascript; charset=utf-8"]],
  ["/theme.js", [theme, "text/javascript; charset=utf-8"]],
  ["/media.css", [mediaCss, "text/css; charset=utf-8"]],
  ["/markdown.js", [markdown, "text/javascript; charset=utf-8"]],
  ["/manifest.webmanifest", [manifest, "application/manifest+json"]],
  ["/logo.svg", [logo, "image/svg+xml"]],
  ["/ink-icons.svg", [inkIcons, "image/svg+xml"]],
  ["/favicon.svg", [favicon, "image/svg+xml"]],
  ["/favicon-32.png", [favicon32, "image/png"]],
  ["/apple-touch-icon.png", [appleIcon, "image/png"]],
  ["/icon-192.png", [icon192, "image/png"]],
  ["/icon-512.png", [icon512, "image/png"]],
  ["/icon-maskable.png", [maskableIcon, "image/png"]],
]);

function browserCookie(req) {
  return /(?:^|;\s*)__Host-rondclave=([a-f0-9]{64})(?:;|$)/.exec(req.headers.get("Cookie") || "")?.[1];
}

function hub(env) {
  return env.HUB.get(env.HUB.idFromName("main"), { locationHint: env.RONDCLAVE_LOCATION_HINT || "apac-ne" });
}

async function boundedJSON(req, op) {
  const max = (op === "chat_send" ? 1792 : op === "chat_upload" ? 1040 : op === "chat_set_avatar" ? 192 : 96) * 1024;
  if (!req.body) throw new Error();
  if (Number(req.headers.get("Content-Length")) > max) throw new RangeError();
  const reader = req.body.getReader();
  let len = 0;
  const body = new Uint8Array(max);
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (len + value.length > max) { await reader.cancel(); throw new RangeError(); }
    body.set(value, len);
    len += value.length;
  }
  return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(body.subarray(0, len)));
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
    if (req.method === "GET" && asset) {
      const h = { ...headers, "Content-Type": asset[1] };
      // Some browsers do not match wss: against an https: 'self' source.
      if (asset[0] === html) h["Content-Security-Policy"] =
        h["Content-Security-Policy"].replace("connect-src 'self'", `connect-src 'self' wss://${url.host}`);
      return new Response(asset[0], { headers: h });
    }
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
    if (url.pathname.startsWith("/connectors/muse/")) {
      const target = museTarget(env);
      const service = url.pathname.startsWith("/connectors/muse/v2/") ||
        url.pathname.startsWith("/connectors/muse/service");
      if (!target || (service && env.RCLV_MUSE_SERVICE !== "1")) return fail(404,"NOT_FOUND");
      if (maintenance !== "0") return fail(503,"UNAVAILABLE");
      const execute = async input => {
        if (isService(input.auth) !== service) return fail(404, "NOT_FOUND");
        const reply = await hub(env).fetch("https://hub.internal/", {
          method:"POST", redirect:"manual",
          body:JSON.stringify({...input, muse_expected:{...target, origin:url.origin}}),
          ...(input.auth === SERVICE_CLIENT && input.op === "wait" ? {signal:req.signal} : {}),
        });
        // An older Hub can see a new Worker for a short period after deploy.
        // No legacy auth fallback, and no internal capability headers leak.
        if (reply.headers.get(MUSE_ABI) !== (service ? "2" : "1")) return fail(503,"UNAVAILABLE");
        const h = new Headers(reply.headers);
        h.delete(MUSE_ABI);
        return new Response(reply.body,{status:reply.status,headers:h});
      };
      const setup = museAssets.get(url.pathname);
      if (setup) {
        if (req.method !== "GET" || url.search || req.body || req.headers.has("Authorization"))
          return fail(400,"INVALID_INPUT");
        const token = browserCookie(req);
        if (!token) return fail(401,"UNAUTHORIZED");
        try {
          const probe = await execute({auth:service?SERVICE_OWNER:MUSE_OWNER, token, op:"shell", args:{}});
          if (probe.status !== 200) return probe;
        } catch { return fail(503,"UNAVAILABLE"); }
        return new Response(setup[0],{headers:{...headers,"Content-Type":setup[1]}});
      }
      return museWeb(req, url, headers, browserCookie, boundedJSON, execute);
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
      if (isCeremony || isSSO) return fail(401, "UNAUTHORIZED");
      if (op === "chat_upload" || op === "chat_cancel_upload") return fail(403, "FORBIDDEN");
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
    try {
      const reply = await hub(env).fetch("https://hub.internal/", {
        signal: op === "inbox_wait" || (auth === "room_agent" && op === "chat_wait") ? req.signal : undefined,
        method: "POST", redirect: "manual", body: JSON.stringify({ op, args, auth, token, browser, session: isCeremony || isSSO ? session : undefined }),
      });
      if (op !== "chat_whoami" || ["agent","room_agent"].includes(auth) || !reply.ok) return reply;
      // Identify the web build actually served at this edge, not the Hub ABI.
      const h = new Headers(reply.headers);
      h.set("X-Rondclave-Release", JSON.stringify(webRelease));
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
  const wasm = new WebAssembly.Instance(module, { rondclave: { query } }).exports;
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
    this.run = bind(ctx.storage.sql);
    ctx.storage.transactionSync(() => {
      // Migrate existing hubs once. Never expose the old permission view
      // between its removal and the rest of this transaction.
      if (!ctx.storage.sql.exec("PRAGMA table_info(room_lifecycle)").toArray().length)
        ctx.storage.sql.exec("DROP VIEW IF EXISTS room_access");
      // Schema statements are static, contain no embedded semicolons.
      for (const ddl of [schema, inboxSchema])
        for (const stmt of ddl.split(";")) if (stmt.trim()) ctx.storage.sql.exec(stmt);
    });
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
    if (this.dispatchAvailable || this.webhookAvailable || Number.isFinite(this.purgeAt)) ctx.blockConcurrencyWhile(async () => {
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
  transact(input) {
    try {
      const entropy = random(), now = Date.now();
      return this.storage.transactionSync(() => {
        const reply = this.run({
          ...input, random: entropy, guard: this.guard, now: Math.floor(now / 1000),
          now_ms: now,
          dispatch_available: this.dispatchAvailable && (input.op !== "admin_inbox" ||
            !this.wakeAgents || this.wakeAgents.includes(input.args?.id)),
          webhook_available: this.webhookAvailable,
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
      const auth = { owner_hash, owner_only: this.env.MAINTENANCE === "owner-only" };
      const result = this.transact({ ...auth, live: "subscribe", token: req.headers.get("X-Browser-Session") });
      if (result.status !== 200) return fail(401, "UNAUTHORIZED");
      const tag = "viewer:" + result.data.viewer;
      if (this.ctx.getWebSockets().length >= 32 || this.ctx.getWebSockets(tag).length >= 6) {
        // Reclaim expired sessions when a new tab needs the slot. Do not
        // disconnect an expired tab just because a private post arrived.
        this.#publish("Sessions", auth);
        if (this.ctx.getWebSockets().length >= 32 || this.ctx.getWebSockets(tag).length >= 6)
          return fail(429, "RATE_LIMITED");
      }
      const [client, server] = Object.values(new WebSocketPair());
      this.ctx.acceptWebSocket(server, [tag]);
      server.serializeAttachment(result.data);
      return new Response(null, { status: 101, webSocket: client });
    }
    const input = await req.json();
    input.owner_hash = owner_hash;
    if (input.auth === "inbox_mcp") input.connector_binding = this.env.RCLV_INBOX_MCP;
    const service = isService(input.auth);
    const muse = service || input.auth === MUSE_OWNER || input.auth === MUSE_CLIENT || input.auth === MUSE_PROBE;
    if (muse) {
      const target = museTarget(this.env), expected = input.muse_expected;
      // Never use the outer scope alone or the Hub's potentially older/wider
      // scope alone. Only the harmless owner shell can load while they differ.
      input.muse_target = target && (!service || this.env.RCLV_MUSE_SERVICE === "1") &&
        expected?.agent === target.agent &&
        expected.room === target.room && expected.origin === this.env.RCLV_ORIGIN &&
        (this.env.MAINTENANCE || "0") === "0" ? target : null;
      delete input.muse_expected;
    }
    const { op, args } = input;
    const started = Date.now();
    const museWait = input.auth === SERVICE_CLIENT && op === "wait";
    const remoteWait = input.auth === "remote_mcp" && args?.method === "tools/call" &&
      args.params?.name === "chat_wait";
    const abortableWait = remoteWait || museWait || op === "inbox_wait" || input.auth === "room_agent";
    if ((remoteWait || museWait) && req.signal.aborted) return fail(499, "DISCONNECTED");
    // An invalid/cross-scope call never enters the wait queue. The Rust
    // transaction still owns authorization, the MCP catalog and response shape.
    const waitData = reply => {
      if (!remoteWait) return reply.data;
      const payload = reply.data?.result?.content?.[0]?.text;
      try { return payload ? JSON.parse(payload) : null; } catch { return null; }
    };
    if (op === "inbox_wait") {
      if (req.signal.aborted) return fail(499, "DISCONNECTED");
      if (this.waiters.size >= 32) return fail(429, "RATE_LIMITED");
      input.wait_deadline_ms = started + (Number.isInteger(args?.timeout_s) &&
        args.timeout_s >= 1 && args.timeout_s <= 20 ? args.timeout_s : 20) * 1000;
    }
    let reply;
    input.origin = this.env.RCLV_ORIGIN;
    input.owner_only = this.env.MAINTENANCE === "owner-only";
    const step = (op, args) => this.transact({ ...input, op, args });
    if (input.auth === "sso") {
      // Parsing exceptions can include configuration secrets. Keep them local.
      try { return await handleSSO(this.env, input, step, headers, random); }
      catch { return op === "callback" ? callbackResult(headers) : fail(503, "UNAVAILABLE"); }
    }
    if (input.auth === "ceremony") {
      const expires = Number(this.env.RCLV_SETUP_EXPIRES);
      input.setup_hash = /^[a-f0-9]{64}$/.test(this.env.RCLV_SETUP_HASH) ? this.env.RCLV_SETUP_HASH : null;
      input.setup_expires = Number.isSafeInteger(expires) && expires > 0 ? expires : 0;
      reply = await ceremony(input, step);
    } else {
      reply = this.transact(input);
    }
    if (reply.commit && reply.change) {
      // The write has committed. A transport failure must never turn it into
      // an ambiguous POST failure. Reconnect and periodic refresh repair gaps.
      try { this.#publish(reply.change, { owner_hash, owner_only: input.owner_only }); }
      catch { /* no privileged fallback broadcast */ }
    }
    const purging = reply.commit && op === "admin_delete_room" && this.purgeEnabled;
    if (purging) this.purgeAt = Math.min(this.purgeAt, Date.now() + 100);
    const uploadAt = op === "chat_upload" && reply.commit && this.purgeEnabled ? reply.data.expires * 1000 : Infinity;
    const uploading = Number.isFinite(uploadAt) && uploadAt < this.purgeAt;
    if (uploading) this.purgeAt = uploadAt;
    if (reply.commit && (purging || uploading || this.recheckAlarm ||
        (this.dispatchAvailable && (reply.wake || op === "inbox_claim" || op === "inbox_wait" ||
         (input.auth === "inbox_mcp" && args.params?.name === "inbox_claim") ||
         ((input.auth === MUSE_CLIENT || input.auth === SERVICE_CLIENT) && op === "pull"))) ||
        (this.webhookAvailable && reply.wake))) {
      // Do not await between the SQL snapshot and waiter registration.
      this.ctx.waitUntil(this.#arm(owner_hash));
    }
    if (reply.wake) for (const wake of this.waiters) wake();
    if ((op === "chat_wait" || op === "inbox_wait" || museWait || remoteWait) && reply.status === 200) {
      const timeArgs = remoteWait ? args?.params?.arguments : args;
      const end = input.wait_deadline_ms ?? (started + Math.min(20, timeArgs?.timeout_s ?? 20) * 1000);
      const epoch = waitData(reply)?.epoch;
      while (reply.status === 200) {
        const data = waitData(reply);
        if (!data || (op === "inbox_wait" ? data.status !== "waiting" :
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
        if (reply.wake) for (const wake of this.waiters) wake();
        if (op === "inbox_wait" && this.dispatchAvailable && reply.commit)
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
    if (op === "admin_access" && args?.pending_only === true && reply.status === 200) {
      labelRequests(this.env, reply.data.invites);
    }
    const h = { ...headers };
    if (muse) h[MUSE_ABI] = service ? "2" : "1";
    if ((op === "chat_attachment" || (input.auth === SERVICE_CLIENT && op === "attachment")) && reply.status === 200) {
      h["Content-Disposition"] = 'attachment; filename="attachment.json"';
    }
    if (input.auth === "ceremony" && op === "finish" && reply.status === 200 && reply.data.session) {
      h["Set-Cookie"] = "__Host-rondclave=" + reply.data.session + "; Path=/; Max-Age=43200; HttpOnly; Secure; SameSite=Strict";
      delete reply.data.session;
    } else if (input.auth === "ceremony" && op === "finish" && reply.status === 200 &&
               reply.data.status === "pending" && reply.data.method === "sso") {
      h["Set-Cookie"] = "__Host-rondclave-sso=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax";
    } else if (op === "logout" && reply.status === 200) {
      h["Set-Cookie"] = "__Host-rondclave=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Strict";
    }
    return Response.json(reply.data, { status: reply.status, headers: h });
  }

  #dispatch(owner_hash, dispatch, args = {}) {
    // A removed route may still have queued work. Exclude it before
    // reserving a slot, not after selecting the earliest batch.
    const reply = this.transact({ owner_hash, dispatch, args: { ...args, wake_agents: this.wakeAgents } });
    if (!reply.commit) throw new Error("Inbox alarm transaction failed");
    if (reply.wake) for (const wake of this.waiters) wake();
    if (reply.change) this.#publish(reply.change, { owner_hash, owner_only: false });
    return reply.data;
  }

  async #arm(owner_hash) {
    // A failed reservation is safe to retry, unlike an ambiguous delivery.
    // Re-read SQL each time: a concurrent stop, claim or new post can change it.
    for (let attempt = 0; ; attempt++) {
      let due;
      try {
        const inboxAt = this.dispatchAvailable ? this.#dispatch(owner_hash, "schedule") : null;
        const webhookAt = this.webhookAvailable ? this.#dispatch(owner_hash, "webhook_schedule") : null;
        due = Math.min(this.purgeAt, inboxAt ?? Infinity, webhookAt ?? Infinity);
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
    if (!this.dispatchAvailable && !this.webhookAvailable && !Number.isFinite(this.purgeAt)) return;
    const owner_hash = await this.owner;
    if (this.purgeAt <= Date.now()) {
      try { this.purgeAt = this.#dispatch(owner_hash, "purge") ?? Infinity; }
      catch { this.purgeAt = Date.now() + 60_000; }
    }
    // Bound work per alarm and re-arm from SQL. No external URL or user data
    // is accepted by this transport. An ambiguous delivery is left pullable.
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
    for (let i = 0; this.webhookAvailable && i < 8; ++i) {
      const ready = this.#dispatch(owner_hash, "webhook_take");
      if (!ready) break;
      if (ready.skipped) continue;
      const delivered = await this.#webhookReply(ready.envelope);
      this.#dispatch(owner_hash, "webhook_settle", {
        attempt_id: ready.attempt_id, event_id: ready.event_id, retry: delivered.code === 429,
      });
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
      const proof = probing && code === 204 ? result.headers.get("X-Rclv-Probe-Proof") : null;
      await result.body?.cancel();
      return {code,proof: /^[a-f0-9]{64}$/.test(proof || "") ? proof : null};
    } catch {
      // An ambiguous attempt is never blind-retried. All messages remain pullable.
      return {code:502};
    }
  }

  #publish(change, auth) {
    // Discover peers from the runtime after hibernation, not a constructor Map.
    const peers = [];
    for (const socket of this.ctx.getWebSockets()) {
      try {
        const subscriber = socket.deserializeAttachment();
        if (subscriber && socket.readyState === WebSocket.OPEN) peers.push({ socket, subscriber });
      } catch { /* skip a disconnected peer */ }
    }
    if (!peers.length) return;
    const reply = this.transact({
      ...auth, live: "publish", change, subscribers: peers.map(peer => peer.subscriber),
    });
    if (reply.status !== 200 || reply.data.length !== peers.length) return;
    for (const [i, { socket }] of peers.entries()) {
      try {
        if (reply.data[i] === "Refresh") socket.send("update");
        if (reply.data[i] === "Close") socket.close(4001);
      } catch { /* races with disconnect must not affect the other listeners */ }
    }
  }

  // This is a one-way invalidation channel. Settle Close frames explicitly
  // for the hibernation API without echoing client-provided data.
  webSocketMessage(socket) { socket.close(4000); }
  webSocketClose(socket, code) {
    if (code !== 1006 && socket.readyState !== WebSocket.CLOSED) socket.close();
  }
}
