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

  let catalog;
  async function load() {
    const res = await fetch('/emoji-search-18.json', {
      mode: 'same-origin', credentials: 'omit', redirect: 'error', signal: AbortSignal.timeout(15000)
    });
    if (!res.ok) throw new Error('emoji');
    const groups = await res.json();
    return Object.entries(groups).flatMap(([category, entries]) => entries.map(([i, label, english, words]) => {
      const glyph = emojiPalette[i];
      const names = [glyph, label, english].map(fold);
      return { glyph, category, label, english, names, text: ' ' + names.join(' ') + ' ' + fold(words || '') + ' ' };
    }));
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
      const terms = text.split(/\s+/);
      matches = data.filter(item => (!category.value || item.category === category.value) &&
        terms.every(term => item.text.includes(term)));
      if (text) {
        // An exact glyph or name (e.g. “cat”) beats a keyword or substring.
        const rank = item => item.names.includes(text) ? 0 : item.text.includes(' ' + text + ' ') ? 1 : 2;
        matches.sort((a, b) => rank(a) - rank(b));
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
