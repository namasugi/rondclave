// Runtime adapters only. The same Rust state machine runs in the local binary.
// No user-supplied SQL, identity, clock, epoch or quota policy enters the host ABI.
import { DurableObject } from "cloudflare:workers";
import module from "./build/rondclave.wasm";
import { ceremony, validOrigin } from "./passkeys.js";
import { callbackPath, callbackResult, handleSSO, labelRequests } from "./oidc.js";
import access from "./build/access.js.txt";
import schema from "../src/schema.sql";
import html from "../web/index.html";
import js from "./build/app.js.txt";
import markdown from "./build/markdown.js.txt";
import media from "./build/media.js.txt";
import theme from "./build/theme.js.txt";
import mediaCss from "../web/media.css";
import css from "../web/style.css";
import manifest from "../web/manifest.webmanifest";
import logo from "../web/logo.svg";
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
const assets = new Map([
  ["/", [html, "text/html; charset=utf-8"]],
  ["/ui", [html, "text/html; charset=utf-8"]],
  ["/setup", [html, "text/html; charset=utf-8"]],
  ["/invite", [html, "text/html; charset=utf-8"]],
  ["/access.js", [access, "text/javascript; charset=utf-8"]],
  ["/style.css", [css, "text/css; charset=utf-8"]],
  ["/app.js", [js, "text/javascript; charset=utf-8"]],
  ["/media.js", [media, "text/javascript; charset=utf-8"]],
  ["/theme.js", [theme, "text/javascript; charset=utf-8"]],
  ["/media.css", [mediaCss, "text/css; charset=utf-8"]],
  ["/markdown.js", [markdown, "text/javascript; charset=utf-8"]],
  ["/manifest.webmanifest", [manifest, "application/manifest+json"]],
  ["/logo.svg", [logo, "image/svg+xml"]],
  ["/favicon.svg", [favicon, "image/svg+xml"]],
  ["/favicon-32.png", [favicon32, "image/png"]],
  ["/apple-touch-icon.png", [appleIcon, "image/png"]],
  ["/icon-192.png", [icon192, "image/png"]],
  ["/icon-512.png", [icon512, "image/png"]],
  ["/icon-maskable.png", [maskableIcon, "image/png"]],
]);

async function boundedJSON(req, op) {
  const max = (op === "chat_send" ? 1792 : op === "chat_set_avatar" ? 192 : 96) * 1024;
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
      return new Response(asset[0], { headers: { ...headers, "Content-Type": asset[1] } });
    }
    // During restore, first close all APIs, then reopen just the owner plane.
    // Unknown maintenance values must never accidentally reopen agent access.
    const maintenance = env.MAINTENANCE || "0";
    if (typeof env.OWNER_SECRET !== "string" || env.OWNER_SECRET.trim().length < 32 ||
        !["0", "owner-only"].includes(maintenance)) return fail(503, "UNAVAILABLE");
    // No public remote MCP or implicit OAuth fallback.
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
      if (maintenance === "owner-only") return fail(503, "UNAVAILABLE");
      if (!/^Bearer [a-f0-9]{64}$/.test(bearer)) return fail(401, "UNAUTHORIZED");
      auth = "agent";
      token = bearer.slice(7);
    } else {
      if (!callback && origin !== url.origin) return fail(403, "FORBIDDEN");
      const cookies = req.headers.get("Cookie") || "";
      session = /(?:^|;\s*)__Host-rondclave=([a-f0-9]{64})(?:;|$)/.exec(cookies)?.[1];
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
      const stub = env.HUB.get(env.HUB.idFromName("main"), { locationHint: env.RONDCLAVE_LOCATION_HINT || "apac-ne" });
      return await stub.fetch("https://hub.internal/", {
        method: "POST", redirect: "manual", body: JSON.stringify({ op, args, auth, token, browser, session: isCeremony || isSSO ? session : undefined }),
      });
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
      // Schema statements are static, contain no embedded semicolons.
      for (const stmt of schema.split(";")) if (stmt.trim()) ctx.storage.sql.exec(stmt);
    });
  }
  transact(input) {
    try {
      const entropy = random();
      return this.storage.transactionSync(() => {
        const reply = this.run({
          ...input, random: entropy, guard: this.guard, now: Math.floor(Date.now() / 1000),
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
    const input = await req.json();
    input.owner_hash = await this.owner;
    const { op, args } = input;
    const started = Date.now();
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
    if (op === "chat_wait" && reply.status === 200) {
      const deadline = started + Math.min(20, args?.timeout_s ?? 20) * 1000;
      const epoch = reply.data.epoch;
      while (reply.status === 200 && !reply.data.messages.length && reply.data.epoch === epoch && Date.now() < deadline) {
        if (this.waiters.size >= 32) return fail(429, "RATE_LIMITED");
        // No await between the snapshot and waiter registration. Always re-authenticate on wake.
        await new Promise(resolve => {
          const wake = () => { clearTimeout(timer); this.waiters.delete(wake); resolve(); };
          const timer = setTimeout(wake, Math.max(1, deadline - Date.now()));
          this.waiters.add(wake);
        });
        reply = this.transact(input);
      }
    } else if (reply.wake) {
      for (const wake of this.waiters) wake();
    }
    if (op === "admin_access" && args?.pending_only === true && reply.status === 200) {
      labelRequests(this.env, reply.data.invites);
    }
    const h = { ...headers };
    if (op === "chat_attachment" && reply.status === 200) {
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
}
