'use strict';

// Retain an opaque device-notification ticket in memory during sign-in.
// The normal boot scrub below still erases every URL fragment immediately.
const takePushLaunch = (() => {
  let ticket = location.pathname === '/ui' ? /^#push=([a-f0-9]{64})$/.exec(location.hash)?.[1] : undefined;
  return () => { const value = ticket; ticket = undefined; return value; };
})();

// Run before other resources. The capability lives in this closure, never
// in a query, a history entry belonging to the app, or persistent storage.
const bindPasskeys = (() => {
  const path = location.pathname;
  let entry = path === '/setup' ? 'setup' : path === '/invite' ? 'invite' : null;
  let token = '', method = '';
  let ssoFailed = false;
  if (entry || location.hash || location.search) {
    const fragment = location.hash.slice(1);
    history.replaceState(null, '', '/ui');
    if (entry && /^[a-f0-9]{64}$/.test(fragment)) token = fragment;
    if (entry === 'invite' && /^handoff=[a-f0-9]{64}$/.test(fragment)) {
      token = fragment.slice('handoff='.length);
      method = 'sso';
    }
    if (entry === 'invite' && fragment === 'error=sso') ssoFailed = true;
  }

  return options => {
    const args = [options, entry, token, method, ssoFailed];
    entry = null;
    token = method = '';
    ssoFailed = false;
    return wasm_bindgen.bindPasskeyUi(...args);
  };
})();

// Start Wasm and selected locale fetches after scrubbing URL fragments/queries.
// Consume once so response promises and parsed JSON are not retained here.
const takeClientBoot = (() => {
  const locales = new Set(['en', 'ja', 'zh-Hans', 'zh-Hant', 'es', 'pt-BR']);
  const lang = document.documentElement.lang;
  const localeTag = locales.has(lang) ? lang : 'en';
  // Default cache mode revalidates via the server's private, no-cache and ETag.
  const options = { credentials: 'omit' };
  const fetchOk = (url, label) => fetch(url, options).then(res => {
    if (!res.ok) throw new Error(`${label} load failed`);
    return res;
  });
  const wasm = fetchOk('/client.wasm', 'Wasm');
  const locale = fetchOk(`/locales/${localeTag}.json`, 'Locale').then(res => res.json());
  // Prevent unhandled rejections if app.js is blocked before consuming boot state.
  wasm.catch(() => {});
  locale.catch(() => {});
  let pending = { wasm, locale, localeTag };
  return () => {
    const value = pending;
    pending = undefined;
    return value;
  };
})();
