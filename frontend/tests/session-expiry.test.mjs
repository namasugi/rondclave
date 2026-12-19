import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { readFileSync } from 'node:fs';

const app = readFileSync(new URL('../../web/app.js', import.meta.url), 'utf8');
const from = app.indexOf('const MAX_TIMEOUT_MS =');
const to = app.indexOf('function stopDelta(', from);
assert.ok(from >= 0 && to > from);

function createHarness() {
  let now = 1_700_000_000_000;
  let nextId = 1;
  const timers = new Map();
  let ended = 0;

  const sandbox = {
    me: { id: 'owner' },
    sessionVersion: 1,
    deltaExpiry: null,
    deltaExpiryDeadline: 0,
    t: key => key,
    endSession: () => { ended++; },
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
  const snippet = app.slice(from, to).replace(/\b(?:const|let)\s+/g, 'var ');
  vm.runInNewContext(snippet, sandbox);
  return {
    sandbox,
    timers,
    get ended() { return ended; },
    advance(ms) { now += ms; },
  };
}

test('scheduleSessionExpiry chunks 90-day TTL at <= 2147483647ms without immediate logout', () => {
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
  assert.ok(chunks.length >= 4, `expected 4 chunks for 90d, got ${chunks.length}`);
  assert.equal(chunks.reduce((a, b) => a + b, 0), 90 * 86400 * 1000);
  assert.equal(h.ended, 1);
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
