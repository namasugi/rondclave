// All traffic is intercepted. No live Site, Hub or credentials.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, createHmac, randomBytes } from "node:crypto";
import { copyFileSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { routeWake } from "../cloud/wake/relay.js";
import { wakeAgents } from "../cloud/wake-routes.js";

const internal = "https://inbox.internal/wake";
const hint = { type: "inbox.ready", agent_id: "ada", channel_id: "a".repeat(64), batch_id: "b".repeat(64) };
const site = { agent_id: "ada", origin: "https://test-one.example.chatgpt.site", token: "mock-access" };
const env = {
  DOTS_AGENT: "ada",
  DOTS_SITE_ACCESS: JSON.stringify(site),
  DOTS_SIGNING_KEY: randomBytes(32).toString("base64"),
};
function req(body = hint, headers = {}, url = internal) {
  return new Request(url, {
    method: "POST", headers: { "Content-Type": "application/json", ...headers },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

test("one immutable Site, fixed signed event, stable digest but no permanent batch suppression", async t => {
  const requests = [];
  t.mock.method(globalThis, "fetch", async (url, init) => {
    requests.push({ url, ...init });
    return new Response(null, { status: 204 });
  });
  const clock = t.mock.method(Date, "now", () => 1700000000000);
  for (const next of [hint, hint, { ...hint, channel_id: "c".repeat(64) }, { ...hint, batch_id: "d".repeat(64) }]) {
    assert.equal((await routeWake(req(next, { "x-other": "never-forward" }), env)).status, 204);
    clock.mock.mockImplementation(() => 1700000120000);
  }
  assert.equal(requests.length, 4);
  assert.equal(requests[0].body, requests[1].body);
  assert.notEqual(requests[0].body, requests[2].body);
  assert.notEqual(requests[0].body, requests[3].body);
  const event_id = createHash("sha256").update(JSON.stringify([
    "rondclave.inbox.v1", hint.agent_id, hint.channel_id, hint.batch_id,
  ])).digest("hex");
  for (const [i, { url, method, headers, body, redirect, signal }] of requests.slice(0, 2).entries()) {
    assert.equal(url, site.origin + "/api/wake");
    assert.equal(method, "POST");
    assert.equal(redirect, "manual");
    assert.ok(signal instanceof AbortSignal);
    assert.deepEqual(JSON.parse(body), { type: "inbox.ready", event_id });
    const timestamp = i ? "1700000120" : "1700000000";
    const signature = createHmac("sha256", Buffer.from(env.DOTS_SIGNING_KEY, "base64"))
      .update(timestamp + "." + body).digest("hex");
    assert.deepEqual(headers, {
      "Content-Type": "application/json", "OAI-Sites-Authorization": "Bearer mock-access",
      "x-rclv-timestamp": timestamp, "x-rclv-signature": "v1=" + signature,
    });
  }
});

test("unrouted, ambiguous, malformed, and authenticated hints never leave", async t => {
  const network = t.mock.method(globalThis, "fetch", () => { throw new Error(); });
  for (const bad of [new Request(internal), req(hint, {}, internal + "?room=a"),
      req(hint, { "Content-Type": "text/plain" }), req(hint, { Cookie: "a=b" }),
      req(hint, { Authorization: "Bearer fake" }), req(hint, { "OAI-Sites-Authorization": "Bearer fake" }),
      req("bad json"), req("null"), req(" ".repeat(512) + JSON.stringify(hint)),
      ...[{ agent_id: "boss" }, { agent_id: "a".repeat(49) }, { type: "message" },
        { channel_id: "not-a-channel" }, { batch_id: [] }, { text: "extra" },
        { room: "private" }, { url: "https://example.org" }].map(change => req({ ...hint, ...change }))]) {
    const result = await routeWake(bad, env);
    assert.equal(result.status, 400);
  }
  for (const config of [{}, { ...env, MUSE_AGENT: "ada" }, { ...env, DOTS_AGENT: "not-ada" }]) {
    assert.equal((await routeWake(req(), config)).status, 403);
  }
  assert.equal(network.mock.callCount(), 0);
});

test("bad origin, credential pin or signing key fails closed", async t => {
  const network = t.mock.method(globalThis, "fetch", () => { throw new Error(); });
  for (const origin of [site.origin + "/", site.origin + ".invalid", site.origin + ":443", site.origin + "?q",
      "https://a.chatgpt.site", "https://a.b.c.chatgpt.site", "http://a.b.chatgpt.site",
      "https://a@a.b.chatgpt.site", "https://a.b.chatgpt.site/other", "https://a.b.chatgpt.site#x"]) {
    const bad = JSON.stringify({ ...site, origin });
    assert.equal((await routeWake(req(), { ...env, DOTS_SITE_ACCESS: bad })).status, 502);
  }
  for (const invalid of [{ DOTS_SIGNING_KEY: "" }, { DOTS_SIGNING_KEY: "AA==" },
      { DOTS_SIGNING_KEY: env.DOTS_SIGNING_KEY + "\n" }, { DOTS_SITE_ACCESS: undefined },
      { DOTS_SITE_ACCESS: JSON.stringify({ ...site, agent_id: "other" }) },
      { DOTS_SITE_ACCESS: JSON.stringify({ ...site, token: "bad\ntoken" }) }]) {
    assert.equal((await routeWake(req(), { ...env, ...invalid })).status, 502);
  }
  assert.equal(network.mock.callCount(), 0);
});

test("only explicit Site refusal becomes a retry, never a redirect or an ambiguous outcome", async t => {
  let upstream;
  const network = t.mock.method(globalThis, "fetch", () => {
    if (!upstream) throw new Error("network loss");
    return upstream;
  });
  for (const [status, marker, expected] of [[429, "0", 429], [429, "1", 502], [429, "", 502],
      [301, "0", 502], [307, "", 502], [401, "", 502], [500, "0", 502], [200, "", 502], [0, "", 502]]) {
    upstream = status && new Response("private", {
      status, headers: { "x-rclv-accepted": marker, Location: "https://example.org" },
    });
    const result = await routeWake(req(), env);
    assert.equal(result.status, expected);
    assert.equal(result.body, null);
    assert.deepEqual([...result.headers], []);
  }
  assert.equal(network.mock.callCount(), 9);
});

test("Muse uses the private binding only, with the original four fields", async t => {
  const network = t.mock.method(globalThis, "fetch", () => { throw new Error(); });
  const calls = [];
  const incoming = { ...hint, agent_id: "muse" };
  for (const [status, expected] of [[204, 204], [429, 429], [400, 502], [503, 502], [0, 502]]) {
    const out = await routeWake(req(incoming, { "x-other": "ignore" }), {
      ...env, MUSE_AGENT: "muse", MUSE_WAKE: { fetch: (url, init) => {
        calls.push({ url, ...init });
        if (!status) throw new Error();
        return new Response(null, { status });
      } },
    });
    assert.equal(out.status, expected);
  }
  assert.equal(calls.length, 5);
  for (const call of calls) {
    assert.equal(call.url, internal);
    assert.equal(call.method, "POST");
    assert.equal(call.redirect, "manual");
    assert.deepEqual(call.headers, { "Content-Type": "application/json" });
    assert.deepEqual(JSON.parse(call.body), incoming);
  }
  assert.equal((await routeWake(req(incoming), { ...env, MUSE_AGENT: "muse" })).status, 502);
  assert.equal(network.mock.callCount(), 0);
});

test("local installer is opt-in, preserves Hub settings, and does not overwrite configs", t => {
  const cwd = mkdtempSync(join(tmpdir(), "wake-config-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  for (const filename of ["wrangler.jsonc", "wrangler.wake.jsonc"]) copyFileSync(filename, join(cwd, filename));
  const load = filename => JSON.parse(readFileSync(join(cwd, filename), "utf8"));
  const run = (...args) => spawnSync(process.execPath, [resolve("scripts/prepare-wake.mjs"), ...args], { cwd });
  for (const args of [[], ["--dots", "boss"], ["--dots", "x", "--muse", "x"], ["--dots", "a/b"]]) {
    assert.notEqual(run(...args).status, 0);
  }
  assert.equal(run("--dots", "a", "--muse", "b").status, 0);
  assert.notEqual(run("--dots", "changed").status, 0);
  const relay = load("wrangler.local.wake.jsonc"), hub = load("wrangler.local.hub.jsonc");
  assert.equal(relay.workers_dev, false);
  assert.equal(relay.preview_urls, false);
  assert.deepEqual(relay.vars, { DOTS_AGENT: "a", MUSE_AGENT: "b" });
  assert.deepEqual(relay.services, [{ binding: "MUSE_WAKE", service: "rondclave-muse", entrypoint: "MuseWake" }]);
  const base = load("wrangler.jsonc");
  assert.deepEqual(hub, { ...base, vars: { ...base.vars, INBOX_WAKE_AGENTS: ["a", "b"] }, services: [
    { binding: "INBOX_WAKE", service: relay.name, entrypoint: "InboxWake" },
  ] });
  if (process.platform !== "win32") assert.equal(statSync(join(cwd, "wrangler.local.hub.jsonc")).mode & 0o777, 0o600);
});

test("only the configured agent can be notified; malformed lists deny every route", t => {
  assert.equal(wakeAgents(undefined), undefined); // Legacy custom service bindings.
  for (const malformed of [null, 1, "a", {}, ["a", "boss"], ["a", "a"], ["a", null], ["a", "b/"]])
    assert.deepEqual(wakeAgents(malformed), []);
  for (const name of ["dots", "muse"]) {
    const cwd = mkdtempSync(join(tmpdir(), "wake-single-"));
    t.after(() => rmSync(cwd, { recursive: true, force: true }));
    for (const path of ["wrangler.jsonc", "wrangler.wake.jsonc"]) copyFileSync(path, join(cwd, path));
    const result = spawnSync(process.execPath, [resolve("scripts/prepare-wake.mjs"), "--" + name, "ada"], { cwd });
    assert.equal(result.status, 0);
    const config = type => JSON.parse(readFileSync(join(cwd, "wrangler.local." + type + ".jsonc"), "utf8"));
    assert.deepEqual(wakeAgents(config("hub").vars.INBOX_WAKE_AGENTS), ["ada"]);
    assert.deepEqual(config("wake").vars, { [name.toUpperCase() + "_AGENT"]: "ada" });
    assert.equal(Boolean(config("wake").services), name === "muse");
  }
});
