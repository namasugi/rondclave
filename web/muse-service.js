(() => {
  const loadWasm = async () => {
    // Default cache mode revalidates via the server's private, no-cache and ETag.
    const res = await fetch('/client.wasm', { credentials: 'omit' });
    if (!res.ok) throw new Error('Wasm load failed');
    await wasm_bindgen({ module_or_path: res });
  };

  const start = () => {
    window.RondclaveSurface = wasm_bindgen.createSurface();
    wasm_bindgen.enhanceSelects();
    wasm_bindgen.startMuseService();
  };

  // Keep #asset-fallback visible when Wasm fails to load or instantiate.
  loadWasm().then(start, () => {});
})();
