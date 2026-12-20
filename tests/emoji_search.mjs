import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const paletteJson = readFileSync(new URL("../web/vendor/emoji-18.json", import.meta.url), "utf8");
const groupsJson = readFileSync(new URL("../web/vendor/emoji-search-18.json", import.meta.url), "utf8");
const bindings = readFileSync(new URL("../web/client-bindings.js", import.meta.url), "utf8");
const wasmBytes = readFileSync(new URL("../web/client.wasm", import.meta.url));
const wasmModule = new WebAssembly.Module(wasmBytes);

function loadCatalog() {
  const sandbox = {
    AbortSignal,
    TextDecoder,
    TextEncoder,
    URL,
    WebAssembly,
    atob,
    console,
    crypto,
    performance,
    WeakRef,
    FinalizationRegistry,
    setTimeout,
    clearTimeout,
    queueMicrotask,
    window: {},
    localStorage: { getItem: () => null, setItem() {} },
    document: {
      currentScript: null,
      documentElement: { lang: "ja" },
      createElement: () => ({}),
      createElementNS: () => ({}),
    },
    matchMedia: () => ({ matches: false }),
  };
  sandbox.globalThis = sandbox;
  sandbox.self = sandbox;
  const context = vm.createContext(sandbox);
  const palette = vm.runInContext(
    `(function(paletteJson, groupsJson, assert) {
      const palette = JSON.parse(paletteJson);
      const groups = JSON.parse(groupsJson);
      globalThis.emojiPalette = palette;
      globalThis.fetch = async url => {
        assert.equal(url, "/emoji-search-18.v2.json");
        return { ok: true, json: async () => groups };
      };
      return palette;
    })`,
    context,
  )(paletteJson, groupsJson, assert);
  vm.runInContext(bindings, context, { filename: "web/client-bindings.js" });
  const wasm = vm.runInContext(
    "(module) => { wasm_bindgen.initSync({ module }); return wasm_bindgen; }",
    context,
  )(wasmModule);
  return {
    load: () => wasm.loadEmojiCatalog(palette),
    fold: s => wasm.emojiFold(s),
  };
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
