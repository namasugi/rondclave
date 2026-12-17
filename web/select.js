'use strict';

(function enhanceSelects() {
  // Some engines run the deferred script before the stylesheet arrives.
  // A missing asset should fall back to a working, ordinary select.
  if (getComputedStyle(document.documentElement).getPropertyValue('--rclv-select-ready').trim() !== '1') {
    if (document.readyState !== 'complete') window.addEventListener('load', enhanceSelects, { once: true });
    return;
  }

  // Keep the original field as the only form value and validation source.
  const enhanced = new WeakMap();
  const t = (key, fallback) => globalThis.RondclaveUi?.t(key) ??
    globalThis.rclvMuseSelectText?.(key) ?? fallback;
  const valueProperties = ['value', 'selectedIndex'].map(key =>
    [key, Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, key)]);
  let serial = 0;
  let current = null;
  let frame = 0;
  const clamp = (n, min, max) => Math.max(min, Math.min(n, max));
  const fold = value => value.normalize('NFKC').toLocaleLowerCase();
  const eligible = option => !option.hidden && !option.closest('optgroup[hidden]');
  const disabled = option => option.disabled || !!option.closest('optgroup[disabled]');

  function icon(d) {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('viewBox', '0 0 20 20');
    svg.setAttribute('aria-hidden', 'true');
    const path = document.createElementNS(svg.namespaceURI, 'path');
    path.setAttribute('d', d);
    svg.append(path);
    return svg;
  }

  function refresh(record) {
    const { field, trigger, value, error } = record;
    const selected = field.options[field.selectedIndex];
    const isDisabled = field.matches(':disabled');
    value.textContent = selected?.label || t('common.choose', '選択してください');
    trigger.hidden = field.hidden;
    trigger.toggleAttribute('data-empty', !selected || !selected.value);
    trigger.setAttribute('aria-disabled', String(isDisabled));
    trigger.setAttribute('aria-required', String(field.required));
    trigger.tabIndex = isDisabled ? -1 : 0;
    let description = field.getAttribute('aria-describedby') || '';
    if (field.hidden || field.validity.valid || isDisabled) {
      error.hidden = true;
      trigger.removeAttribute('aria-invalid');
    } else if (!error.hidden) {
      description = [description, error.id].filter(Boolean).join(' ');
    }
    if (description) trigger.setAttribute('aria-describedby', description);
    else trigger.removeAttribute('aria-describedby');
    const labelledBy = field.getAttribute('aria-labelledby');
    if (labelledBy) trigger.setAttribute('aria-labelledby', labelledBy);
    else trigger.removeAttribute('aria-labelledby');
    const names = Array.from(field.labels || [], label => {
      const copy = label.cloneNode(true);
      copy.querySelectorAll('select, input, button, [data-rclv-select], .rclv-select-error, svg')
        .forEach(el => el.remove());
      return copy.textContent.trim();
    });
    trigger.setAttribute('aria-label', field.getAttribute('aria-label') ||
      names.filter(Boolean).join(' ') || t('common.chooseLabel', '選択'));
    if (!error.hidden && field.validity.valueMissing && !field.validity.customError)
      error.textContent = t('common.choose', field.validationMessage);
    if ((isDisabled || field.hidden) && current?.record === record) close();
  }

  function close() {
    if (!current) return;
    const { record: { trigger }, popup, observer } = current;
    current = null;
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    observer?.disconnect();
    if (popup.hasAttribute('popover')) popup.hidePopover();
    popup.remove();
    trigger.removeAttribute('aria-activedescendant');
    trigger.removeAttribute('aria-controls');
    trigger.setAttribute('aria-expanded', 'false');
  }

  function position() {
    frame = 0;
    if (!current) return;
    const { record: { trigger }, popup } = current;
    const r = trigger.getBoundingClientRect();
    const viewport = window.visualViewport;
    const vLeft = viewport?.offsetLeft || 0;
    const vTop = viewport?.offsetTop || 0;
    const vRight = vLeft + (viewport?.width || innerWidth);
    const vBottom = vTop + (viewport?.height || innerHeight);
    if (!r.width || !trigger.isConnected || trigger.closest('[inert], [hidden], dialog:not([open])') ||
        r.bottom <= vTop || r.top >= vBottom) return close();

    // Respect the viewport, not the sheet's overflow box; options themselves
    // remain scrollable without pulling the conversation or sheet along.
    const width = Math.max(0, Math.min(vRight - vLeft - 16, Math.max(r.width, 200)));
    if (!width) return close();
    popup.style.width = `${width}px`;
    const roomBelow = Math.max(0, vBottom - r.bottom - 14);
    const roomAbove = Math.max(0, r.top - vTop - 14);
    const desired = Math.min(320, popup.scrollHeight + 2);
    const above = roomBelow < desired && roomAbove > roomBelow;
    const space = above ? roomAbove : roomBelow;
    if (space < 34) return close();
    popup.style.left = `${clamp(r.left, vLeft + 8, vRight - 8 - width)}px`;
    popup.style.maxHeight = `${Math.min(320, space)}px`;
    const height = popup.offsetHeight;
    popup.style.top = `${above ? r.top - height - 6 : r.bottom + 6}px`;
    popup.dataset.side = above ? 'above' : 'below';
  }

  function schedule() {
    if (current && !frame) frame = requestAnimationFrame(position);
  }

  function highlight(index, scroll = true) {
    if (!current) return;
    const { entries, record: { trigger }, popup } = current;
    for (const entry of entries) entry.row.removeAttribute('data-active');
    current.active = index;
    const active = entries[index];
    if (!active) {
      trigger.removeAttribute('aria-activedescendant');
      return;
    }
    trigger.setAttribute('aria-activedescendant', active.row.id);
    active.row.setAttribute('data-active', '');
    if (scroll) {
      // Keep keyboard scrolling in layout coordinates while the paper grows.
      const top = active.row.offsetTop, bottom = top + active.row.offsetHeight;
      if (top < popup.scrollTop + 4) popup.scrollTop = top - 4;
      else if (bottom > popup.scrollTop + popup.clientHeight - 4) popup.scrollTop = bottom - popup.clientHeight + 4;
    }
  }

  function draw(previous = null) {
    if (!current) return;
    const { record: { field, listId }, popup } = current;
    const rows = document.createDocumentFragment();
    const entries = [];
    let group, lastGroup;
    for (const option of Array.from(field.options).filter(eligible)) {
      group = option.closest('optgroup');
      if (group && group !== lastGroup) {
        const heading = document.createElement('div');
        heading.className = 'rclv-select-group';
        heading.textContent = group.label;
        heading.setAttribute('aria-hidden', 'true');
        rows.append(heading);
      }
      const row = document.createElement('div');
      row.id = `${listId}-${entries.length}`;
      row.className = 'rclv-select-option';
      row.setAttribute('role', 'option');
      row.setAttribute('aria-selected', String(option.selected));
      if (group && group.label) row.setAttribute('aria-label', `${group.label}, ${option.label}`);
      if (disabled(option)) row.setAttribute('aria-disabled', 'true');
      const label = document.createElement('span');
      label.textContent = option.label;
      row.append(label, icon('M3.4 9.4l4.3 4.6L17 5.5'));
      rows.append(row);
      entries.push({ row, option });
      lastGroup = group;
    }
    if (!entries.length) {
      const empty = document.createElement('div');
      empty.className = 'rclv-select-group';
      empty.textContent = t('common.noChoices', '選択肢がありません');
      rows.append(empty);
    }
    popup.replaceChildren(rows);
    current.entries = entries;
    const retained = entries.findIndex(({ option }) => !disabled(option) &&
      (option === previous || option.value === previous?.value && option.label === previous.label));
    const selected = entries.findIndex(({ option }) => option.selected && !disabled(option));
    const enabled = entries.findIndex(({ option }) => !disabled(option));
    position();
    highlight(retained >= 0 ? retained : selected >= 0 ? selected : enabled);
  }

  function open(record) {
    if (record.field.hidden || record.field.matches(':disabled')) return;
    close();
    const { trigger, listId } = record;
    const source = trigger.getBoundingClientRect();
    const popup = document.createElement('div');
    popup.className = 'rclv-select-popup';
    popup.id = listId;
    popup.setAttribute('role', 'listbox');
    trigger.setAttribute('aria-controls', listId);
    if (trigger.hasAttribute('aria-labelledby')) {
      popup.setAttribute('aria-labelledby', trigger.getAttribute('aria-labelledby'));
    } else popup.setAttribute('aria-label', trigger.getAttribute('aria-label'));
    if (typeof popup.showPopover === 'function') popup.setAttribute('popover', 'manual');
    (trigger.closest('dialog') || document.body).append(popup);
    if (popup.hasAttribute('popover')) popup.showPopover();
    trigger.setAttribute('aria-expanded', 'true');
    current = { record, popup, entries: [], active: -1, typed: '', lastType: 0, observer: null };
    if (typeof ResizeObserver === 'function') {
      current.observer = new ResizeObserver(schedule);
      current.observer.observe(trigger);
    }
    popup.addEventListener('mousedown', event => event.preventDefault());
    popup.addEventListener('click', event => {
      if (current?.record !== record) return;
      const row = event.target.closest('.rclv-select-option');
      if (!row) return;
      const entry = current.entries.find(candidate => candidate.row === row);
      if (!entry || disabled(entry.option)) return;
      trigger.focus({ preventScroll: true });
      choose(entry.option);
    });
    draw();
    if (current?.popup === popup) window.RondclaveSurface?.open(popup, source, 205);
  }

  function choose(option) {
    if (!current) return;
    const { record: { field } } = current;
    close();
    if (!option || option.closest('select') !== field || !eligible(option) ||
        disabled(option) || field.matches(':disabled') || option.selected) return;
    field.selectedIndex = Array.from(field.options).indexOf(option);
    field.dispatchEvent(new Event('input', { bubbles: true }));
    field.dispatchEvent(new Event('change', { bubbles: true }));
  }

  function navigate(key) {
    const { entries, active } = current;
    const enabled = entries.flatMap(({ option }, i) => disabled(option) ? [] : [i]);
    if (!enabled.length) return;
    const i = enabled.indexOf(active);
    const target = key === 'Home' ? 0 : key === 'End' ? enabled.length - 1 :
      key === 'PageUp' ? i - 5 : key === 'PageDown' ? i + 5 :
      key === 'ArrowUp' ? (i < 0 ? enabled.length - 1 : i - 1) : i + 1;
    highlight(enabled[clamp(target, 0, enabled.length - 1)]);
  }

  function type(key) {
    const { entries, active, lastType, typed } = current;
    const now = performance.now(), letter = fold(key);
    let query = now - lastType < 700 ? typed + letter : letter;
    if (query !== letter && query === letter.repeat(Array.from(query).length)) query = letter;
    current.lastType = now;
    current.typed = query;
    const offset = query === letter ? active + 1 : Math.max(0, active);
    for (let i = 0; i < entries.length; i++) {
      const at = (i + offset) % entries.length, option = entries[at].option;
      if (!disabled(option) && fold(option.label).startsWith(query)) return highlight(at);
    }
  }

  function keys(event, record) {
    if (record.field.matches(':disabled') || event.isComposing || event.metaKey || event.ctrlKey) return;
    const { key } = event;
    const shown = current?.record === record;
    if (shown && key === 'Tab') { close(); return; }
    if (shown && (key === 'Escape' || event.altKey && key === 'ArrowUp')) {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.altKey && key !== 'ArrowDown') return;
    const enter = key === 'Enter' || key === ' ';
    const movement = ['ArrowDown', 'ArrowUp', 'Home', 'End', 'PageUp', 'PageDown'].includes(key);
    const letter = !enter && Array.from(key).length === 1;
    if (!enter && !movement && !letter) return;
    event.preventDefault();
    if (!shown) {
      open(record);
      if (!current) return;
      if (letter) type(key);
      else if (key === 'Home' || key === 'End') navigate(key);
    } else if (enter) choose(current.entries[current.active]?.option);
    else if (letter) type(key);
    else if (!event.altKey) navigate(key);
  }

  function install(field) {
    if (enhanced.has(field) || field.multiple || field.size > 1) return;
    const id = 'rclv-select-' + ++serial;
    const trigger = document.createElement('div');
    trigger.className = 'rclv-select-trigger';
    trigger.setAttribute('data-rclv-select', '');
    trigger.setAttribute('role', 'combobox');
    trigger.setAttribute('aria-expanded', 'false');
    trigger.setAttribute('aria-haspopup', 'listbox');
    const value = document.createElement('span');
    value.className = 'rclv-select-value';
    trigger.append(value, icon('M3.4 7.1l6.5 6.4 6.7-6.7'));
    const error = document.createElement('span');
    error.className = 'rclv-select-error';
    error.id = id + '-error';
    error.setAttribute('role', 'alert');
    error.hidden = true;
    const record = { field, trigger, value, error, listId: id };
    enhanced.set(field, record);
    field.after(trigger, error);
    field.classList.add('rclv-select-native');
    field.tabIndex = -1;
    field.setAttribute('aria-hidden', 'true');
    refresh(record);

    // Keep async app writes and form resets reflected without polling or
    // changing the platform prototype or callers' form/event behavior.
    for (const [key, descriptor] of valueProperties) {
      Object.defineProperty(field, key, {
        configurable: true,
        get: descriptor.get,
        set(value) {
          descriptor.set.call(this, value);
          refresh(record);
          if (current?.record === record) draw();
        },
      });
    }
    field.addEventListener('change', () => refresh(record));
    field.addEventListener('input', () => refresh(record));
    field.addEventListener('click', event => event.preventDefault());
    field.addEventListener('invalid', event => {
      event.preventDefault();
      error.textContent = field.validationMessage;
      error.hidden = false;
      trigger.setAttribute('aria-invalid', 'true');
      refresh(record);
      // Focus the first form error, including native text-field errors.
      if (field.form?.querySelector(':invalid:not(form):not(fieldset)') === field || !field.form) trigger.focus();
    });
    trigger.addEventListener('click', event => {
      // A wrapped label would otherwise forward this click to its select.
      event.preventDefault();
      if (field.matches(':disabled')) return;
      trigger.focus({ preventScroll: true });
      if (current?.record === record) close();
      else open(record);
    });
    trigger.addEventListener('keydown', event => keys(event, record));
    // A drag from the control may scroll its parent, but isn't a sheet-close gesture.
    trigger.addEventListener('touchstart', event => event.stopPropagation(), { passive: true });
    new MutationObserver(() => {
      refresh(record);
      if (current?.record === record) draw(current.entries[current.active]?.option);
    }).observe(field, { subtree: true, childList: true, characterData: true, attributes: true,
      attributeFilter: ['label','value','selected','disabled','hidden','required','aria-label','aria-labelledby','aria-describedby'] });
  }

  // Dynamic room, roster, and emoji controls use the same renderer.
  for (const field of document.querySelectorAll('select')) install(field);
  new MutationObserver(() => {
    // Labels can change without changing the native select or its current value.
    for (const field of document.querySelectorAll('select')) {
      const record = enhanced.get(field);
      if (record) refresh(record);
    }
    if (!current) return;
    const { record: { trigger }, popup, entries, active } = current;
    if (trigger.hasAttribute('aria-labelledby')) {
      popup.setAttribute('aria-labelledby', trigger.getAttribute('aria-labelledby'));
      popup.removeAttribute('aria-label');
    } else {
      popup.removeAttribute('aria-labelledby');
      popup.setAttribute('aria-label', trigger.getAttribute('aria-label'));
    }
    draw(entries[active]?.option);
  }).observe(document.documentElement, { attributes: true, attributeFilter: ['lang'] });
  new MutationObserver(records => {
    for (const change of records) {
      if (change.target instanceof HTMLFieldSetElement && change.type === 'attributes') {
        for (const field of change.target.querySelectorAll('select')) {
          const record = enhanced.get(field);
          if (record) refresh(record);
        }
      }
      for (const node of change.addedNodes) {
        if (!(node instanceof Element)) continue;
        if (node instanceof HTMLSelectElement) install(node);
        else for (const field of node.querySelectorAll('select')) install(field);
      }
    }
    if (current && !current.record.trigger.isConnected) close();
  }).observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['disabled'] });
  document.addEventListener('reset', event => {
    if (event.target instanceof HTMLFormElement) queueMicrotask(() => {
      for (const field of event.target.querySelectorAll('select')) {
        const record = enhanced.get(field);
        if (record) refresh(record);
      }
      if (current?.record.field.form === event.target) close();
    });
  }, true);
  document.addEventListener('pointerdown', event => {
    if (current && !current.record.trigger.contains(event.target) && !current.popup.contains(event.target)) close();
  }, true);
  document.addEventListener('click', event => {
    if (!(event.target instanceof Element) || event.target.closest('input,button,select,a,[data-rclv-select]')) return;
    const field = event.target.closest('label')?.control;
    const record = enhanced.get(field);
    if (record) {
      event.preventDefault(); // do not dispatch a native click to the hidden select
      record.trigger.click();
    }
  });
  document.addEventListener('focusin', event => {
    if (current && event.target !== current.record.trigger && event.target !== document.body &&
        !current.popup.contains(event.target)) close();
  });
  // Escape is handled by the combobox before the dialog's own cancel/back.
  document.addEventListener('close', event => {
    if (current?.record.trigger.closest('dialog') === event.target) close();
  }, true);
  window.addEventListener('pagehide', close);
  document.addEventListener('visibilitychange', () => { if (document.hidden) close(); });
  window.addEventListener('resize', schedule, { passive: true });
  document.addEventListener('scroll', event => {
    if (event.target !== current?.popup) schedule();
  }, { passive: true, capture: true });
  window.visualViewport?.addEventListener('resize', schedule, { passive: true });
  window.visualViewport?.addEventListener('scroll', schedule, { passive: true });
})();
