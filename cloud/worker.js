// Runtime adapters only. The same Rust state machine runs in the local binary.
// No user-supplied SQL, identity, clock, epoch or quota policy enters the host ABI.
import { DurableObject } from "cloudflare:workers";
import module from "./build/rondclave.wasm";
import schema from "../src/schema.sql";
import html from "../web/index.html";
import js from "./build/app.js.txt";
import css from "../web/style.css";

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const hex = b => Array.from(new Uint8Array(b), n => n.toString(16).padStart(2, "0")).join("");
const random = () => hex(crypto.getRandomValues(new Uint8Array(32)));
const digest = async s => hex(await crypto.subtle.digest("SHA-256", encoder.encode(s)));
const headers = {
  "Content-Security-Policy": "default-src 'self'; connect-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
  "Cache-Control": "no-store",
  "Referrer-Policy": "no-referrer",
  "X-Content-Type-Options": "nosniff",
};
const isFull = e => String(e?.message || "").includes("SQLITE_FULL");
const fail = (status, code) => Response.json({ error: { code, message: code } }, { status, headers });
const assets = new Map([
  ["/", [html, "text/html"]], ["/ui", [html, "text/html"]],
  ["/style.css", [css, "text/css"]], ["/app.js", [js, "text/javascript"]],
]);

async function boundedJSON(req) {
  const max = 96 * 1024;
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
    const origin = req.headers.get("Origin");
    if (origin && origin !== url.origin) return fail(403, "FORBIDDEN");
    const asset = assets.get(url.pathname);
    if (req.method === "GET" && asset) {
      return new Response(asset[0], { headers: { ...headers, "Content-Type": asset[1] + "; charset=utf-8" } });
    }
    // During restore, first close all APIs, then reopen just the owner plane.
    // Unknown maintenance values must never accidentally reopen agent access.
    const maintenance = env.MAINTENANCE || "0";
    if (typeof env.OWNER_SECRET !== "string" || env.OWNER_SECRET.trim().length < 32 ||
        !["0", "owner-only"].includes(maintenance)) return fail(503, "UNAVAILABLE");
    // No public remote MCP or implicit OAuth fallback.
    if (req.method !== "POST" || !/^\/api\/[a-z_]{1,64}$/.test(url.pathname)) return fail(404, "NOT_FOUND");
    if (req.headers.get("Content-Type")?.split(";")[0] !== "application/json") return fail(400, "INVALID_INPUT");
    const op = url.pathname.slice(5);
    const bearer = req.headers.get("Authorization");
    let auth, token;
    if (bearer !== null) {
      if (maintenance === "owner-only") return fail(503, "UNAVAILABLE");
      if (!/^Bearer [a-f0-9]{64}$/.test(bearer)) return fail(401, "UNAUTHORIZED");
      auth = "agent";
      token = bearer.slice(7);
    } else {
      if (origin !== url.origin) return fail(403, "FORBIDDEN");
      if (op === "login") {
        auth = "login";
        token = req.headers.get("CF-Connecting-IP") || "unknown";
      } else {
        auth = "session";
        token = /(?:^|;\s*)__Host-rondclave=([a-f0-9]{64})(?:;|$)/.exec(req.headers.get("Cookie") || "")?.[1];
        if (!token) return fail(401, "UNAUTHORIZED");
      }
    }
    let args;
    try { args = await boundedJSON(req); }
    catch (e) { return e instanceof RangeError ? fail(413, "TOO_LONG") : fail(400, "INVALID_INPUT"); }
    try {
      const stub = env.HUB.get(env.HUB.idFromName("main"), { locationHint: env.RONDCLAVE_LOCATION_HINT || "apac-ne" });
      return await stub.fetch("https://hub.internal/", {
        method: "POST", body: JSON.stringify({ op, args, auth, token }),
      });
    } catch { return fail(503, "UNAVAILABLE"); }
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
    let reply = this.transact(input);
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
    const h = { ...headers };
    if (op === "login" && reply.status === 200) {
      h["Set-Cookie"] = "__Host-rondclave=" + reply.data.session + "; Path=/; Max-Age=43200; HttpOnly; Secure; SameSite=Strict";
      reply.data = { ok: true };
    } else if (op === "logout" && reply.status === 200) {
      h["Set-Cookie"] = "__Host-rondclave=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Strict";
    }
    return Response.json(reply.data, { status: reply.status, headers: h });
  }
}
