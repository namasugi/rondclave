import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const palette = JSON.parse(readFileSync(new URL("../web/vendor/emoji-18.json", import.meta.url), "utf8"));
const groups = JSON.parse(readFileSync(new URL("../web/vendor/emoji-search-18.json", import.meta.url), "utf8"));
const source = readFileSync(new URL("../web/emoji.js", import.meta.url), "utf8");

function loadCatalog() {
  const sandbox = {
    emojiPalette: palette,
    AbortSignal,
    fetch: async url => {
      assert.equal(url, "/emoji-search-18.v2.json");
      return { ok: true, json: async () => groups };
    },
    window: {},
    localStorage: { getItem: () => null, setItem() {} },
    document: { documentElement: { lang: "ja" }, createElement: () => ({}), createElementNS: () => ({}) },
    matchMedia: () => ({ matches: false }),
  };
  sandbox.globalThis = sandbox;
  // Extract load() & fold() by executing emoji.js in an isolated context and invoking load via a helper.
  const instrumented = source.replace(
    "return { recent, track, open };",
    "return { recent, track, open, load, fold };"
  );
  return vm.runInNewContext(instrumented + "\nwindow.RondclaveEmoji;", sandbox);
}

test("compacted emoji search catalog expands all 3,963 entries with exact labels and valid search ranking", async () => {
  const { load, fold } = loadCatalog();
  const items = await load();
  assert.equal(items.length, 3963);
  const seen = new Set();
  for (const item of items) {
    assert.ok(item.glyph && !seen.has(item.glyph), `duplicate or missing glyph: ${item.glyph}`);
    seen.add(item.glyph);
    assert.equal(typeof item.label, "string");
    assert.ok(item.label.length > 0);
    assert.equal(typeof item.english, "string");
    assert.ok(item.english.length > 0);
    assert.equal(item.names[0], fold(item.glyph));
    assert.equal(item.names[1], fold(item.label));
    assert.equal(item.names[2], fold(item.english));
  }
  const search = q => {
    const text = fold(q.trim());
    const terms = text.split(/\s+/);
    const exactWord = " " + text + " ";
    const r0 = [], r1 = [], r2 = [];
    for (const item of items) {
      if (!terms.every(term => item.text.includes(term))) continue;
      if (item.names[0] === text || item.names[1] === text || item.names[2] === text) r0.push(item);
      else if (item.text.includes(exactWord)) r1.push(item);
      else r2.push(item);
    }
    return r0.concat(r1, r2);
  };
  assert.equal(search("Cat")[0].glyph, "🐈");
  assert.equal(search("ﾛｹｯﾄ")[0].glyph, "🚀");
  assert.ok(search("薄い肌色").some(item => item.glyph === "👍🏻"));
  assert.ok(search("light skin tone handshake").some(item => item.label.includes("握手")));
});
