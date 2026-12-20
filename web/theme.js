'use strict';

// Apply the theme preference before the first paint; bind #theme after Rust mounts.
const bindThemeControl = (() => {
  const key = 'rondclave.theme';
  const system = matchMedia('(prefers-color-scheme: dark)');
  const supported = value => value === 'light' || value === 'dark' ? value : 'system';
  let preference = 'system';
  let selector;
  try { preference = supported(localStorage.getItem(key)); } catch { /* Private browsing may disallow storage. */ }

  function apply() {
    const mode = preference === 'system' ? (system.matches ? 'dark' : 'light') : preference;
    document.documentElement.dataset.theme = mode;
    document.querySelector('meta[name="color-scheme"]').content = mode;
    document.querySelector('meta[name="theme-color"]').content = mode === 'dark' ? '#222426' : '#ecefef';
  }
  apply();
  system.addEventListener('change', () => { if (preference === 'system') apply(); });
  window.addEventListener('storage', event => {
    if (event.key !== key && event.key !== null) return;
    preference = supported(event.newValue);
    if (selector) selector.value = preference;
    apply();
  });
  document.addEventListener('DOMContentLoaded', () => {
    const message = document.getElementById('boot-message');
    // Also covers a missing locale boot asset without flashing during async boot.
    if (message && document.getElementById('boot-fallback')?.getAttribute('aria-busy') !== 'true') {
      message.hidden = false;
    }
  }, { once: true });

  return () => {
    const next = document.getElementById('theme');
    if (!next || next === selector) return;
    selector = next;
    selector.value = preference;
    selector.addEventListener('change', () => {
      preference = supported(selector.value);
      apply();
      try { localStorage.setItem(key, preference); } catch { /* Still apply for this session. */ }
    });
  };
})();
