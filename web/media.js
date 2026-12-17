'use strict';

window.RondclaveMedia = (() => {
  const t = (key, fallback, params) => globalThis.RondclaveUi?.t(key, params) ?? fallback;
  const language = () => globalThis.RondclaveUi?.locale() || document.documentElement.lang || 'ja';
  const imageTypes = new Set(['image/png', 'image/jpeg', 'image/webp', 'image/gif']);
  let thumbnailQueue = Promise.resolve();
  let showing;

  // Browsers sometimes decode a different format from the supplied MIME, or
  // accept truncated data. Don't attach a thumbnail to a download-only file.
  function candidate(type, bytes, size) {
    const start = String.fromCharCode(...bytes.subarray(0, 16));
    const end = String.fromCharCode(...bytes.subarray(-12));
    switch (type) {
      case 'image/png':
        return start === '\x89PNG\r\n\x1a\n\0\0\0\rIHDR' && end === '\0\0\0\0IEND\xaeB\x60\x82';
      case 'image/jpeg':
        return start.startsWith('\xff\xd8') && end.endsWith('\xff\xd9');
      case 'image/webp':
        return start.startsWith('RIFF') && start.slice(8, 12) === 'WEBP' &&
          new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(4, true) === size - 8;
      case 'image/gif':
        return /^GIF8[79]a/.test(start) && end.endsWith(';');
      default:
        return false;
    }
  }

  // Decode one source at a time: even four small files can be very large in
  // memory on a phone. A failed thumbnail must never block sending the file.
  function thumbnail(file, bytes) {
    const next = thumbnailQueue.then(() => renderThumbnail(file, bytes)).catch(() => null);
    thumbnailQueue = next.then(() => {}); // Don't retain the last preview.
    return next;
  }
  async function renderThumbnail(file, source) {
    const type = file.type === 'image/jpg' ? 'image/jpeg' : file.type;
    if (!imageTypes.has(type) || !file.size || file.size > 20 * 1024 * 1024) return null;
    // Inspect only the signature and trailer before handing the File to the image decoder.
    const edges = source || new Uint8Array(await new Blob([file.slice(0, 16), file.slice(-12)]).arrayBuffer());
    if (!candidate(type, edges, file.size)) return null;
    const image = new Image();
    const canvas = document.createElement('canvas');
    const url = URL.createObjectURL(file);
    let timeout;
    try {
      image.src = url;
      await Promise.race([image.decode(), new Promise((_, reject) => {
        timeout = setTimeout(reject, 10000);
      })]);
      const w = image.naturalWidth, h = image.naturalHeight;
      if (!w || !h || w > 8192 || h > 8192 || w * h > 24000000) return null;
      const ctx = canvas.getContext('2d');
      if (!ctx) return null;
      const encode = (type, quality) => new Promise(resolve => canvas.toBlob(resolve, type, quality));
      for (const edge of [256, 176, 112]) {
        const k = Math.min(1, edge / Math.max(w, h));
        canvas.width = Math.max(1, Math.round(w * k));
        canvas.height = Math.max(1, Math.round(h * k));
        ctx.imageSmoothingQuality = 'high';
        ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
        // Keep fine illustrations and transparent backgrounds intact if possible.
        let blob = await encode('image/png');
        if (!blob || blob.size > 32768) {
          ctx.globalCompositeOperation = 'destination-over';
          ctx.fillStyle = '#fff';
          ctx.fillRect(0, 0, canvas.width, canvas.height);
          blob = await encode('image/jpeg', .8);
        }
        if (!blob?.size || blob.size > 32768) continue;
        const bytes = new Uint8Array(await blob.arrayBuffer());
        let data = '';
        for (let i = 0; i < bytes.length; i += 8192) {
          data += String.fromCharCode(...bytes.subarray(i, i + 8192));
        }
        return { mime: blob.type, data_base64: btoa(data) };
      }
    } finally {
      clearTimeout(timeout);
      image.removeAttribute('src');
      canvas.width = canvas.height = 0;
      URL.revokeObjectURL(url);
    }
    return null;
  }

  function node(tag, id, text = '') {
    const element = document.createElement(tag);
    element.id = 'media-' + id;
    if (text) element.textContent = text;
    return element;
  }
  function button(id, name, text, action) {
    const b = node('button', id, text);
    b.type = 'button';
    b.setAttribute('aria-label', name);
    b.title = name;
    b.onclick = action;
    const mark = { close: 'close-icon', 'zoom-out': 'minus', 'zoom-in': 'plus' }[id];
    if (mark) b.replaceChildren(icon(mark));
    return b;
  }

  function close() {
    if (!showing) return;
    const { dialog, trigger, image, observer, localeObserver, url, onKey } = showing;
    showing = null;
    document.removeEventListener('keydown', onKey, true);
    observer.disconnect();
    localeObserver.disconnect();
    image.onload = image.onerror = null;
    image.removeAttribute('src');
    dialog.close();
    dialog.remove();
    URL.revokeObjectURL(url);
    if (trigger?.isConnected) trigger.focus({ preventScroll: true });
  }
  window.addEventListener('pagehide', close);

  function open({ file, trigger, source = trigger?.getBoundingClientRect() }) {
    if (showing || !(file instanceof Blob) || !imageTypes.has(file.type) ||
        !file.size || file.size > 20 * 1024 * 1024) return;
    const name = (file.name || 'image').replace(/[\u0000-\u001f\u202a-\u202e\u2066-\u2069/\\]/gu, '_');
    const original = new File([file], name, { type: file.type });
    const url = URL.createObjectURL(original);
    const dialog = node('dialog', 'viewer');
    const heading = node('div', 'heading');
    const caption = node('bdi', 'name', name);
    const exit = button('close', '', '×', close);
    heading.append(caption, exit);
    dialog.setAttribute('aria-labelledby', caption.id);
    const stage = node('div', 'stage');
    const image = node('img', 'image');
    image.alt = name;
    image.draggable = false;
    stage.append(image);

    const tools = node('div', 'tools');
    const zoom = node('output', 'zoom');
    zoom.setAttribute('aria-live', 'off');
    const reset = button('reset', '', '', () => adjust(1, 0, 0));
    reset.append(zoom);
    const minus = button('zoom-out', '', '−', () => resizeBy(1 / 1.5));
    const plus = button('zoom-in', '', '＋', () => resizeBy(1.5));
    const save = node('a', 'save');
    save.href = url;
    save.download = name;
    const status = node('div', 'status');
    status.setAttribute('role', 'status');
    const payload = { files: [original] };
    let statusKey;
    const statusText = {
      'media.shareFailed': '共有できません。「保存」をお試しください。',
      'media.previewFailed': '表示できません。「保存」をお試しください。'
    };
    const setStatus = key => {
      statusKey = key;
      status.textContent = key ? t(key, statusText[key]) : '';
    };
    const share = button('share', '', '', async e => {
      if (!e.isTrusted || share.hidden || share.disabled) return;
      share.disabled = true;
      setStatus();
      try {
        // Call synchronously inside the tap handler to retain user activation.
        await navigator.share(payload);
      } catch (e) {
        if (e?.name !== 'AbortError') setStatus('media.shareFailed');
      } finally {
        share.disabled = false;
      }
    });
    share.hidden = true;
    tools.append(minus, reset, plus, save, share);
    dialog.append(heading, stage, status, tools);

    let scale = 1, x = 0, y = 0, width = 0, height = 0, entry;
    const pointers = new Map();
    const clamp = (v, bound) => Math.min(bound, Math.max(-bound, v));
    let zoomLocale, zoomFormat;
    function drawZoom() {
      const next = language();
      if (next !== zoomLocale) {
        zoomLocale = next;
        zoomFormat = new Intl.NumberFormat(next, { style: 'percent', maximumFractionDigits: 0 });
      }
      zoom.textContent = zoomFormat.format(scale);
      reset.setAttribute('aria-label', t('media.resetZoomLabel', zoom.textContent + '、拡大率をリセット', {
        zoom: zoom.textContent
      }));
    }
    function refreshLocale() {
      for (const [control, key, fallback] of [
        [exit, 'media.close', '画像を閉じる'], [reset, 'media.resetZoom', '拡大率をリセット'],
        [minus, 'media.zoomOut', '縮小'], [plus, 'media.zoomIn', '拡大'],
        [share, 'media.share', '画像を共有']
      ]) control.setAttribute('aria-label', control.title = t(key, fallback));
      save.textContent = t('common.save', '保存');
      share.textContent = t('common.share', '共有');
      if (statusKey) setStatus(statusKey);
      drawZoom();
    }
    function adjust(next, left, top) {
      scale = Math.min(8, Math.max(1, next));
      x = clamp(left, Math.max(0, (width * scale - stage.clientWidth) / 2));
      y = clamp(top, Math.max(0, (height * scale - stage.clientHeight) / 2));
      image.style.transform = 'translate(-50%, -50%) translate(' + x + 'px, ' + y + 'px) scale(' + scale + ')';
      drawZoom();
      minus.disabled = reset.disabled = !width || scale === 1;
      plus.disabled = !width || scale === 8;
      stage.classList.toggle('enlarged', scale > 1);
    }
    function fit() {
      if (!image.naturalWidth || !image.naturalHeight) return;
      const k = Math.min(stage.clientWidth / image.naturalWidth, stage.clientHeight / image.naturalHeight);
      width = image.naturalWidth * k;
      height = image.naturalHeight * k;
      image.style.width = width + 'px';
      image.style.height = height + 'px';
      adjust(scale, x, y);
    }
    function resizeBy(ratio, before = { x: 0, y: 0 }, after = before) {
      const next = Math.min(8, Math.max(1, scale * ratio));
      // The same image point should stay directly under the moving midpoint.
      adjust(next, after.x + (x - before.x) * next / scale, after.y + (y - before.y) * next / scale);
    }
    function contact() {
      const [a, b = a] = pointers.values();
      const rect = stage.getBoundingClientRect();
      return {
        x: (a.x + b.x - rect.width) / 2 - rect.left,
        y: (a.y + b.y - rect.height) / 2 - rect.top,
        spread: Math.max(1, Math.hypot(a.x - b.x, a.y - b.y))
      };
    }
    stage.onpointerdown = e => {
      if (!width || e.button !== 0 || pointers.size >= 2) return;
      // A pinch/pan that starts during entry uses the settled image frame.
      entry?.finish();
      entry = null;
      pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
      try { stage.setPointerCapture(e.pointerId); } catch { /* Pointer already released. */ }
    };
    stage.onpointermove = e => {
      if (!pointers.has(e.pointerId)) return;
      const before = contact();
      pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
      const after = contact();
      resizeBy(after.spread / before.spread, before, after);
    };
    stage.onpointerup = stage.onpointercancel = stage.onlostpointercapture =
      e => { pointers.delete(e.pointerId); };
    stage.addEventListener('gesturestart', e => e.preventDefault(), { passive: false });
    // A just-disabled control can leave focus on the body. Keep app shortcuts
    // inert in that case too, while respecting the browser's own zoom keys.
    function onKey(e) {
      if (e.isComposing || e.altKey) return;
      if (e.key === 'Escape') close();
      else if (e.metaKey || e.ctrlKey) {
        if (e.key.toLowerCase() !== 'k') return;
      } else if (!width) return;
      else if (e.key === '+' || e.key === '=') resizeBy(1.5);
      else if (e.key === '-') resizeBy(1 / 1.5);
      else if (e.key === '0') adjust(1, 0, 0);
      else if (e.key === 'ArrowLeft') adjust(scale, x + 40, y);
      else if (e.key === 'ArrowRight') adjust(scale, x - 40, y);
      else if (e.key === 'ArrowUp') adjust(scale, x, y + 40);
      else if (e.key === 'ArrowDown') adjust(scale, x, y - 40);
      else return;
      e.preventDefault();
      e.stopPropagation();
    }
    dialog.oncancel = e => { e.preventDefault(); close(); };
    dialog.onclick = e => { if (e.target === dialog) close(); };
    image.onload = () => {
      fit();
      try {
        share.hidden = !(navigator.share && navigator.canShare?.(payload));
      } catch { /* File sharing is optional; download stays available. */ }
    };
    image.onerror = () => setStatus('media.previewFailed');
    const observer = new ResizeObserver(fit);
    const localeObserver = new MutationObserver(refreshLocale);
    localeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['lang'] });
    refreshLocale();
    showing = { dialog, trigger: trigger || document.activeElement, observer, localeObserver, image, url, onKey };
    document.body.append(dialog);
    dialog.showModal();
    document.addEventListener('keydown', onKey, true);
    exit.focus({ preventScroll: true });
    observer.observe(stage);
    adjust(1, 0, 0);
    image.src = url;
    entry = window.RondclaveSurface?.open(dialog, source, 270);
  }

  return Object.freeze({ thumbnail, open, close });
})();
