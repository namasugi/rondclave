import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { readFileSync } from 'node:fs';

const bindingsUrl = new URL('../../web/client-bindings.js', import.meta.url);
const bindings = readFileSync(bindingsUrl, 'utf8');
const wasmBytes = readFileSync(new URL('../../web/client.wasm', import.meta.url));
const wasmModule = new WebAssembly.Module(wasmBytes);

function createHarness({ onWhoami, onBrowserSync } = {}) {
  let now = 1_700_000_000_000;
  let nextId = 1;
  const timers = new Map();
  let ended = 0;

  const state = {
    me: { id: 'owner' },
    sessionVersion: 1,
    deltaExpiry: null,
    deltaExpiryDeadline: 0,
  };

  const sandbox = {
    console,
    WebAssembly,
    TextDecoder,
    TextEncoder,
    atob,
    Uint8Array,
    Date: { now: () => now },
    Math,
    Number,
    setTimeout(fn, ms) {
      const id = nextId++;
      timers.set(id, { fn, ms });
      return id;
    },
    clearTimeout(id) {
      timers.delete(id);
    },
  };
  sandbox.globalThis = sandbox;
  sandbox.self = sandbox;
  sandbox.window = sandbox;

  const context = vm.createContext(sandbox);
  vm.runInContext(bindings, context, { filename: 'web/client-bindings.js' });
  const wb = vm.runInContext(
    '(module) => { wasm_bindgen.initSync({ module }); return wasm_bindgen; }',
    context,
  )(wasmModule);

  const appBindings = {
    viewer: () => ({ id: 'owner', role: 'owner', generation: 1 }),
    t: key => key,
    endSession: () => { ended++; },
    api: async path => {
      if (path === 'chat_whoami') {
        if (onWhoami) return onWhoami();
        const err = new Error('expired');
        err.status = 401;
        throw err;
      }
      if (path === 'browser_sync') {
        return onBrowserSync ? onBrowserSync() : { session_ttl_s: 7776000 };
      }
      return {};
    },
    Date: sandbox.Date,
    Math,
    Number,
    setTimeout: sandbox.setTimeout,
    clearTimeout: sandbox.clearTimeout,
  };
  for (const key of ['me', 'sessionVersion', 'deltaExpiry', 'deltaExpiryDeadline']) {
    Object.defineProperty(appBindings, key, {
      enumerable: true,
      configurable: true,
      get: () => state[key],
      set: value => { state[key] = value; },
    });
  }
  wb.bindApp(appBindings);

  return {
    sandbox: wb,
    state,
    timers,
    get ended() { return ended; },
    advance(ms) { now += ms; },
  };
}

test('scheduleSessionExpiry chunks 90-day TTL at <= 2147483647ms without immediate logout', async () => {
  const h = createHarness();
  h.sandbox.scheduleSessionExpiry(90 * 86400);
  assert.equal(h.ended, 0);
  assert.equal(h.timers.size, 1);

  const chunks = [];
  while (h.timers.size) {
    assert.equal(h.timers.size, 1);
    const [id, entry] = [...h.timers.entries()][0];
    assert.ok(entry.ms > 0 && entry.ms <= 2147483647, `chunk out of 32-bit range: ${entry.ms}`);
    chunks.push(entry.ms);
    h.timers.delete(id);
    h.advance(entry.ms);
    entry.fn();
  }
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(chunks.length >= 4, `expected 4 chunks for 90d, got ${chunks.length}`);
  assert.equal(chunks.reduce((a, b) => a + b, 0), 90 * 86400 * 1000);
  assert.equal(h.ended, 1);
});

test('deadline expiry confirms session via chat_whoami and re-arms if refreshed elsewhere', async () => {
  const h = createHarness({
    onWhoami: () => ({ id: 'owner' }),
    onBrowserSync: () => ({ session_ttl_s: 7776000 }),
  });
  h.sandbox.scheduleSessionExpiry(60);
  const [id, entry] = [...h.timers.entries()][0];
  h.timers.delete(id);
  h.advance(60_000);
  entry.fn();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(h.ended, 0);
  assert.equal(h.timers.size, 1);
});

test('deadline expiry re-arms 60s retry on transient non-401 failure', async () => {
  const h = createHarness({
    onWhoami: () => {
      const err = new Error('offline');
      err.status = 503;
      throw err;
    },
  });
  h.sandbox.scheduleSessionExpiry(60);
  const [id, entry] = [...h.timers.entries()][0];
  h.timers.delete(id);
  h.advance(60_000);
  entry.fn();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(h.ended, 0);
  assert.equal(h.timers.size, 1);
  assert.equal([...h.timers.values()][0].ms, 60_000);
});

test('clearSessionExpiry cancels pending timeout and out-of-range TTLs are ignored', () => {
  const h = createHarness();
  h.sandbox.scheduleSessionExpiry(0);
  h.sandbox.scheduleSessionExpiry(-5);
  h.sandbox.scheduleSessionExpiry(90 * 86400 + 3601);
  assert.equal(h.timers.size, 0);

  h.sandbox.storeDeltaExpiry({ session_ttl_s: 7776000 });
  assert.equal(h.timers.size, 1);
  h.sandbox.clearSessionExpiry();
  assert.equal(h.timers.size, 0);
  assert.equal(h.ended, 0);
});

test('ink-icons.svg and web/index.html .defs have exact 1:1 symbol ID parity', () => {
  const svg = readFileSync(new URL('../../web/ink-icons.svg', import.meta.url), 'utf8');
  const html = readFileSync(new URL('../../web/index.html', import.meta.url), 'utf8');
  const svgIds = [...svg.matchAll(/<symbol\s+id="([^"]+)"/g)].map(m => m[1]).sort();
  const useIds = [...html.matchAll(/<symbol\s+id="([^"]+)"[^>]*><use\s+href="\/ink-icons\.svg#([^"]+)"/g)]
    .map(m => {
      assert.equal(m[1], m[2]);
      return m[1];
    })
    .sort();
  assert.deepEqual(useIds, svgIds);
  assert.ok(svgIds.includes('bookmark-icon'));
  assert.ok(svgIds.includes('unread-icon'));
  assert.ok(svgIds.includes('typing-icon'));
  assert.ok(svgIds.includes('ai-thinking-icon'));
  assert.ok(svgIds.includes('ai-read-icon'));
});
