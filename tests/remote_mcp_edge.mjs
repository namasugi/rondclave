import { createHash, createHmac } from "node:crypto";
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { remoteMcp, inboxMcp } from "../cloud/inbox-mcp.js";
import { verifyRemoteMcp } from "../cloud/remote-mcp-auth.js";

const signingKey = "disposable test owner secret, not an account credential";
const entropy = "a".repeat(64);
const expiry = 1_800_000_000;
const ttl = 180 * 86_400;
function ticket(end) {
  const key = createHash("sha256").update(signingKey).digest("hex");
  const input = JSON.stringify(["rondclave/remote-mcp/edge/v1", entropy, end]);
  const signature = createHmac("sha256", key).update(input).digest("hex");
  return "rm1_" + entropy + end.toString(16).padStart(12, "0") + signature;
}
function request(token) {
  return new Request("https://test.example/mcp", {
    method:"POST",
    body:JSON.stringify({jsonrpc:"2.0",id:1,method:"ping"}),
    headers:{
      Authorization:"Bearer "+token,
      Accept:"application/json, text/event-stream",
      "Content-Type":"application/json",
    },
  });
}

test("expiry is checked before parsing or forwarding to Hub", async () => {
  let parses = 0, forwards = 0;
  const route = (token, now) => remoteMcp(
    request(token), {}, req => { ++parses; return req.json(); },
    async () => { ++forwards; return Response.json({jsonrpc:"2.0",id:1,result:{}}); },
    presented => verifyRemoteMcp(presented, signingKey, now),
  );
  const key = ticket(expiry);
  assert.equal((await route(key, expiry - 1)).status, 200);
  assert.deepEqual([parses,forwards], [1,1]);
  assert.equal((await route(key, expiry)).status, 401);
  assert.equal((await route(key, expiry + 1)).status, 401);
  assert.equal((await route(ticket(expiry + ttl + 301), expiry)).status, 401);
  const mutated = key.slice(0,68) + (expiry + 1).toString(16).padStart(12, "0") + key.slice(80);
  assert.equal((await route(mutated, expiry - 1)).status, 401);
  assert.deepEqual([parses,forwards], [1,1]);
  assert.equal((await route(ticket(expiry + ttl + 300), expiry)).status, 200);
  assert.deepEqual([parses,forwards], [2,2]);
  // The old dedicated credential still uses its separate profile/verifier.
  const legacy = "ri1_" + entropy;
  const reply = await inboxMcp(request(legacy), {}, req => req.json(), async input => {
    assert.equal(input.auth, "inbox_mcp");
    assert.equal(input.token, legacy);
    return Response.json({jsonrpc:"2.0",id:1,result:{}});
  });
  assert.equal(reply.status, 200);
});
