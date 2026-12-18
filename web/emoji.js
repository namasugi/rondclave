// The host prepends the same sorted emojiPalette used by the Rust validator.
// Only the seven shortcuts are needed until the full keyboard is opened.
window.RondclaveEmoji = (() => {
  const allowed = new Set(emojiPalette);
  const t = (key, fallback) => globalThis.RondclaveUi?.t(key) ?? fallback;
  const language = () => globalThis.RondclaveUi?.locale() || document.documentElement.lang || 'ja';
  const categories = {
    'Smileys & Emotion': ['emoji.smileys', '表情と気持ち'],
    'People & Body': ['emoji.people', '人と手'],
    'Animals & Nature': ['emoji.animals', '動物と自然'],
    'Food & Drink': ['emoji.food', '食べ物と飲み物'],
    'Travel & Places': ['emoji.travel', '旅行と場所'],
    Activities: ['emoji.activities', '活動'],
    Objects: ['emoji.objects', 'もの'],
    Symbols: ['emoji.symbols', '記号'],
    Flags: ['emoji.flags', '旗']
  };
  const memory = new Map();
  const key = id => 'rondclave.emoji.' + id;
  function recent(id) {
    let saved = memory.get(id);
    if (!saved) {
      try { saved = JSON.parse(localStorage.getItem(key(id))); } catch { /* Not available. */ }
    }
    return Array.isArray(saved) ? saved.slice(0, 7).filter(g => allowed.has(g)) : [];
  }
  // Different posts can be in flight together. Rank by selection rather
  // than response order, without persisting pending picks or timestamps.
  const pending = [];
  function track(id, glyph) {
    const pick = { id, newer: new Set() };
    pending.push(pick);
    return confirmed => {
      const index = pending.indexOf(pick);
      pending.splice(index, 1);
      if (!confirmed || !allowed.has(glyph)) return;
      for (const earlier of pending.slice(0, index)) {
        if (earlier.id === id) earlier.newer.add(glyph);
      }
      if (pick.newer.has(glyph)) return;
      const list = [...new Set(recent(id))].filter(g => g !== glyph);
      list.splice(pick.newer.size, 0, glyph);
      const top = list.slice(0, 7);
      try {
        localStorage.setItem(key(id), JSON.stringify(top));
        memory.delete(id);
      } catch { memory.set(id, top); }
    };
  }

  // Match half-width katakana and hiragana as well as the original CLDR names.
  const fold = s => s.normalize('NFKC').toLowerCase().replace(/\ufe0f/g, '')
    .replace(/[ァ-ヶ]/g, c => String.fromCodePoint(c.codePointAt(0) - 96));

  const TONES_JA = ['薄い肌色', 'やや薄い肌色', '中間の肌色', 'やや濃い肌色', '濃い肌色'];
  const TONES_EN = ['light skin tone', 'medium-light skin tone', 'medium skin tone', 'medium-dark skin tone', 'dark skin tone'];
  const TONES_JA_FOLD = TONES_JA.map(fold);
  const TONES_EN_FOLD = TONES_EN.map(fold);

  let catalog;
  async function load() {
    const res = await fetch('/emoji-search-18.v2.json', {
      mode: 'same-origin', credentials: 'omit', redirect: 'error', signal: AbortSignal.timeout(15000)
    });
    if (!res.ok) throw new Error('emoji');
    const groups = await res.json();
    const rawByIndex = new Map();
    const resolved = new Map();
    const ordered = [];
    for (const [category, entries] of Object.entries(groups)) {
      for (const entry of entries) {
        const pair = [category, entry];
        rawByIndex.set(entry[0], pair);
        ordered.push(pair);
      }
    }
    function resolve(category, entry) {
      const i = entry[0];
      const existing = resolved.get(i);
      if (existing) return existing;
      const glyph = emojiPalette[i];
      const foldedGlyph = fold(glyph);
      let label, english, foldedLabel, foldedEnglish, foldedWords;
      if (typeof entry[1] === 'number') {
        const basePair = rawByIndex.get(entry[1]);
        const base = resolve(basePair[0], basePair[1]);
        let includeBaseNames = true;
        if (entry.length === 3) {
          const t = entry[2];
          label = base.label + ': ' + TONES_JA[t];
          english = base.english + ': ' + TONES_EN[t];
          foldedLabel = base.names[1] + ': ' + TONES_JA_FOLD[t];
          foldedEnglish = base.names[2] + ': ' + TONES_EN_FOLD[t];
          foldedWords = (base._w ? base._w + ' ' : '') + TONES_JA_FOLD[t] + ' ' + TONES_EN_FOLD[t];
        } else if (entry.length === 4) {
          const t1 = entry[2], t2 = entry[3];
          label = base.label + ': ' + TONES_JA[t1] + ' ' + TONES_JA[t2];
          english = base.english + ': ' + TONES_EN[t1] + ', ' + TONES_EN[t2];
          foldedLabel = base.names[1] + ': ' + TONES_JA_FOLD[t1] + ' ' + TONES_JA_FOLD[t2];
          foldedEnglish = base.names[2] + ': ' + TONES_EN_FOLD[t1] + ', ' + TONES_EN_FOLD[t2];
          foldedWords = (base._w ? base._w + ' ' : '') + TONES_JA_FOLD[t1] + ' ' + TONES_JA_FOLD[t2] +
            ' ' + TONES_EN_FOLD[t1] + ' ' + TONES_EN_FOLD[t2];
        } else {
          includeBaseNames = false;
          const [, , sl, se, extra] = entry;
          label = base.label + ': ' + sl;
          english = base.english + ': ' + se;
          foldedLabel = base.names[1] + ': ' + fold(sl);
          foldedEnglish = base.names[2] + ': ' + fold(se);
          const foldedExtra = extra ? fold(extra) : '';
          foldedWords = base._w && foldedExtra ? base._w + ' ' + foldedExtra : (base._w || foldedExtra);
        }
        const names = [foldedGlyph, foldedLabel, foldedEnglish];
        const baseTokens = includeBaseNames ? base.names[1] + ' ' + base.names[2] + ' ' : '';
        const item = {
          glyph, category, label, english, names, _w: foldedWords,
          text: ' ' + names[0] + ' ' + names[1] + ' ' + names[2] + ' ' + baseTokens + foldedWords + ' ',
        };
        resolved.set(i, item);
        return item;
      }
      const [, rawLabel, rawEnglish, rawWords] = entry;
      label = rawLabel;
      english = rawEnglish;
      foldedLabel = fold(label);
      foldedEnglish = fold(english);
      foldedWords = rawWords ? fold(rawWords) : '';
      const names = [foldedGlyph, foldedLabel, foldedEnglish];
      const item = {
        glyph, category, label, english, names, _w: foldedWords,
        text: ' ' + names[0] + ' ' + names[1] + ' ' + names[2] + ' ' + foldedWords + ' ',
      };
      resolved.set(i, item);
      return item;
    }
    return ordered.map(([category, entry]) => resolve(category, entry));
  }

  function open({ trigger, pressed, choose, dismiss, sheetMotion }) {
    const source = trigger.getBoundingClientRect();
    const dialog = el('dialog');
    dialog.id = 'emoji-dialog';
    dialog.setAttribute('aria-label', t('emoji.title', 'リアクションを選ぶ'));
    const row = el('div', 'row grip emoji-grip');
    const query = el('input');
    query.type = 'search';
    query.id = 'emoji-search';
    query.placeholder = t('emoji.search', '絵文字を検索');
    query.setAttribute('aria-label', query.placeholder);
    query.autocomplete = 'off';
    query.spellcheck = false;
    query.maxLength = 80;
    const cancel = button('', 'plain emoji-close', dismissPicker);
    cancel.append(icon('close-icon'));
    cancel.setAttribute('aria-label', t('common.close', '閉じる'));
    // Don't cover the grid with a software keyboard when browsing by touch.
    (matchMedia('(pointer: coarse)').matches ? cancel : query).autofocus = true;
    row.append(query, cancel);
    const bar = el('div', 'row emoji-bar');
    const category = el('select');
    category.setAttribute('aria-label', t('emoji.categories', '絵文字の種類'));
    category.add(new Option(t('common.all', 'すべて'), ''));
    for (const [value, label] of Object.entries(categories)) category.add(new Option(t(...label), value));
    const count = el('span', '', t('common.loading', '読み込み中…'));
    count.setAttribute('role', 'status');
    bar.append(category, count);
    const grid = el('div', 'emoji-results');
    grid.setAttribute('role', 'group');
    grid.setAttribute('aria-label', t('emoji.label', '絵文字'));
    dialog.append(row, bar, grid);
    document.body.append(dialog);
    const mobile = matchMedia('(max-width: 470px)');
    let settle;
    const closed = new Promise(resolve => { settle = resolve; });
    const motion = sheetMotion(dialog, row, dismissPicker, {
      mobile, scroll: grid, origin: () => trigger,
    });
    function dismissPicker() { motion.close(close); }
    dialog.oncancel = e => { e.preventDefault(); dismissPicker(); };
    dialog.onclick = e => {
      if (e.target !== dialog) return;
      const r = dialog.getBoundingClientRect();
      if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) dismissPicker();
    };
    dialog.showModal();
    motion.open(source);
    let data, matches = [], loadState = 'loading';
    const localeObserver = new MutationObserver(refreshLocale);
    localeObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['lang'] });
    dialog.addEventListener('close', close, { once: true });
    function close() {
      if (!dialog.isConnected) return;
      localeObserver.disconnect();
      motion.reset();
      dialog.close();
      dialog.remove();
      dismiss();
      if (trigger.isConnected) trigger.focus({ preventScroll: true });
      settle();
    }
    function update(next) {
      pressed = next;
      for (const b of grid.querySelectorAll('.emoji')) b.setAttribute('aria-pressed', String(pressed.has(b.dataset.emoji)));
    }

    function labelEmoji(b, { glyph, label, english }) {
      // The bundled annotations and search index currently provide JA and EN.
      const japanese = language() === 'ja' || !english;
      b.lang = japanese ? 'ja' : 'en';
      b.title = japanese ? label : english;
      b.setAttribute('aria-label', glyph + ' ' + b.title);
    }
    function resultCount() {
      return globalThis.RondclaveUi?.quantity('sidebar.results', matches.length) ??
        matches.length.toLocaleString(language()) + '件';
    }
    function refreshLocale() {
      dialog.setAttribute('aria-label', t('emoji.title', 'リアクションを選ぶ'));
      query.placeholder = t('emoji.search', '絵文字を検索');
      query.setAttribute('aria-label', query.placeholder);
      cancel.setAttribute('aria-label', t('common.close', '閉じる'));
      grid.setAttribute('aria-label', t('emoji.label', '絵文字'));
      category.setAttribute('aria-label', t('emoji.categories', '絵文字の種類'));
      category.options[0].textContent = t('common.all', 'すべて');
      for (const option of Array.from(category.options).slice(1)) option.textContent = t(...categories[option.value]);
      if (loadState === 'loading') count.textContent = t('common.loading', '読み込み中…');
      else if (loadState === 'failed') {
        grid.firstElementChild.textContent = t('emoji.loadFailed', '絵文字を読み込めませんでした。');
        grid.lastElementChild.textContent = t('common.reload', '再読み込み');
      } else {
        count.textContent = resultCount();
        if (!matches.length) grid.firstElementChild.textContent = t('emoji.noResults', '絵文字が見つかりません。');
        else for (const [i, b] of Array.from(grid.children).entries()) labelEmoji(b, matches[i]);
      }
    }

    // Append in blocks rather than building thousands of buttons on every query.
    function append() {
      const offset = grid.childElementCount;
      const block = document.createDocumentFragment();
      for (const item of matches.slice(offset, offset + 96)) {
        const { glyph } = item;
        const b = button(glyph, 'plain emoji', () => {
          if (motion.closing) return;
          dismissPicker();
          return choose(glyph, closed, b);
        });
        b.tabIndex = -1;
        b.dataset.emoji = glyph;
        labelEmoji(b, item);
        b.setAttribute('aria-pressed', String(pressed.has(glyph)));
        block.append(b);
      }
      grid.append(block);
      if (!offset && matches.length) grid.firstElementChild.tabIndex = 0;
    }
    function filter() {
      if (!data) return;
      const text = fold(query.value.trim());
      const cat = category.value;
      if (!text) {
        matches = cat ? data.filter(item => item.category === cat) : data.slice();
      } else {
        const terms = text.split(/\s+/);
        const exactWord = ' ' + text + ' ';
        // An exact glyph or name (e.g. “cat”) beats a keyword or substring.
        const r0 = [], r1 = [], r2 = [];
        for (let i = 0; i < data.length; i++) {
          const item = data[i];
          if (cat && item.category !== cat) continue;
          let ok = true;
          for (let j = 0; j < terms.length; j++) {
            if (!item.text.includes(terms[j])) { ok = false; break; }
          }
          if (!ok) continue;
          if (item.names[0] === text || item.names[1] === text || item.names[2] === text) r0.push(item);
          else if (item.text.includes(exactWord)) r1.push(item);
          else r2.push(item);
        }
        matches = r0.concat(r1, r2);
      }
      count.textContent = resultCount();
      grid.replaceChildren();
      grid.scrollTop = 0;
      if (!matches.length) grid.append(el('p', '', t('emoji.noResults', '絵文字が見つかりません。')));
      else append();
    }
    category.onchange = () => { query.value = ''; filter(); };
    query.oninput = () => { category.value = ''; filter(); };
    grid.onscroll = () => {
      if (grid.childElementCount < matches.length &&
          grid.scrollHeight - grid.scrollTop - grid.clientHeight < 200) append();
    };
    query.onkeydown = e => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        return dismissPicker();
      }
      if (!matches.length) return;
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        grid.firstElementChild.focus();
      } else if (e.key === 'Enter' && query.value.trim()) {
        e.preventDefault();
        grid.firstElementChild.click();
      }
    };
    grid.onfocusin = e => {
      if (!e.target.matches('.emoji')) return;
      grid.querySelector('[tabindex="0"]')?.setAttribute('tabindex', '-1');
      e.target.tabIndex = 0;
    };
    grid.onkeydown = e => {
      if (!e.target.matches('.emoji') || e.altKey || e.ctrlKey || e.metaKey) return;
      const cols = getComputedStyle(grid).gridTemplateColumns.split(' ').length;
      const step = { ArrowLeft: -1, ArrowRight: 1, ArrowDown: cols, ArrowUp: -cols }[e.key];
      if (!step) return;
      e.preventDefault();
      const index = Array.prototype.indexOf.call(grid.children, e.target) + step;
      if (index < 0) return query.focus();
      if (index >= grid.childElementCount) append();
      grid.children[index]?.focus();
    };
    async function populate() {
      loadState = 'loading';
      count.textContent = t('common.loading', '読み込み中…');
      try {
        catalog ??= load();
        data = await catalog;
      } catch {
        catalog = null;
        if (!dialog.open) return;
        loadState = 'failed';
        count.textContent = '';
        grid.replaceChildren(el('p', '', t('emoji.loadFailed', '絵文字を読み込めませんでした。')),
          button(t('common.reload', '再読み込み'), 'mini', populate));
        return;
      }
      loadState = 'ready';
      if (dialog.open) filter();
    }
    void populate();
    return { close, update };
  }
  return { recent, track, open };
})();
