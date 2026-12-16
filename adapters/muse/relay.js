// A single, opt-in route for one Muse identity, not a public webhook.
import { DurableObject, WorkerEntrypoint } from "cloudflare:workers";

const hex = /^[a-f0-9]{64}$/;
const reply = status => new Response(null, { status, headers: { "Cache-Control": "no-store" } });

function bridge(env) {
  if (!env.MUSE_BRIDGE || !/^[a-z0-9_-]{1,48}$/.test(env.MUSE_AGENT || "") ||
      !hex.test(env.MUSE_RELAY_SHA256 || "")) return null;
  try {
    const origin = new URL(env.MUSE_ORIGIN);
    if (origin.protocol !== "https:" || origin.origin !== env.MUSE_ORIGIN) return null;
  } catch { return null; }
  // Changing the destination or key fences previously authorized sockets.
  return env.MUSE_BRIDGE.getByName([env.MUSE_ORIGIN, env.MUSE_AGENT, env.MUSE_RELAY_SHA256].join("|"));
}

export default {
  async fetch(req, env) {
    const url = new URL(req.url);
    if (req.method !== "GET" || url.protocol !== "https:" || url.origin !== env.MUSE_ORIGIN ||
        url.href !== env.MUSE_ORIGIN + "/listen" ||
        req.headers.get("Upgrade")?.toLowerCase() !== "websocket" ||
        req.headers.has("Origin") || req.headers.has("Cookie")) return reply(404);
    const key = /^Bearer ([a-f0-9]{64})$/.exec(req.headers.get("Authorization") || "")?.[1];
    if (!key || !hex.test(env.MUSE_RELAY_SHA256 || "")) return reply(401);
    const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(key));
    const expected = Uint8Array.from(env.MUSE_RELAY_SHA256.match(/../g), v => parseInt(v, 16));
    if (!crypto.subtle.timingSafeEqual(digest, expected)) return reply(401);
    return bridge(env)?.fetch("https://relay.internal/listen", {
      headers: { Upgrade: "websocket" },
    }) ?? reply(503);
  },
};

// Only a Service Binding naming this entrypoint can enqueue.
export class MuseWake extends WorkerEntrypoint {
  async fetch(req) {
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
    if (socket.readyState !== WebSocket.OPEN) return;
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
    if (typeof data !== "string" || !hex.test(data)) return socket.close(1008, "invalid receipt");
    if (socket.readyState === WebSocket.OPEN) this.sql.exec("DELETE FROM pending WHERE batch=?", data);
  }

  webSocketClose(socket, code) { if (code !== 1006) socket.close(1000); }
  webSocketError(socket) { socket.close(1011); }
}
