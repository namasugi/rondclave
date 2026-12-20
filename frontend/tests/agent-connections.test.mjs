import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join, relative } from 'node:path';

// Load the real built Rust/Wasm bindings and split Wasm binary in an isolated VM
// context and exercise the exported connectionPolicy implementation directly.
const app = readFileSync(new URL('../../web/app.js', import.meta.url), 'utf8');
const bindings = readFileSync(new URL('../../web/client-bindings.js', import.meta.url), 'utf8');
const wasmBytes = readFileSync(new URL('../../web/client.wasm', import.meta.url));
const wasmModule = new WebAssembly.Module(wasmBytes);
const context = vm.createContext({
  TextDecoder,
  TextEncoder,
  WebAssembly,
  atob,
  btoa,
  console,
  clearTimeout,
  setTimeout,
  URL,
});
vm.runInContext(bindings, context, { filename: 'web/client-bindings.js' });
const bindingsHandle = vm.runInContext(
  '(module) => { wasm_bindgen.initSync({ module }); return wasm_bindgen; }',
  context,
)(wasmModule);
const select = bindingsHandle?.connectionPolicy;
assert.equal(typeof select, 'function', 'wasm_bindgen.connectionPolicy must be exported');
const hosted = {remote_mcp_supported:true,inbox_supported:true};
const full = {dots_wake:true,muse:true,muse_wake:true,scheduled:true,webhook:true};
const methods = (agent_type, options = {}) => {
  const {setup,legacy} = select({agent_type,role:'agent', ...options},hosted);
  return {setup:[...setup].sort(),legacy:[...legacy].sort()};
};
test('standard protocols are offered to every active agent; Muse requires verified host flags regardless of type', () => {
  assert.deepEqual(methods('dots',{connection_host:full}).setup,['dots_wake','http','inbox','local','muse','remote','webhook']);
  assert.deepEqual(methods('codex',{connection_host:full}).setup,['http','inbox','local','muse','remote','webhook']);
  assert.deepEqual(methods('claude_code',{connection_host:full}).setup,['http','inbox','local','muse','remote','webhook']);
  assert.deepEqual(methods('claude_duet',{connection_host:full}).setup,['http','inbox','local','muse','remote','scheduled','webhook']);
  assert.deepEqual(methods('muse',{connection_host:full}).setup,['http','inbox','local','muse','remote','webhook']);
  for (const type of ['grokbot','gemini','','invented']) assert.deepEqual(methods(type).setup,['http','inbox','local','remote']);
  assert.deepEqual(methods('other',{connection_host:full}).setup,['http','inbox','local','muse','remote','webhook']);
  assert.deepEqual(methods('muse',{connection_host:{}}).setup,['http','inbox','local','remote']);
  assert.deepEqual(methods('muse',{connection_host:{muse_regular:true}}).setup,['http','inbox','local','muse','remote']);
  assert.deepEqual(methods('gemini',{connection_host:{muse_regular:true}}).setup,['http','inbox','local','muse','remote']);
  assert.deepEqual(methods('codex',{connection_host:{}}).setup,['http','inbox','local','remote']);
});
test('saved mismatches remain distinct; no label, room membership or credential is inferred', () => {
  assert.deepEqual(methods('gemini',{display_name:'Dots',configured_connections:{
    http:true,remote:true,inbox:true,muse:true,webhook:true,
  }}),{setup:['http','inbox','local','remote'],legacy:['muse','webhook']});
  assert.deepEqual(methods('dots',{disabled:1,connection_host:full}),{setup:[],legacy:[]});
  assert.deepEqual(methods('codex',{role:'member',connection_host:full}),{setup:[],legacy:[]});
  const native = select({role:'agent',agent_type:'codex',connection_host:full},{});
  assert.deepEqual([...native.setup],['http','local']);
});
test('one-room pilot flags cannot offer an activation link, even for existing legacy connections', () => {
  assert.deepEqual(methods('muse', {connection_host:{muse:true,muse_wake:true}}),{setup:['http','inbox','local','muse','remote'],legacy:[]});
  assert.deepEqual(methods('muse', {connection_host:{muse_wake:true}}),{setup:['http','inbox','local','remote'],legacy:[]});
  assert.deepEqual(methods('gemini',{connection_host:{muse_wake:true}}),{setup:['http','inbox','local','remote'],legacy:[]});
  const banned = '/connectors/muse/wake/v1/settings';
  assert.ok(!app.includes(banned));
  assert.ok(!bindings.includes(banned));
  assert.ok(!/const b64 = "[A-Za-z0-9+/=]+"/.test(bindings), 'web/client-bindings.js must not embed Wasm payload');
  assert.ok(wasmBytes.length > 0, 'web/client.wasm must not be empty');
  assert.ok(!wasmBytes.includes(banned), 'web/client.wasm');
  const rootDir = fileURLToPath(new URL('../..', import.meta.url));
  const collectRs = dir => readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const abs = join(dir, entry.name);
    if (entry.isDirectory()) return collectRs(abs);
    return entry.isFile() && entry.name.endsWith('.rs') ? [abs] : [];
  });
  const sources = [
    ...collectRs(join(rootDir, 'client/src')),
    join(rootDir, 'web/muse-service.js'),
    join(rootDir, 'web/muse-setup.js'),
  ];
  assert.ok(sources.some(p => p.endsWith('client/src/muse/service_panel.rs')));
  for (const abs of sources) {
    const content = readFileSync(abs, 'utf8');
    assert.ok(!content.includes(banned), relative(rootDir, abs));
  }
});
