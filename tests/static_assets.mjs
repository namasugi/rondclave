import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { staticAssetResponse } from "../cloud/static-assets.js";

const raw = readFileSync(new URL("../web/locales/ja.json", import.meta.url));
const br = readFileSync(new URL("../web/br/locale-ja.json.br", import.meta.url));
const manifest = JSON.parse(readFileSync(new URL("../web/br/manifest.json", import.meta.url), "utf8"));
const etag = createHash("sha256").update(raw).digest("hex");
const weak = `W/"${etag}"`, strong = `"${etag}"`, stale = `W/"${"0".repeat(64)}"`;
const url = new URL("https://example.test/locales/ja.json");
const baseHeaders = { "Cache-Control": "no-store" };
const asset = { raw, br, type: "application/json", etag };

const IDENTITY_ENCODINGS = [
  undefined, "", "gzip, deflate", "identity", "br;q=0", "br;q=0.", "br;q=0,br", "BR; Q=0.000",
  "*, br;q=0", "br;q=0, *", "br;q=0.5, identity;q=0.8", "*;q=0.5, identity;q=0.8",
  "br;q=1.2", "br;q=0.1234", "br;q=abc",
];
const BROTLI_ENCODINGS = [
  "BR", "gzip, Br ; q=0.5 , deflate", "*", "gzip, *;q=0.5", "br;q=0.8, identity;q=0.8",
  "br;q=0.001, *;q=0", "br;q=1.", "br;q=1.000", "gzip;q=1, br;q=0.25", "identity;q=0, br;q=0.2",
];
const REJECT_ENCODINGS = ["*;q=0", "identity;q=0, br;q=0"];

const req = (accept, { inm, cf } = {}) => {
  const headers = new Headers();
  if (accept !== undefined) headers.set("Accept-Encoding", accept);
  if (inm !== undefined) headers.set("If-None-Match", inm);
  return cf === undefined ? { headers } : { headers, cf };
};
const serve = (accept, opts, target = asset) => staticAssetResponse(req(accept, opts), url, target, baseHeaders);
const body = async res => Buffer.from(await res.arrayBuffer());

function check(res, { status = 200, encoding = null, cache, tag = weak, vary = "Accept-Encoding", type = "application/json" }) {
  assert.equal(res.status, status);
  assert.equal(res.headers.get("content-type"), type);
  assert.equal(res.headers.get("content-encoding"), encoding);
  assert.equal(res.headers.get("cache-control"), cache);
  assert.equal(res.headers.get("etag"), tag);
  assert.equal(res.headers.get("vary"), vary);
}

async function checkReject(res) {
  check(res, { status: 406, cache: "no-store", tag: null, type: null });
  assert.equal((await body(res)).byteLength, 0);
}

test("Accept-Encoding q negotiation matrix and rejection", async () => {
  assert.equal(etag, manifest["locale-ja.json"]);
  assert.ok(br.byteLength > 0);
  for (const accept of IDENTITY_ENCODINGS) {
    const res = serve(accept);
    check(res, { cache: "private, no-cache" });
    assert.deepEqual(await body(res), raw);
  }
  for (const accept of BROTLI_ENCODINGS) {
    const res = serve(accept);
    check(res, { encoding: "br", cache: "private, no-cache, no-transform" });
    assert.deepEqual(await body(res), br);
  }
  for (const accept of REJECT_ENCODINGS) await checkReject(serve(accept));
});

test("cf.clientAcceptEncoding overrides normalized Accept-Encoding", async () => {
  const empty = serve("br", { cf: { clientAcceptEncoding: "" } });
  check(empty, { cache: "private, no-cache" });
  assert.deepEqual(await body(empty), raw);
  const override = serve("gzip", { cf: { clientAcceptEncoding: "br, gzip" } });
  check(override, { encoding: "br", cache: "private, no-cache, no-transform" });
  assert.deepEqual(await body(override), br);
  await checkReject(serve("br", { cf: { clientAcceptEncoding: "*;q=0" } }));
});

test("If-None-Match handles weak, strong, wildcard, list, and stale tags", async () => {
  for (const [inm, accept, cache] of [
    [weak, "br", "private, no-cache, no-transform"], [weak, undefined, "private, no-cache"],
    [strong, "br", "private, no-cache, no-transform"], ["*", "br", "private, no-cache, no-transform"],
    [`${stale}, ${weak}`, "br", "private, no-cache, no-transform"], [`${stale}, ${strong}`, undefined, "private, no-cache"],
  ]) {
    const res = serve(accept, { inm });
    check(res, { status: 304, cache });
    assert.equal((await body(res)).byteLength, 0);
  }
  for (const [accept, encoding, cache, expected] of [
    ["br", "br", "private, no-cache, no-transform", br],
    [undefined, null, "private, no-cache", raw],
  ]) {
    const res = serve(accept, { inm: stale });
    check(res, { encoding, cache });
    assert.deepEqual(await body(res), expected);
  }
});

test("no-etag br asset and ineligible asset preserve cache policy", async () => {
  const noEtagBr = { raw, br, type: "application/json" };
  for (const [accept, encoding, cache, expected] of [
    ["br", "br", "no-store, no-transform", br], [undefined, null, "no-store", raw],
  ]) {
    const res = serve(accept, {}, noEtagBr);
    check(res, { encoding, cache, tag: null });
    assert.deepEqual(await body(res), expected);
  }
  const plain = { raw, br: null, type: "application/json" };
  for (const accept of ["br", "*;q=0"]) {
    const res = serve(accept, {}, plain);
    check(res, { cache: "no-store", tag: null, vary: null });
    assert.deepEqual(await body(res), raw);
  }
});
