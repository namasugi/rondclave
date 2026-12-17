'use strict';

// Apply the theme preference before the first paint.
(() => {
  const key = 'rondclave.theme';
  const system = matchMedia('(prefers-color-scheme: dark)');
  const supported = value => value === 'light' || value === 'dark' ? value : 'system';
  let preference = 'system';
  try { preference = supported(localStorage.getItem(key)); } catch { /* Private browsing may disallow storage. */ }

  function apply() {
    const mode = preference === 'system' ? (system.matches ? 'dark' : 'light') : preference;
    document.documentElement.dataset.theme = mode;
    document.querySelector('meta[name="color-scheme"]').content = mode;
    document.querySelector('meta[name="theme-color"]').content = mode === 'dark' ? '#222426' : '#ecefef';
  }
  apply();
  system.addEventListener('change', () => { if (preference === 'system') apply(); });
  document.addEventListener('DOMContentLoaded', () => {
    const fallback = document.getElementById('boot-message');
    if (fallback) fallback.hidden = false; // Also covers a missing locale boot asset.
    const selector = document.getElementById('theme');
    if (!selector) return;
    selector.value = preference;
    selector.addEventListener('change', () => {
      preference = supported(selector.value);
      apply();
      try { localStorage.setItem(key, preference); } catch { /* Still apply for this session. */ }
    });
    window.addEventListener('storage', event => {
      if (event.key !== key && event.key !== null) return;
      preference = selector.value = supported(event.newValue);
      apply();
    });
  }, { once: true });
})();
