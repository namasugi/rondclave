import test from 'node:test';
import assert from 'node:assert/strict';
import vm from 'node:vm';
import { readFileSync } from 'node:fs';

// Evaluate the actual classic-app selector, not a second implementation.
const app = readFileSync(new URL('../../web/app.js', import.meta.url), 'utf8');
const from = app.indexOf('function connectionPolicy(');
const to = app.indexOf('function agentTypeBadge(', from);
assert.ok(from >= 0 && to > from);
const select = vm.runInNewContext(app.slice(from,to) + '\nconnectionPolicy');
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
  assert.ok(!app.includes('/connectors/muse/wake/v1/settings'));
  for (const rel of [
    '../src/muse/service-panel.tsx',
    '../../web/solid-ui.js',
    '../../web/solid-muse-service.js',
  ]) {
    const content = readFileSync(new URL(rel, import.meta.url), 'utf8');
    assert.ok(!content.includes('/connectors/muse/wake/v1/settings'), rel);
  }
});
