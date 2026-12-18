// A single, opt-in route for one Muse identity, not a public webhook.
import { DurableObject, WorkerEntrypoint } from "cloudflare:workers";

const hex = /^[a-f0-9]{64}$/;
const reply = status => new Response(null, { status, headers: { "Cache-Control": "no-store" } });

function pilotWindow(env) {
  const now = Math.floor(Date.now()/1000), end = Number(env.MUSE_PILOT_EXPIRES);
  return env.MUSE_PILOT_ONLY === "1" && /^muse-pilot-[a-z0-9-]{1,32}$/u.test(env.MUSE_AGENT||"") &&
    hex.test(env.MUSE_PILOT_CHANNEL || "") && Number.isSafeInteger(end) && end>now && end-now<=600;
}

async function relayKey(req, env) {
  const key = /^Bearer ([a-f0-9]{64})$/u.exec(req.headers.get("Authorization") || "")?.[1];
  if (!key || !hex.test(env.MUSE_RELAY_SHA256 || "")) return false;
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(key));
  const expected = Uint8Array.from(env.MUSE_RELAY_SHA256.match(/../g), v => parseInt(v,16));
  return crypto.subtle.timingSafeEqual(digest,expected);
}

function listen(env) {
  return bridge(env)?.fetch("https://relay.internal/listen", {headers:{Upgrade:"websocket"}}) ?? reply(503);
}

function bridge(env) {
  if (env.MUSE_PILOT_ONLY === "1" && !pilotWindow(env)) return null;
  if (!env.MUSE_BRIDGE || !/^[a-z0-9_-]{1,48}$/.test(env.MUSE_AGENT || "") ||
      !hex.test(env.MUSE_RELAY_SHA256 || "")) return null;
  try {
    const origin = new URL(env.MUSE_ORIGIN);
    if (origin.protocol !== "https:" || origin.origin !== env.MUSE_ORIGIN) return null;
  } catch { return null; }
  // Changing the destination or key fences previously authorized sockets.
  const identity = [env.MUSE_ORIGIN, env.MUSE_AGENT, env.MUSE_RELAY_SHA256];
  if (env.MUSE_PILOT_ONLY === "1") identity.push("pilot", env.MUSE_PILOT_CHANNEL, env.MUSE_PILOT_EXPIRES);
  return env.MUSE_BRIDGE.getByName(identity.join("|"));
}

export default {
  async fetch(req, env) {
    if (env.MUSE_PILOT_ONLY === "1") return reply(404); // No relay public route.
    const url = new URL(req.url);
    if (req.method !== "GET" || url.protocol !== "https:" || url.origin !== env.MUSE_ORIGIN ||
        url.href !== env.MUSE_ORIGIN + "/listen" ||
        req.headers.get("Upgrade")?.toLowerCase() !== "websocket" ||
        req.headers.has("Origin") || req.headers.has("Cookie")) return reply(404);
    if (!await relayKey(req,env)) return reply(401);
    return listen(env);
  },
};

// Only a Service Binding naming this entrypoint can enqueue.
export class MuseWake extends WorkerEntrypoint {
  async fetch(req) {
    if (this.env.MUSE_PILOT_ONLY === "1") return reply(404);
    if (req.method !== "POST" || req.url !== "https://inbox.internal/wake" ||
        req.headers.has("Cookie") || req.headers.has("Authorization") ||
        req.headers.get("Content-Type") !== "application/json") return reply(400);
    const event = await req.json().catch(() => null);
    if (!event || Object.keys(event).sort().join(",") !== "agent_id,batch_id,channel_id,type" ||
        event.type !== "inbox.ready" || event.agent_id !== this.env.MUSE_AGENT ||
        ![event.batch_id, event.channel_id].every(id => typeof id === "string" && hex.test(id))) {
      return reply(400);
    }
    const queue = bridge(this.env);
    if (!queue) return reply(429);
    return reply(await queue.enqueue(event.batch_id, event.channel_id));
  }
}

// Deploy this entrypoint on a separate pilot relay, never on the existing Dots
// router or Muse V2 registration Worker. The opaque references are not proof
// of access: the paired pilot client must claim the exact batch with mg1_.
export class MusePilotWake extends WorkerEntrypoint {
  async fetch(req) {
    const env = this.env;
    if (!pilotWindow(env)) return reply(404);
    if (req.url === "https://pilot.internal/listen") {
      if (req.method!=="GET" || req.body || req.headers.get("Upgrade")?.toLowerCase()!=="websocket" ||
          ["Origin","Cookie","Sec-WebSocket-Protocol","Content-Encoding"].some(h=>req.headers.has(h)))
        return reply(404);
      if (!await relayKey(req,env)) return reply(401);
      return listen(env);
    }
    if (req.method !== "POST" || req.url !== "https://pilot.internal/wake" ||
        ["Authorization","Cookie","Content-Encoding"].some(h=>req.headers.has(h)) ||
        req.headers.get("Content-Type") !== "application/json" ||
        !req.body || Number(req.headers.get("Content-Length")) > 512) return reply(400);
    let data;
    try {
      const r=req.body.getReader(), bytes=new Uint8Array(512);
      let size=0;
      for (;;) {
        const {done,value}=await r.read();
        if (done) break;
        if (size+value.length>bytes.length) { await r.cancel(); return reply(400); }
        bytes.set(value,size); size+=value.length;
      }
      data=JSON.parse(new TextDecoder("utf-8",{fatal:true}).decode(bytes.subarray(0,size)));
    } catch { return reply(400); }
    if (!data || Object.keys(data).sort().join(",") !== "agent_id,batch_id,channel_id,type" ||
        data.type !== "inbox.ready" || data.agent_id !== env.MUSE_AGENT || data.channel_id !== env.MUSE_PILOT_CHANNEL ||
        ![data.batch_id,data.channel_id].every(id=>typeof id==="string" && hex.test(id)))
      return reply(400);
    const q=bridge(env);
    return q ? reply(await q.enqueue(data.batch_id,data.channel_id)) : reply(429);
  }
}

export class MuseBridge extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.sql.exec("CREATE TABLE IF NOT EXISTS pending (batch TEXT PRIMARY KEY, channel TEXT NOT NULL, at_ms INTEGER NOT NULL)");
  }

  // Only references are buffered. A relay ACK is not a Hub inbox_finish.
  prune() {
    this.sql.exec("DELETE FROM pending WHERE at_ms<=?", Date.now() - 24 * 60 * 60 * 1000);
  }

  emit(socket, batch, channel) {
    if (socket.readyState !== WebSocket.OPEN ||
        (this.env.MUSE_PILOT_ONLY === "1" &&
          (!pilotWindow(this.env) || channel !== this.env.MUSE_PILOT_CHANNEL))) return;
    socket.send(JSON.stringify({ type: "inbox.ready", agent_id: this.env.MUSE_AGENT,
                                 batch_id: batch, channel_id: channel }));
  }

  enqueue(batch, channel) {
    this.prune();
    const existing = this.sql.exec("SELECT channel FROM pending WHERE batch=?", batch).toArray()[0];
    if (existing) return existing.channel === channel ? 204 : 400;
    if (this.sql.exec("SELECT count(*) AS n FROM pending").one().n >= 128) return 429;
    this.sql.exec("INSERT INTO pending VALUES(?,?,?)", batch, channel, Date.now());
    for (const socket of this.ctx.getWebSockets()) this.emit(socket, batch, channel);
    return 204;
  }

  fetch(req) {
    if (req.url !== "https://relay.internal/listen" || req.headers.get("Upgrade") !== "websocket")
      return reply(404);
    for (const old of this.ctx.getWebSockets()) old.close(1000, "reconnected");
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server);
    this.prune();
    for (const { batch, channel } of this.sql.exec("SELECT batch,channel FROM pending ORDER BY rowid"))
      this.emit(server, batch, channel);
    return new Response(null, { status: 101, webSocket: client });
  }

  webSocketMessage(socket, data) {
    if (this.env.MUSE_PILOT_ONLY === "1" && !pilotWindow(this.env))
      return socket.close(1008, "expired pilot");
    if (typeof data !== "string" || !hex.test(data)) return socket.close(1008, "invalid receipt");
    if (socket.readyState === WebSocket.OPEN) this.sql.exec("DELETE FROM pending WHERE batch=?", data);
  }

  webSocketClose(socket, code) { if (code !== 1006) socket.close(1000); }
  webSocketError(socket) { socket.close(1011); }
}
