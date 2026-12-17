'use strict';

// The browser holds only temporary view state. The server owns all permissions,
// cursors, pause epochs and identities. Never render participant content as HTML.
const $ = id => document.getElementById(id);
const all = selector => document.querySelectorAll(selector);
const stamp = new Intl.DateTimeFormat('ja-JP', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' });
const clock = new Intl.DateTimeFormat('ja-JP', { hour: '2-digit', minute: '2-digit' });
const calendarDay = new Intl.DateTimeFormat('ja-JP', { month: 'long', day: 'numeric', weekday: 'short' });
const phone = matchMedia('(max-width: 760px)');

// A dialog can restore focus to its opener and WebKit can keep treating
// that focus as keyboard-visible after a touch. Keep the DOM focus; record
// how the person moved it so only the toolbar frame responds differently.
const focusRoot = document.documentElement;
const focusKeys = new Set(['Tab', 'Escape', 'Enter', ' ', 'ArrowLeft', 'ArrowRight',
  'ArrowUp', 'ArrowDown', 'Home', 'End', 'PageUp', 'PageDown', 'ContextMenu', 'F10']);
document.addEventListener('pointerdown', e => {
  if (e.isTrusted && e.pointerType) {
    focusRoot.dataset.focusInput = e.pointerType === 'mouse' ? 'mouse' : 'touch';
  }
}, { capture: true, passive: true });
document.addEventListener('touchstart', e => {
  if (e.isTrusted) focusRoot.dataset.focusInput = 'touch';
}, { capture: true, passive: true });
document.addEventListener('keydown', e => {
  if (!e.isTrusted || e.isComposing || e.altKey || e.ctrlKey || e.metaKey || !focusKeys.has(e.key)) return;
  const editing = e.target instanceof Element && e.target.closest('input, textarea, select, [contenteditable]');
  // Ordinary onscreen typing must not turn the next toolbar return into a
  // keyboard ring. Tab can intentionally move focus out of the editor.
  if (e.key === 'Tab' || !editing) focusRoot.dataset.focusInput = 'keyboard';
}, true);

const drafts = new Map();
const requests = new Set();
const WINDOW_SIZE = 150;
let sessionVersion = 0;
let me, control, active, createAttempt, timer;
let controlVersion = 0, controlBusy = false, controlKnown = false, requestedPause;
let creating = false, pageVersion = 0;
let rooms = [], page = 'welcome', syncVersion = 0, rosterVersion = 0;

function releaseFrom(value) {
  if (typeof value === 'string') {
    try { value = JSON.parse(value); } catch { return null; }
  }
  return typeof value?.version === 'string' && /^\d+\.\d+\.\d+[A-Za-z0-9.+-]{0,38}$/.test(value.version) &&
    typeof value.build === 'string' && /^[0-9a-f]{64}$/.test(value.build) ? value : null;
}

function isOwner() { return me?.role === 'owner'; }
function canWrite(room) { return room?.can_write === true && !room.archived; }
function scope(room) { return room.visibility === 'private' ? 'プライベート' : 'オープン'; }

function el(tag, cls, text) {
  const element = document.createElement(tag);
  if (cls) element.className = cls;
  if (text != null) element.textContent = text;
  return element;
}

function icon(id) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  const use = document.createElementNS(ns, 'use');
  svg.setAttribute('class', 'icon');
  svg.setAttribute('aria-hidden', 'true');
  use.setAttribute('href', '#' + id);
  svg.append(use);
  return svg;
}

function tone(id) {
  return id === me.id ? 'mine' : 'tone' + ([...id].reduce((v, c) => v + c.codePointAt(0), 0) % 4);
}
function portrait(id, fallbackOnly = false) {
  const variant = tone(id);
  const avatar = el('span', 'avatar ' + variant);
  avatar.setAttribute('aria-hidden', 'true');
  if (variant === 'mine') avatar.append(icon('person-icon'));
  else avatar.textContent = (id.match(/[a-z0-9]/i)?.[0] || id.slice(0, 1)).toUpperCase();
  if (!fallbackOnly) {
    avatar.dataset.avatarId = id;
    scheduleProfiles();
  }
  return avatar;
}

// Only the public handle is editable. References, permissions and
// data attributes use the immutable identity returned by the Hub.
function publicID(person) { return person.handle || person.id; }
function drawHandle(label, value) {
  label.textContent = '@' + value;
  label.classList.toggle('member-id', value.length > 16);
  label.title = label.textContent;
}
function handle(person) {
  const label = el('bdi');
  label.dataset.handleId = person.id;
  drawHandle(label, active?.handles?.get(person.id) || publicID(person));
  return label;
}
function displayName(person) {
  const who = el('span', 'who');
  who.append(nameLabel(person), handle(person));
  return who;
}
function nameLabel(person) {
  const label = el('strong', '', active?.names?.get(person.id) || person.display_name);
  label.dataset.displayId = person.id;
  return label;
}

function button(label, cls, fn) {
  const b = el('button', cls, label);
  b.type = 'button';
  b.onclick = () => run(fn, b);
  return b;
}

const reducedInkMotion = matchMedia('(prefers-reduced-motion: reduce)');
function inkMotion(node, frames, duration) {
  if (!node?.isConnected || document.hidden || reducedInkMotion.matches || !node.animate) return;
  return node.animate(frames, { duration, easing: 'cubic-bezier(.2,.78,.25,1)' });
}
const inkPulses = new WeakMap();
function pulseInk(node) {
  inkPulses.get(node)?.cancel();
  const motion = inkMotion(node, [{ scale: '.92' }, { scale: '1.10', offset: .55 }, { scale: '1' }], 208);
  if (motion) inkPulses.set(node, motion);
}

function clearNotice() {
  clearTimeout(timer);
  $('alert').hidden = true;
  $('alert').textContent = '';
}

function notice(text) {
  if (!me) return;
  clearTimeout(timer);
  $('alert').textContent = text;
  $('alert').hidden = false;
  timer = setTimeout(() => { $('alert').hidden = true; }, 7000);
}

const errors = {
  UNAUTHORIZED: 'ログインし直してください。',
  REAUTH_REQUIRED: 'パスキーの変更には本人確認が必要です。ログアウトして、再度ログインしてください。',
  STORAGE_FULL: '保存容量の上限に達しました。管理画面からログを書き出してください。',
  FORBIDDEN: 'この操作は許可されていません。',
  RATE_LIMITED: '試行回数が上限に達しました。時間をおいてお試しください。',
  INVALID_INPUT: '入力内容を確認してください。',
  TOO_LONG: '文字数が上限を超えています。',
  UPLOAD_EXPIRED: '添付の保管期限が切れました。もう一度送信してください。',
  CONFLICT: '登録済みのIDか、状態が変更されています。更新して確認してください。',
  NOT_FOUND: '対象が見つかりません。更新してください。',
  UNAVAILABLE: 'サーバーの設定または稼働状況を確認してください。'
};

// Reuse only revalidated snapshots. Keep mutable reaction and deletion
// updates in the view, never in the serialized page retained by this tab.
const pageCache = new Map(), fileCache = new Map();
let cacheEpoch = 0;
function dropCache() {
  ++cacheEpoch;
  pageCache.clear();
  fileCache.clear();
}
function viewer() {
  return { id: me.id, role: me.role, generation: me.generation };
}
function rememberPrivate(cache, key, value, size, budget) {
  cache.delete(key);
  cache.set(key, { ...value, size });
  let used = 0;
  for (const item of cache.values()) used += item.size;
  while (used > budget || cache.size > 64) {
    const oldest = cache.keys().next().value;
    used -= cache.get(oldest).size;
    cache.delete(oldest);
  }
}

async function readPage(args) {
  const key = JSON.stringify(args);
  const saved = pageCache.get(key), epoch = cacheEpoch;
  const result = await api('chat_read', {
    ...args, cache: { ...viewer(), revision: saved?.revision }
  });
  if (epoch !== cacheEpoch) throw new Error('expired');
  if (result.not_modified === true) {
    if (!saved || saved.revision !== result.revision) throw new Error('revision');
    pageCache.delete(key);
    pageCache.set(key, saved);
    return JSON.parse(saved.text);
  }
  validatePage(result, args.room_id, args.after_seq, args.before_seq);
  if (/^[a-f0-9]{64}$/.test(result.revision)) {
    const text = JSON.stringify(result);
    const seqs = result.messages.filter(m => m.kind === 'text').flatMap(m => [m.seq, m.reference?.seq]);
    rememberPrivate(pageCache, key, { text, seqs, revision: result.revision }, text.length * 2, 2 * 1024 * 1024);
  }
  return result;
}

// The preference alone is durable. A lock-enabled browser must present
// both its HttpOnly cookie and a per-document key from the verified login.
const lockPreference = 'rondclave.returnLock';
const lockControl = $('return-lock');
let lockEnabled = false, changingLock = false, screenKey = '', reopen;
try { lockEnabled = localStorage.getItem(lockPreference) === 'on'; }
catch { lockControl.disabled = true; }
function renderLock() { lockControl.value = lockEnabled ? 'on' : 'off'; }
function acceptScreenKey(result, enabled) {
  if (enabled && !/^[a-f0-9]{64}$/.test(result?.screen_key)) throw new Error('lock');
  screenKey = enabled ? result.screen_key : '';
  delete result.screen_key;
}

function api(op, data = {}) { return request('/api/' + op, data); }
async function request(path, data, { checkSessionOnDenied = false } = {}) {
  const session = sessionVersion;
  const proof = screenKey;
  if (changingLock && path !== '/api/session_lock') throw new Error('rekey');
  const headers = { 'Content-Type': 'application/json' };
  if (proof && !path.startsWith('/auth/sso/')) headers['X-Rondclave-Screen'] = proof;
  if (path === '/auth/finish' && lockEnabled) data = { ...data, lock_on_return: true };
  const abort = new AbortController();
  requests.add(abort);
  const timeout = setTimeout(() => abort.abort(), 20000);
  try {
    const res = await fetch(path, {
      method: 'POST', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
      headers, body: JSON.stringify(data), signal: abort.signal
    });
    if (session !== sessionVersion || proof !== screenKey) throw new Error('expired');
    if (res.status === 401 && me) {
      // A failed assertion/attestation can be refused independently of the
      // signed-in session. Probe the session before closing Settings/drafts.
      if (checkSessionOnDenied) {
        await api('chat_whoami');
        if (session !== sessionVersion || proof !== screenKey) throw new Error('expired');
      } else {
        endSession('セッションが切れました。再度ログインしてください。');
        throw new Error('expired');
      }
    }
    const out = await res.json();
    if (session !== sessionVersion || proof !== screenKey) throw new Error('expired');
    if (!res.ok || out?.error) {
      const code = out?.error?.code;
      if ((data?.cache || data?.viewer) && (res.status === 403 || res.status === 404 || code === 'ACCESS_CHANGED')) {
        // Don't wait for a second, possibly offline, refresh to hide a
        // revoked grant. The generation changes even on a rapid re-invite.
        if (code === 'ACCESS_CHANGED') {
          ++sessionVersion;
          ++syncVersion;
          for (const req of requests) req.abort();
          roomManagement.reset();
          discardAccess(rooms, true);
          rooms = [];
          drawRooms();
        } else dropCache();
        invalidate(0);
      }
      throw Object.assign(new Error(errors[code] || 'サーバーで処理できませんでした。更新して確認してください。'), { code, status: res.status });
    }
    if (path === '/auth/finish' && out.status === 'signed_in') {
      acceptScreenKey(out, lockEnabled);
      dropCache();
    }
    if (path === '/api/chat_whoami' && out && typeof out === 'object') {
      out.web_release = releaseFrom(res.headers.get('X-Rondclave-Release'));
    }
    return out;
  } finally { clearTimeout(timeout); requests.delete(abort); }
}

function explain(e) {
  return typeof e.code === 'string' ? e.message : '通信結果を確認できません。更新してからもう一度お試しください。';
}

async function run(fn, b) {
  const session = sessionVersion;
  if (b) b.disabled = true;
  try { await fn(); }
  catch (e) { if (session === sessionVersion) notice(explain(e)); }
  finally { if (b) b.disabled = false; }
}

// A timeout, an older poll or an incomplete response must never be presented
// as confirmation of a stop. When uncertain, only a stop (not a resume) is safe.
function controlNote(text) {
  $('control-note').textContent = text;
  $('control-note').hidden = !text;
}

function unknownControl() {
  if (!me) return;
  controlKnown = false;
  clearNotice();
  $('status').textContent = isOwner() ? '未確認' : 'AI未確認';
  $('status').className = 'unknown';
  $('control').replaceChildren(icon('pause-icon'), 'AIを停止');
  $('control').classList.remove('resume');
  $('pause-info').textContent = 'AIの投稿状態を確認できません。';
  $('hint').textContent = 'AIの状態は未確認です';
  controlNote('AIの停止状態は未確認です。接続を確認し、更新してください。');
}

function storageSize(bytes) {
  if (bytes < 1024) return bytes + ' B';
  const unit = bytes < 1024 ** 2 ? 1 : bytes < 1024 ** 3 ? 2 : 3;
  return (bytes / 1024 ** unit).toLocaleString('ja-JP', {maximumFractionDigits: 1}) +
    ' ' + ['B', 'KiB', 'MiB', 'GiB'][unit];
}

function showControl(state) {
  if (!Number.isSafeInteger(state?.epoch) || state.epoch < 0 ||
      (control && control.epoch === state.epoch && control.manual !== state.manual) ||
      typeof state.manual !== 'boolean' || typeof state.quota !== 'boolean' ||
      state.paused !== (state.manual || state.quota || !!state.storage_full) ||
      (control && state.epoch < control.epoch)) throw new Error('control');
  control = state;
  controlKnown = true;
  const restricted = state.quota || state.storage_full;
  $('control').replaceChildren(icon(state.manual ? 'play-icon' : 'pause-icon'), restricted
    ? (state.manual ? '手動解除' : '手動停止')
    : (state.manual ? 'AIを再開' : 'AIを停止'));
  $('control').classList.toggle('resume', state.manual);
  $('status').className = state.paused ? 'paused' : '';
  const stateLabel = state.storage_full ? '容量上限' : state.quota ? '枠保護中' : state.manual ? '停止中' : '投稿可';
  $('status').textContent = isOwner() ? stateLabel : 'AI' + stateLabel;
  $('pause-info').textContent = (state.manual ? '手動停止中。' : state.paused ? '保護のため停止中。' : '投稿可') +
    (state.quota ? ' 無料枠の更新は日本時間9時です。' : '') +
    (state.storage_full ? ' 手動解除しても容量制限は続きます。' : state.paused ? ' オーナーは投稿できます。' : '');
  const usage = state.guard
    ? '推定書き込み：' + state.estimated_writes.toLocaleString('ja-JP') + ' / 停止目安 ' +
      state.guard.toLocaleString('ja-JP') + ' 行（日本時間9時更新）'
    : '無料枠保護：オフ';
  $('usage').textContent = usage;
  if (Number.isFinite(state.storage_bytes) && state.storage_limit) {
    const size = el('span', 'storage', '保存量：' + storageSize(state.storage_bytes) +
      ' / 停止目安 ' + storageSize(state.storage_limit));
    size.title = state.storage_bytes.toLocaleString('ja-JP') + ' / ' + state.storage_limit.toLocaleString('ja-JP') + ' B';
    $('usage').append(size);
  }
  $('hint').textContent = state.storage_full ? '容量上限・新規投稿不可' : state.paused ? 'AI停止中' : '';
  const alerts = [];
  if (requestedPause !== undefined) {
    if (requestedPause !== state.manual) {
      alerts.push(requestedPause ? '手動停止は反映されていません。' : '停止解除は反映されていません。');
    } else {
      requestedPause = undefined;
      notice(state.manual ? 'AIの手動停止を確認しました。' :
        restricted ? '手動停止を解除しました。保護による停止は継続中です。' : 'AIの投稿再開を確認しました。');
    }
  }
  if (state.storage_full) alerts.push('容量上限のため全員の新規投稿と部屋作成を停止中です。' +
    (isOwner() ? '管理からログを書き出してください。' : ''));
  controlNote(alerts.join(' '));
  if (active) updateComposer();
  updateCreate();
}

async function checkControl() {
  if (!me || controlBusy) return;
  const version = ++controlVersion;
  const badgeVersion = inboxVersion, profileRead = accountVersion;
  try {
    const state = await api('chat_whoami');
    if (version !== controlVersion) return;
    if (state?.id !== me?.id || state?.role !== me?.role) {
      return endSession('ログイン状態が変わりました。再度ログインしてください。');
    }
    if (profileRead === accountVersion) displayAccount(state);
    appUpdate.observe(state.web_release);
    showControl(state);
    if (isOwner() && badgeVersion === inboxVersion && !inbox.open && managePanel !== 'agents')
      showBadge(state.pending_count);
    return state;
  } catch {
    if (version === controlVersion) unknownControl();
  }
}

let lastTouchStop = -Infinity;
$('control').onclick = event => run(async () => {
  if (controlBusy || !isOwner()) return;
  const desired = !controlKnown || !control.manual;
  if (event.pointerType === 'touch' || event.sourceCapabilities?.firesTouchEvents) {
    // The first tap can finish before the second one lands on the new Resume.
    if (!desired && event.timeStamp - lastTouchStop < 550) return;
    if (desired) lastTouchStop = event.timeStamp;
  }
  controlBusy = true;
  ++controlVersion;
  clearNotice();
  requestedPause = desired;
  $('status').textContent = '確認中';
  $('status').className = 'unknown';
  controlNote('');
  try {
    const state = await api('admin_control', { paused: desired, epoch: control.epoch });
    if (state.manual !== desired) throw new Error('unconfirmed');
    showControl(state);
  } catch {
    unknownControl();
  } finally {
    controlBusy = false;
    if (!controlKnown) await checkControl();
  }
}, $('control'));

function clearToken() {
  $('token').value = '';
  $('token-heading').textContent = $('command').textContent = '';
  $('issued').querySelector('details').open = false;
  $('issued').hidden = true;
}

let managePanel, titleTimer, managementPageEntry;
const management = $('management'), createDialog = $('create-dialog');
const inbox = $('notifications');
const createMotion = sheetMotion($('create'), $('create-grip'), dismissCreate, {
  scroll: $('create'), shade: createDialog.querySelector('.layer-shade'), blocked: () => creating,
  origin: () => $('add-room')
});
const inboxMotion = sheetMotion($('inbox-card'), $('inbox-grip'), closeInbox, {
  scroll: $('inbox-scroll'), shade: $('inbox-shade'), anchor: inbox, origin: () => inboxTrigger
});

const manageMotion = sheetMotion($('manage-card'), $('manage-grip'), closeManagement, {
  scroll: $('manage-card'), shade: management.querySelector('.layer-shade'), origin: () => $('sidebar-manage'),
  canBack: () => !!managePanel && managePanel !== 'settings' && !settingsBack.settling,
  back: {
    preview: distance => settingsBack.reveal(distance),
    settle: accepted => settingsBack.settle(accepted)
  }
});

// Sheets and rooms are in-page state. There is no synthetic navigation
// entry to pop back to the welcome screen, or to recreate a closed dialog.
function bindLayer(dialog, dismiss) {
  let outside;
  dialog.oncancel = e => { e.preventDefault(); dismiss(); };
  dialog.onpointerdown = e => { outside = e.target === dialog; };
  dialog.onclick = e => { if (outside && e.target === dialog) dismiss(); };
}
function placeAlert() {
  const target = inbox.open ? 'inbox-grip' : management.open ? 'manage-grip' :
    createDialog.open ? 'create-grip' : 'control-note';
  $(target).after($('alert'));
}
const settingsPages = {
  settings: { title: '設定' },
  agents: { title: '参加者', trigger: 'manage-people', owner: true },
  'settings-security': { title: 'パスキーとロック', trigger: 'open-settings-security' },
  'settings-archive': { title: 'アーカイブ', trigger: 'open-settings-archive', owner: true },
  'settings-data': { title: 'ログとAI投稿', trigger: 'open-settings-data', owner: true }
};
const settingsHeading = installSettingsHeading();
function installSettingsHeading() {
  const heading = $('settings-title'), label = $('settings-title-label');
  let layers;
  function reset() {
    if (!layers) return;
    for (const [node, animation] of layers.ink) {
      animation.onfinish = null;
      animation.cancel();
      node.remove();
    }
    layers = null;
    heading.removeAttribute('data-animating');
  }
  function stage(next, duration) {
    if (reducedInkMotion.matches || document.hidden || !heading.animate) return reset();
    // Reversing a quick tap should start with the ink that is actually on
    // screen, not jump to an intermediate label that hadn't appeared yet.
    let previous = label.textContent, alpha = 1, edge = '0% 0%';
    if (layers) {
      const painted = layers.ink.map(([node]) => {
        const css = getComputedStyle(node);
        return { text: node.textContent, alpha: Number(css.opacity), edge: css.maskPosition };
      }).sort((a, b) => b.alpha - a.alpha)[0];
      previous = painted.text;
      alpha = painted.alpha;
      edge = painted.edge;
    }
    reset();
    if (previous === next && alpha > .97) return;
    const makeInk = text => {
      const ink = el('span', 'settings-title-ink', text);
      ink.setAttribute('aria-hidden', 'true');
      heading.append(ink);
      return ink;
    };
    const timing = { duration, fill: 'both' }, ink = [];
    if (previous !== next) {
      const from = makeInk(previous);
      ink.push([from, from.animate([
        { opacity: alpha, maskPosition: edge, easing: 'ease-out' },
        { opacity: 0, maskPosition: edge, offset: .44 },
        { opacity: 0, maskPosition: edge }
      ], timing)]);
    }
    // A brief leading-edge reveal, not per-character animation. Accents and
    // whole Japanese glyphs are ordinary text at the end, in the same place.
    const to = makeInk(next);
    const wet = '80% 0%', dry = '0% 0%';
    const incoming = to.animate([
      previous === next
        ? { opacity: alpha, maskPosition: edge, easing: 'ease-out' }
        : { opacity: 0, maskPosition: wet },
      ...(previous === next ? [] : [
        { opacity: 0, maskPosition: wet, offset: .24, easing: 'cubic-bezier(.22,.74,.26,1)' }
      ]),
      { opacity: 1, maskPosition: dry }
    ], timing);
    ink.push([to, incoming]);
    layers = { next, ink, incoming };
    heading.setAttribute('data-animating', '');
    incoming.onfinish = () => { if (next === label.textContent) reset(); };
  }
  function set(next, animate) {
    if (animate) stage(next, 218);
    label.textContent = next;
    if (layers && (layers.next !== next || layers.incoming.playState === 'finished')) reset();
  }
  reducedInkMotion.addEventListener('change', reset);
  document.addEventListener('visibilitychange', () => { if (document.hidden) reset(); });
  return { set, stage, reset, cancelPreview() { if (layers && layers.next !== label.textContent) reset(); } };
}
// Keep the outgoing child mounted and interactive until the swipe owns
// the gesture. Then show the inert parent underneath it, without changing
// the current page or its focus until the turn finishes.
const settingsBack = installSettingsBack();
function installSettingsBack() {
  const pages = $('settings-pages'), parent = $('settings');
  let child, outgoing, incoming, progress = 0;
  function cleanup() {
    if (!child) return;
    if (outgoing) outgoing.onfinish = null;
    outgoing?.cancel();
    incoming?.cancel();
    outgoing = incoming = null;
    child.removeAttribute('data-settings-sliding');
    child.style.removeProperty('translate');
    parent.style.removeProperty('translate');
    parent.style.removeProperty('opacity');
    parent.hidden = managePanel !== 'settings';
    parent.inert = false;
    parent.removeAttribute('aria-hidden');
    pages.removeAttribute('data-settings-settling');
    settingsHeading.cancelPreview();
    child = null;
    progress = 0;
  }
  function frames(value) {
    return [
      { translate: value * 100 + '% 0' },
      { translate: (value - 1) * 17 + '% 0', opacity: .82 + .18 * value }
    ];
  }
  function reveal(distance) {
    if (reducedInkMotion.matches || !pages.animate || !pages.clientWidth || outgoing) return;
    if (!child) {
      child = $(managePanel);
      managementPageEntry?.cancel();
      child.setAttribute('data-settings-sliding', '');
      parent.inert = true;
      parent.setAttribute('aria-hidden', 'true');
      parent.hidden = false;
    }
    progress = Math.max(0, Math.min(1, distance / pages.clientWidth));
    const [front, under] = frames(progress);
    Object.assign(child.style, front);
    Object.assign(parent.style, under);
  }
  function settle(accepted) {
    const end = accepted ? 1 : 0;
    function done() {
      cleanup();
      if (accepted) showManagement('settings', undefined, false);
    }
    if (!child || reducedInkMotion.matches || document.hidden || end === progress) return done();
    const startFrames = frames(progress), endFrames = frames(end);
    pages.setAttribute('data-settings-settling', '');
    const timing = { duration: 110 + 170 * Math.abs(end - progress),
      easing: 'cubic-bezier(.2,.78,.26,1)', fill: 'forwards' };
    if (accepted) settingsHeading.stage(settingsPages.settings.title, timing.duration);
    outgoing = child.animate([startFrames[0], endFrames[0]], timing);
    incoming = parent.animate([startFrames[1], endFrames[1]], timing);
    outgoing.onfinish = done;
  }
  phone.addEventListener('change', cleanup);
  document.addEventListener('visibilitychange', () => { if (document.hidden) cleanup(); });
  return { reveal, settle, reset: cleanup, get settling() { return !!outgoing; } };
}
function leaveManagementPage() {
  if (managePanel === 'agents') { clearToken(); clearInvite(); clearAccess(); }
  else if (managePanel === 'settings') { resetProfileForm(); closeProfileEditor(); }
  else if (managePanel === 'settings-archive') roomManagement.leaveArchive();
}
function showManagement(next, toolbarSource, animateEntry = true) {
  const page = settingsPages[next];
  if (!me || !page || (page.owner && !isOwner()) || manageMotion.closing || managePanel === next) return;
  settingsBack.reset();
  managementPageEntry?.cancel();
  ++pageVersion;
  const previous = managePanel, returning = next === 'settings' && !!previous;
  leaveManagementPage();
  managePanel = next;
  $('manage-back').hidden = next === 'settings';
  const title = $('settings-title');
  settingsHeading.set(page.title, !!previous && management.open && animateEntry);
  Object.keys(settingsPages).forEach(id => { $(id).hidden = id !== next; });
  const content = $(next).querySelector('.content');
  clearNotice();
  if (!returning) content.scrollTop = 0;
  if (!management.open) {
    management.showModal();
    placeAlert();
    manageMotion.open(toolbarSource);
  } else {
    if (returning) {
      const trigger = $(settingsPages[previous].trigger);
      (trigger?.getClientRects().length ? trigger : title).focus();
    } else title.focus({ preventScroll: true });
    if (animateEntry) managementPageEntry = inkMotion(content,
      [{ translate: returning ? '-22px 0' : '22px 0', opacity: .36 }, { translate: '0 0', opacity: 1 }], 210);
  }
  if (next === 'agents') void run(loadAgents);
  else if (next === 'settings-security') void loadKeys();
  else if (next === 'settings-archive') void roomManagement.loadArchived();
}
function clearManagement() {
  settingsBack.reset();
  settingsHeading.reset();
  managementPageEntry?.cancel();
  manageMotion.reset();
  if (!managePanel) return;
  ++pageVersion;
  leaveManagementPage();
  managePanel = null;
  management.close();
  Object.keys(settingsPages).forEach(id => { $(id).hidden = true; });
  clearNotice();
  placeAlert();
}
function closeManagement() {
  settingsBack.reset();
  manageMotion.close(() => {
    clearManagement();
    if (active) void run(() => mark(active));
  });
}
bindLayer(management, closeManagement);
management.oncancel = e => {
  e.preventDefault();
  if (managePanel && managePanel !== 'settings') showManagement('settings');
  else closeManagement();
};
bindLayer(createDialog, dismissCreate);
bindLayer(inbox, closeInbox);
$('close-manage').onclick = closeManagement;
$('manage-back').onclick = () => showManagement('settings');

// One seam and one easing curve for the three adjacent faces:
// sidebar → conversation → room information. The feed stays mounted.
function boardFace(value) {
  const roll = !reducedInkMotion.matches && !document.documentElement.hasAttribute('data-typing');
  return { transform: 'translateX(' + value * 100 + '%) perspective(1050px) rotateY(' +
    (roll ? value * 54 : 0) + 'deg)' };
}
function boardTiming(distance) {
  return { duration: 318 * Math.abs(distance), easing: 'cubic-bezier(.21,.74,.22,1)' };
}
const roomInfo = installRoomInfo();
function installRoomInfo() {
  const chat = document.querySelector('#split main'), info = $('room-info');
  const opener = $('peek-mobile'), back = $('close-info');
  let progress = 0, motion, under;
  function reveal(value) {
    progress = Math.min(1, Math.max(0, value));
    if (info.hidden) {
      info.hidden = false;
      info.inert = true;
      info.scrollTop = 0;
      chat.dataset.turning = '';
      loadRoomParticipants();
    }
    chat.removeAttribute('data-covered');
    Object.assign(info.style, boardFace(1 - progress));
    Object.assign(chat.style, boardFace(-progress));
  }
  function reset() {
    if (info.hidden) return;
    motion?.cancel();
    under?.cancel();
    motion = under = null;
    progress = 0;
    chat.inert = false;
    chat.removeAttribute('data-turning');
    chat.removeAttribute('data-covered');
    chat.style.removeProperty('transform');
    info.style.removeProperty('transform');
    info.hidden = true;
    opener.setAttribute('aria-expanded', 'false');
    closeRoomEditor();
    $('participant-change').textContent = '';
    clearRoomParticipants();
    scheduleReads();
  }
  function settle(open) {
    if (!active || active.archive || (!open && info.hidden)) return;
    if (motion) { motion.cancel(); under.cancel(); }
    const from = progress;
    reveal(open ? 1 : 0);
    chat.inert = true;
    info.inert = !open;
    opener.setAttribute('aria-expanded', String(open));
    if (open) back.focus({ preventScroll: true });
    function done() {
      motion = under = null;
      if (open) {
        // No lingering transformed stacking context on either settled face.
        chat.setAttribute('data-covered', '');
        chat.style.removeProperty('transform');
        info.style.removeProperty('transform');
      } else {
        reset();
        opener.focus({ preventScroll: true });
        if (active) void run(() => mark(active));
      }
    }
    if (reducedInkMotion.matches || !info.animate || progress === from) return done();
    const timing = boardTiming(progress - from);
    motion = info.animate([boardFace(1 - from), boardFace(1 - progress)], timing);
    under = chat.animate([boardFace(-from), boardFace(-progress)], timing);
    const turn = motion;
    motion.onfinish = () => { if (turn === motion) done(); };
  }
  opener.onclick = () => {
    if (!active || active.archive || !info.hidden || document.querySelector('dialog[open]')) return;
    closeActions();
    closeMentions();
    dismissSwipe();
    settle(true);
  };
  back.onclick = () => settle(false);
  return { reset, reveal, settle, get visible() { return !info.hidden; }, get turning() { return !!motion; } };
}

function navigate(next, room, seq, { keepDrawer = false } = {}) {
  const stayInDrawer = keepDrawer && (next === 'room' || next === 'welcome') && $('room-drawer').open;
  clearTimeout(titleTimer);
  $('title').removeAttribute('data-faded');
  if (next === 'room') titleTimer = setTimeout(() => $('title').setAttribute('data-faded', ''), 5000);
  roomManagement.close(false);
  const fromDrawer = !stayInDrawer && roomDrawer.reset();
  ++pageVersion;
  postDeletion.reset();
  closeEmojiDialog(active);
  dismissSwipe();
  stopReplyGesture();
  clearReplyAlignment();
  window.RondclaveMedia?.close();
  closeAttachmentMenu();
  closeMentions();
  releasePreviews(active);
  if (active) {
    $('messages').replaceChildren();
    $('reply-label').replaceChildren();
  }
  const draft = active?.archive ? null : active?.draft;
  if (draft && !draft.body && !draft.reply && !draft.quote && !draft.files.length && !draft.attempt) drafts.delete(active.id);
  page = next;
  active = null;
  $('archive-return').hidden = true;
  $('open-drawer').hidden = false;
  $('peek-mobile').hidden = false;
  $('speaker-history').open = false;
  $('speaker-history').hidden = true;
  roomInfo.reset();
  $('split').dataset.page = next;
  all('main > section').forEach(s => { s.hidden = s.id !== next; });
  if (!stayInDrawer && phone.matches && next !== 'welcome' && !$('create').hidden) editRoom(false);
  drawRooms();
  if (next === 'search') $('query').focus();
  else if (fromDrawer && next !== 'room') $(next).querySelector('h1').focus({ preventScroll: true });
}

$('home').onclick = () => {
  if (page === 'welcome') return roomDrawer.close();
  navigate('welcome');
};
$('bell').onclick = $('review-invites').onclick = openInbox;
function toolbarPress(button) {
  // Capture the point of contact before an expanded search field retracts.
  const source = button.getBoundingClientRect();
  setSidebarSearch(false);
  button.focus({ preventScroll: true });
  return source;
}
all('#sidebar [data-open]').forEach(b => {
  b.onclick = () => showManagement(b.dataset.open, toolbarPress(b));
});
for (const [id, { trigger }] of Object.entries(settingsPages)) {
  if (trigger) $(trigger).onclick = () => showManagement(id);
}
$('drawer-fold').onclick = () => roomDrawer.close();

const sidebar = $('sidebar'), searchTray = $('sidebar-search'), searchToggle = $('sidebar-search-toggle');
const sidebarFilter = $('filter');
function setSidebarSearch(open, returnFocus = false) {
  const changed = open !== sidebar.hasAttribute('data-searching');
  if (!changed && !open) return;
  sidebar.toggleAttribute('data-searching', open);
  searchToggle.setAttribute('aria-expanded', String(open));
  searchToggle.setAttribute('aria-label', open ? '検索を閉じる' : '検索');
  searchToggle.title = open ? '検索を閉じる' : '検索（⌘ / Ctrl + K）';
  if (!open && searchTray.contains(document.activeElement)) document.activeElement.blur();
  searchTray.inert = !open;
  if (open) {
    // Remain synchronous with the tap to allow iOS to show its keyboard.
    sidebarFilter.focus({ preventScroll: true });
  } else {
    if (returnFocus) searchToggle.focus({ preventScroll: true });
    sidebarFilter.value = '';
    sidebarFilter.dispatchEvent(new Event('input', { bubbles: true }));
  }
}
// Keep a pressed button under the pointer until click captures its position.
// Otherwise blur can move the button away or make the loupe reopen search.
$('sidebar-tools').addEventListener('mousedown', e => {
  if (e.button === 0 && document.activeElement === sidebarFilter && e.target.closest('button')) e.preventDefault();
});
sidebarFilter.addEventListener('blur', () => {
  if (!sidebarFilter.value.trim()) setSidebarSearch(false);
});
searchToggle.onclick = () => {
  const open = !sidebar.hasAttribute('data-searching');
  setSidebarSearch(open, !open);
};
$('filter-form').addEventListener('submit', e => e.preventDefault());
$('room-drawer').addEventListener('close', () => {
  if (!$('room-drawer').open) setSidebarSearch(false);
});
document.addEventListener('keydown', e => {
  if (!me || e.isComposing || composing || e.defaultPrevented) return;
  if (e.key === 'Escape' && sidebar.hasAttribute('data-searching') &&
      !document.querySelector('dialog[open]:not(#room-drawer)')) {
    e.preventDefault();
    return setSidebarSearch(false, true);
  }
  if (!roomInfo.visible && (e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k' &&
      !document.querySelector('dialog[open]:not(#room-drawer)')) {
    e.preventDefault();
    if (phone.matches && !$('room-drawer').open) $('open-drawer').click();
    if (!phone.matches || $('room-drawer').open) setSidebarSearch(true);
    return;
  }
  if (document.querySelector('dialog[open]')) return;
  if (e.key === 'Escape') {
    if (!attachmentMenu.hidden) {
      e.preventDefault();
      return closeAttachmentMenu(true);
    }
    if (candidates.length) closeMentions();
    else if (swipe) dismissSwipe();
    else if (document.querySelector('.action-menu')) closeActions(true);
    else if (roomEdit) closeRoomEditor(true);
    else if (roomInfo.visible) roomInfo.settle(false);
    else if (active?.archive) {
      // Without consuming Escape, its native cancel can hit the dialog
      // this same keystroke just reopened.
      e.preventDefault();
      backToArchive(active);
    } else if (!$('create').hidden) dismissCreate();
    else if (document.activeElement.matches('input,textarea')) document.activeElement.blur();
  }
});
// No session credentials or drafts in web storage. Clear even a suspended
// history entry (bfcache), and reject responses from the previous session.
function endSession(message = '') {
  reopen = undefined;
  roomManagement.reset();
  closeEmojiDialog(active);
  clearInbox();
  clearManagement();
  stopLive();
  screenKey = '';
  dropCache();
  ++sessionVersion;
  ++syncVersion;
  ++rosterVersion;
  ++controlVersion;
  for (const request of requests) request.abort();
  requests.clear();
  me = control = active = createAttempt = requestedPause = undefined;
  ++rosterGeneration;
  roster = null;
  resetProfileForm();
  visiblePortraits.disconnect();
  profiles.clear();
  all('.profile-image').forEach(image => image.remove());
  $('avatar-current').replaceChildren();
  delete $('identity').querySelector('.avatar').dataset.avatarId;
  for (const url of objectURLs) release(url);
  controlBusy = controlKnown = creating = false;
  drafts.clear();
  rooms = [];
  clearNotice();
  controlNote('');
  clearToken();
  clearAccess();
  appUpdate.reset();
  showBadge(0);
  setSidebarSearch(false);
  ++keyVersion;
  for (const form of all('form')) form.reset();
  roomHint();
  for (const id of ['title', 'description', 'messages', 'reply-label', 'results', 'identity-name', 'identity-id',
    'context-name', 'context-visibility', 'context-author', 'context-topic', 'context-date', 'speakers', 'speaker-count', 'turn-segments', 'turn-count',
    'search-info', 'roster', 'identity-role', 'usage', 'pause-info', 'draft-files', 'file-error']) $(id).replaceChildren();
  editRoom(false);
  navigate('welcome');
  $('app').hidden = true;
  $('gate').hidden = false;
  delete $('app').dataset.role;
  auth.clear(message);
}
// Treat a transition to hidden as the boundary, never a transient blur
// from the keyboard, a permission prompt, or focusing a different control.
// Retain only unsent text in a tab-local closure across an app switch.
// Never retain a send attempt, attachment, quoted message, or session key.
function returnTarget() {
  const { id, role, generation } = viewer();
  const roomId = active.id;
  let text = active.loaded && canWrite(active.room) && !active.draft.sending &&
    !active.draft.attempt ? active.draft.body : '';
  const sameViewer = () => screenKey && !document.hidden && me?.id === id &&
    me.role === role && Number.isSafeInteger(generation) && me.generation === generation;
  return {
    forgetText() { text = ''; },
    async open() {
      if (active || page !== 'welcome' || !sameViewer()) return;
      const room = rooms.find(r => r.id === roomId);
      if (!room) return;
      const session = sessionVersion;
      const loading = openRoom(room);
      const view = active;
      await loading;
      // A new signed-in session, room list and authorized page are required.
      // Don't replace anything the user started typing during a slow read.
      if (session !== sessionVersion || !sameViewer() || !view?.loaded || view !== active ||
          view.id !== roomId || !canWrite(view.room) || view.draft.sending || view.draft.attempt ||
          $('body').value || !text) return;
      $('body').value = text;
      updateComposer();
    }
  };
}
function leaveScreen() {
  const target = me ? active && returnTarget() : reopen;
  $('app').hidden = true;
  endSession('ロック中です。パスキーで解除してください。');
  reopen = target;
}
document.addEventListener('visibilitychange', () => {
  if (document.hidden && (lockEnabled || changingLock) && (me || screenKey)) leaveScreen();
}, true);
window.addEventListener('pagehide', () => {
  if (lockEnabled || changingLock) {
    leaveScreen();
    reopen?.forgetText();
  } else endSession();
});
window.addEventListener('pageshow', e => { if (e.persisted) void start(); });

function drawRooms() {
  if (roomOrder.deferDraw(rooms)) return;
  const list = $('rooms');
  const focus = document.activeElement?.closest('.room-tile');
  const focusId = focus?.dataset.roomId;
  const focusType = document.activeElement?.closest('.room-order, .room-order-options') ? '.room-order' :
    document.activeElement?.matches('.room-more') ? '.room-more' : '.room-link';
  list.replaceChildren();
  $('room-count').textContent = rooms.length;
  const selector = $('export-room'), previous = selector.value;
  selector.replaceChildren(...rooms.map(r => new Option(r.name, r.id)));
  if (rooms.some(r => r.id === previous)) selector.value = previous;
  $('markdown').disabled = !rooms.length || selector.disabled;
  if (!rooms.length) list.append(el('p', '', 'まだ部屋がありません。'));
  const ordered = roomOrder.display(rooms);
  for (const [index, room] of ordered.entries()) {
    const b = roomDrawer.link('room-link', room);
    const number = el('span', 'folio', String(index + 1).padStart(2, '0'));
    number.setAttribute('aria-hidden', 'true');
    if (room.pinned === true) {
      b.dataset.pinned = '';
      number.replaceChildren(icon('pin-icon'));
    }
    b.dataset.visibility = room.visibility;
    b.title = scope(room) + '・' + room.name + (canWrite(room) ? '' : '（閲覧のみ）');
    b.setAttribute('aria-label', b.title + (room.pinned ? '・ピン留め済み' : '') + (room.unread ? '・未読' + room.unread + '件' : ''));
    b.prepend(number);
    if (room.visibility === 'private') b.append(icon('lock-icon'));
    if (room.unread > 0) {
      const unread = el('span', 'room-unread');
      unread.setAttribute('aria-hidden', 'true');
      b.append(unread);
    }
    const tile = el('div', 'room-tile');
    tile.dataset.roomId = room.id;
    tile.append(b);
    const sameGroup = peer => peer && (peer.pinned === true) === (room.pinned === true);
    const neighbors = sameGroup(ordered[index - 1]) || sameGroup(ordered[index + 1]);
    if (neighbors) tile.append(roomOrder.handle(room, tile));
    if (roomManagement.available(room)) tile.append(roomManagement.menuButton(room));
    list.append(tile);
    if (room.id === focusId && !list.hidden) {
      (tile.querySelector(focusType) || b).focus({ preventScroll: true });
    }
  }
  roomManagement.reconcile();
}

// The Hub still owns visibility and the pinned groups. Store only ordering
// preferences for rooms already returned by that Hub, never room content.
const roomOrder = installRoomOrder();
function installRoomOrder() {
  const list = $('rooms'), panel = $('sidebar'), body = list.closest('.sidebar-body');
  const announcement = el('p', 'sr-only');
  announcement.setAttribute('role', 'status');
  list.after(announcement);
  let key, saved = {}, gesture, frame, pendingDraw = false, options, suppressed;

  function preferences() {
    const next = me ? 'rondclave.room-order.v1.' + me.id : undefined;
    if (next !== key) {
      key = next;
      saved = {};
      if (key) try { saved = JSON.parse(localStorage.getItem(key)) || {}; } catch {}
    }
    return saved;
  }
  function remember(next) {
    saved = next;
    if (key) try { localStorage.setItem(key, JSON.stringify(saved)); } catch {}
  }
  const group = room => room.pinned === true ? 'pinned' : 'regular';
  const tileGroup = tile => tile.querySelector('.room-link')?.hasAttribute('data-pinned') ? 'pinned' : 'regular';
  function orderedGroup(source, name) {
    const byID = new Map(source.filter(room => group(room) === name).map(room => [room.id, room]));
    const custom = preferences()[name], order = [];
    if (Array.isArray(custom)) for (const id of custom) {
      if (byID.has(id)) {
        order.push(byID.get(id));
        byID.delete(id);
      }
    }
    return order.concat([...byID.values()]);
  }
  function display(source) {
    dismissOptions();
    return [...orderedGroup(source, 'pinned'), ...orderedGroup(source, 'regular')];
  }
  function prune(source) {
    const old = preferences(), next = {};
    for (const name of ['pinned', 'regular']) {
      if (!Array.isArray(old[name])) continue;
      const ids = new Set(source.filter(room => group(room) === name).map(room => room.id));
      const order = old[name].filter(id => ids.delete(id));
      if (order.length) next[name] = order;
    }
    if (JSON.stringify(old) !== JSON.stringify(next)) remember(next);
  }
  function move(id, name, index) {
    const order = orderedGroup(rooms, name);
    const from = order.findIndex(room => room.id === id);
    if (from === -1 || from === index || index < 0 || index >= order.length) return;
    const [room] = order.splice(from, 1);
    order.splice(index, 0, room);
    remember({ ...preferences(), [name]: order.map(room => room.id) });
    drawRooms();
    announcement.textContent = room.name + 'を' + (index + 1) + '番目に移動しました。';
    document.activeElement?.closest('.room-order')?.scrollIntoView({ block: 'nearest' });
    return true;
  }
  function indicator(room, tile) {
    const b = el('button', 'plain room-order');
    b.type = 'button';
    b.title = 'ドラッグで並べ替え';
    b.setAttribute('aria-label', room.name + 'を並べ替え');
    b.setAttribute('aria-expanded', 'false');
    b.setAttribute('aria-keyshortcuts', 'ArrowUp ArrowDown');
    const grip = el('i', 'room-order-grip');
    grip.setAttribute('aria-hidden', 'true');
    b.append(grip);
    b.onpointerdown = e => {
      suppressed = undefined;
      if (!e.isPrimary || e.button !== 0 || document.documentElement.hasAttribute('data-zoomed') ||
          document.querySelector('dialog[open]:not(#room-drawer)') ||
          e.pointerType === 'touch' && !inAppSwipeArea(e.clientX, drawerEdgeInset())) return;
      if (options?.button !== b) dismissOptions();
      gesture = { b, tile, id: room.id, name: group(room), pointer: e.pointerId,
        startX: e.clientX, startY: e.clientY, x: e.clientX, y: e.clientY };
      try { b.setPointerCapture(e.pointerId); } catch {}
    };
    b.onlostpointercapture = e => { if (gesture?.pointer === e.pointerId) endDrag(); };
    b.oncontextmenu = e => e.preventDefault();
    b.onclick = e => {
      if (suppressed === room.id && e.detail) { suppressed = undefined; return; }
      if (options?.button === b) return dismissOptions(true);
      dismissOptions();
      const menu = el('div', 'room-order-options');
      menu.setAttribute('role', 'group');
      menu.setAttribute('aria-label', room.name + 'の移動');
      const name = group(room), order = orderedGroup(rooms, name);
      const at = order.findIndex(r => r.id === room.id);
      for (const delta of [-1, 1]) {
        const action = el('button', 'plain');
        action.type = 'button';
        action.setAttribute('aria-label', delta < 0 ? '上へ移動' : '下へ移動');
        action.title = action.getAttribute('aria-label');
        const arrow = icon('down-icon');
        if (delta < 0) arrow.classList.add('up');
        action.append(arrow);
        action.disabled = at + delta < 0 || at + delta >= order.length;
        action.onclick = () => move(room.id, name, at + delta);
        menu.append(action);
      }
      tile.append(menu);
      options = { menu, button: b };
      b.setAttribute('aria-expanded', 'true');
      if (!e.detail) menu.querySelector('button:not(:disabled)')?.focus();
    };
    b.onkeydown = e => {
      if (!['ArrowUp', 'ArrowDown'].includes(e.key) || e.altKey || e.ctrlKey || e.metaKey) return;
      e.preventDefault();
      const name = group(room), order = orderedGroup(rooms, name), at = order.findIndex(r => r.id === room.id);
      move(room.id, name, at + (e.key === 'ArrowUp' ? -1 : 1));
    };
    return b;
  }
  function dismissOptions(focus = false) {
    if (!options) return;
    const { menu, button } = options;
    menu.remove();
    button.setAttribute('aria-expanded', 'false');
    if (focus) button.focus({ preventScroll: true });
    options = undefined;
  }

  function target() {
    if (!gesture?.dragging) return;
    if (list.hidden || !gesture.tile.isConnected || !panel.getClientRects().length) return endDrag();
    const g = gesture, scroller = getComputedStyle(body).overflowY === 'visible' ? panel : body;
    const box = scroller.getBoundingClientRect();
    const { tiles, siblings } = g;
    if (siblings.length) {
      // Only scroll while the active group extends beyond this edge.
      const top = tiles[0].getBoundingClientRect().top, bottom = tiles.at(-1).getBoundingClientRect().bottom;
      if (g.x >= box.left && g.x <= box.right) {
        const factor = Math.max(-1, Math.min(1, g.y < box.top + 36 && top < box.top
          ? (g.y - box.top - 36) / 36 : g.y > box.bottom - 36 && bottom > box.bottom
            ? (g.y - box.bottom + 36) / 36 : 0));
        if (factor) scroller.scrollTop += factor * 16;
      }
      let left = 0, right = siblings.length;
      while (left < right) {
        const mid = (left + right) >>> 1, b = siblings[mid].getBoundingClientRect();
        if (g.y < b.top + b.height / 2) right = mid;
        else left = mid + 1;
      }
      g.index = left;
      const after = left === siblings.length;
      const mark = after ? siblings.at(-1) : siblings[left];
      const side = after ? 'after' : 'before';
      if (g.mark !== mark || mark.dataset.roomDrop !== side) {
        g.mark?.removeAttribute('data-room-drop');
        mark.dataset.roomDrop = side;
        g.mark = mark;
      }
    }
    frame = requestAnimationFrame(target);
  }
  function endDrag(commit = false) {
    if (!gesture) return;
    const g = gesture;
    gesture = undefined;
    cancelAnimationFrame(frame);
    g.mark?.removeAttribute('data-room-drop');
    g.tile.removeAttribute('data-room-dragging');
    if (g.dragging) suppressed = g.id;
    const flush = pendingDraw;
    pendingDraw = false;
    if (commit) {
      g.b.focus({ preventScroll: true });
      if (move(g.id, g.name, g.index)) return;
    }
    if (flush) drawRooms();
  }
  function deferDraw(source) {
    if (!gesture) return false;
    const next = new Map(source.map(room => [room.id, group(room)]));
    const tiles = [...list.querySelectorAll('.room-tile')];
    const sameRooms = !!me && !list.hidden && tiles.length === next.size &&
      tiles.every(tile => next.get(tile.dataset.roomId) === tileGroup(tile));
    if (sameRooms) { pendingDraw = true; return true; }
    pendingDraw = false;
    endDrag();
    return false;
  }
  document.addEventListener('pointerdown', e => {
    if (gesture && gesture.pointer !== e.pointerId) endDrag();
    if (!e.target.closest('.room-order,.room-order-options')) dismissOptions();
  }, true);
  document.addEventListener('focusin', e => {
    if (options && e.target !== options.button && !options.menu.contains(e.target)) dismissOptions();
  });
  document.addEventListener('pointermove', e => {
    const g = gesture;
    if (g?.pointer !== e.pointerId) return;
    g.x = e.clientX;
    g.y = e.clientY;
    if (!g.dragging) {
      const dx = Math.abs(g.x - g.startX), dy = Math.abs(g.y - g.startY);
      if (dx > 10 && dx > dy * 1.3) { suppressed = g.id; return endDrag(); }
      if (dy < 7) return;
      dismissOptions();
      g.tiles = [...list.querySelectorAll('.room-tile')].filter(tile => tileGroup(tile) === g.name);
      g.siblings = g.tiles.filter(tile => tile !== g.tile);
      g.dragging = true;
      g.tile.setAttribute('data-room-dragging', '');
      target();
    }
  });
  document.addEventListener('pointerup', e => {
    if (gesture?.pointer !== e.pointerId) return;
    const g = gesture, limit = panel.getBoundingClientRect();
    if (g.dragging) {
      g.y = e.clientY;
      g.x = e.clientX;
      cancelAnimationFrame(frame);
      target(); // Use the release position, not a stale animation frame.
    }
    endDrag(g.dragging && Number.isInteger(g.index) &&
      g.x >= limit.left && g.x <= limit.right && g.y >= limit.top && g.y <= limit.bottom);
  });
  document.addEventListener('pointercancel', e => { if (gesture?.pointer === e.pointerId) endDrag(); });
  document.addEventListener('keydown', e => {
    if (e.key !== 'Escape' || !options && !gesture) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    endDrag();
    dismissOptions(true);
  }, true);
  function reset() { endDrag(); dismissOptions(); }
  window.addEventListener('blur', reset);
  document.addEventListener('visibilitychange', reset);
  phone.addEventListener('change', reset);
  return { deferDraw, display, handle: indicator, prune, reset };
}

// The same proof-of-intent surface serves posts and rooms. The caller
// supplies the action; room deletion still requires a completed hold.
function deletionConfirmation(id, label) {
  const dialog = el('dialog', 'delete-confirm');
  dialog.id = id;
  const shade = el('div', 'delete-shade');
  shade.setAttribute('aria-hidden', 'true');
  const card = el('div', 'delete-card');
  const paper = el('div', 'delete-paper');
  const heading = el('header', 'delete-heading');
  const title = el('h2', '', label);
  title.id = id + '-title';
  heading.append(icon('delete-icon'), title);
  const subject = el('p', 'delete-subject');
  subject.id = id + '-subject';
  subject.dir = 'auto';
  const warning = el('p', 'delete-warning');
  warning.id = id + '-warning';
  const panel = el('div', 'delete-panel');
  const status = el('p', 'danger delete-status');
  status.setAttribute('role', 'status');
  status.hidden = true;
  paper.append(heading, subject, warning, panel, status);
  card.append(paper);
  dialog.append(shade, card);
  dialog.setAttribute('aria-labelledby', title.id);
  dialog.setAttribute('aria-describedby', subject.id + ' ' + warning.id);
  $('app').append(dialog);

  let source, closing = false, animations = [];
  const canAnimate = () => !document.hidden && !reducedInkMotion.matches && !!card.animate;
  function stop() {
    for (const a of animations) { a.onfinish = null; a.cancel(); }
    animations = [];
    card.removeAttribute('data-forming');
  }
  function show(target, caution, cancel, from) {
    subject.textContent = target;
    warning.textContent = caution;
    status.hidden = true;
    status.textContent = '';
    cancel.autofocus = true;
    dialog.showModal();
    cancel.focus({ preventScroll: true });
    source = from?.width > 0 && from?.height > 0 ? from : undefined;
    if (!canAnimate() || !source) return;
    const rect = card.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    // Reserve the top layer immediately, but don't accept a second tap on
    // compressed, still-invisible controls while they fly into position.
    card.setAttribute('data-forming', '');
    const flight = card.animate([
      { ...toolbarFrame(rect, source), backgroundColor: 'var(--red-dim)' },
      { ...toolbarFrame(rect, source, .74, .49), offset: .42 },
      { translate: '0 0', scale: '1', borderRadius: getComputedStyle(card).borderRadius,
        backgroundColor: getComputedStyle(card).backgroundColor }
    ], { duration: 364, easing: 'cubic-bezier(.23,.74,.24,1)', fill: 'backwards' });
    flight.onfinish = () => card.removeAttribute('data-forming');
    animations = [flight, paper.animate({ opacity: [0, 1] },
      { delay: 112, duration: 190, fill: 'backwards' }), shade.animate({ opacity: [0, 1] }, 220)];
  }
  function dismiss(done) {
    if (closing || !dialog.open) return;
    if (!canAnimate()) return done();
    closing = true;
    const css = getComputedStyle(card);
    const now = { translate: css.translate, scale: css.scale, opacity: css.opacity,
      borderRadius: css.borderRadius, backgroundColor: css.backgroundColor };
    const alpha = getComputedStyle(paper).opacity, dim = getComputedStyle(shade).opacity;
    stop();
    card.setAttribute('data-forming', '');
    const rect = card.getBoundingClientRect();
    const end = source && rect.width && rect.height
      ? { ...toolbarFrame(rect, source), opacity: .35, backgroundColor: 'var(--red-dim)' }
      : { translate: '0 6px', scale: '.94', opacity: 0 };
    const timing = { duration: 208, easing: 'cubic-bezier(.4,0,.66,.56)', fill: 'forwards' };
    const flight = card.animate([now, end], timing);
    animations = [flight, paper.animate({ opacity: [alpha, 0] }, { duration: 120, fill: 'forwards' }),
      shade.animate({ opacity: [dim, 0] }, timing)];
    flight.onfinish = done;
  }
  function close() {
    stop();
    source = undefined;
    closing = false;
    if (dialog.open) dialog.close();
    panel.replaceChildren();
    subject.textContent = warning.textContent = status.textContent = '';
    status.hidden = true;
    dialog.removeAttribute('aria-busy');
  }
  return { dialog, panel, status, show, dismiss, close, get closing() { return closing; } };
}

// Room actions are separate from opening a conversation. A known room ID is
// not permission; the Hub supplies capability flags and checks mutations again.
const roomManagement = installRoomManagement();
function installRoomManagement() {
  function surface(id) {
    const dialog = el('dialog', 'room-modal');
    dialog.id = id;
    const card = el('div', 'room-modal-card');
    const title = el('h2');
    title.id = id + '-title';
    title.tabIndex = -1;
    const panel = el('div', 'room-modal-body');
    const status = el('p', 'danger room-error');
    status.setAttribute('role', 'status');
    status.hidden = true;
    card.append(title, panel, status);
    dialog.setAttribute('aria-labelledby', title.id);
    dialog.append(card);
    $('app').append(dialog);
    return { dialog, card, title, panel, status };
  }
  const actions = surface('room-actions');
  const confirm = deletionConfirmation('room-confirm', '部屋を削除');
  const archiveTitle = $('settings-title');
  const archiveList = $('archived-rooms').querySelector('.archive-list');

  let context, busy = false, hold, press, ignoreClick;
  let archiveVersion = 0, archived = [], archiveFocus, archiveLoaded = false;
  const holdTime = 1050;

  function clearPress() {
    if (press) clearTimeout(press.timer);
    press = undefined;
  }
  function clearHold() {
    if (!hold) return;
    clearTimeout(hold.timer);
    hold.button.removeAttribute('data-holding');
    hold.button.removeAttribute('data-held');
    hold.feedback.textContent = '';
    hold = undefined;
  }
  function restoreFocus(target) {
    if (!target) return;
    const {id, origin, room} = target;
    const tile = [...all('.room-tile')].find(row => row.dataset.roomId === id);
    const preferred = origin?.isConnected ? origin :
      origin?.matches('.room-link') && tile ? tile.querySelector('.room-link') :
        [...all('.room-tile [data-room-action]')].find(b => b.dataset.roomAction === id);
    (preferred?.getClientRects().length ? preferred : room.archived ? archiveTitle :
      $('room-drawer').open ? $('drawer-fold') || $('sidebar').querySelector('.sidebar-head') :
      $('sidebar-manage')?.getClientRects().length ? $('sidebar-manage') : $('open-drawer'))
      ?.focus({ preventScroll: true });
  }
  function close(restore = true, force = false) {
    if (busy && !force) return;
    clearHold();
    clearPress();
    const target = context;
    resetMenu();
    context = undefined;
    confirm.close();
    if (actions.dialog.open) actions.dialog.close();
    actions.panel.replaceChildren();
    actions.title.textContent = actions.status.textContent = '';
    actions.status.hidden = true;
    actions.dialog.removeAttribute('aria-busy');
    if (restore) restoreFocus(target);
  }
  function cancelButton(fn = close) {
    return button('キャンセル', 'quiet room-cancel', () => fn());
  }
  function show(s, label, focus = s.title) {
    clearHold();
    s.title.textContent = label;
    s.status.hidden = true;
    s.status.textContent = '';
    if (!s.dialog.open) s.dialog.showModal();
    focus.focus({ preventScroll: true });
  }
  function available(room) {
    return !!room && ((room.can_manage === true && isOwner()) || room.can_pin === true);
  }
  function find(id, archivedOnly = false) {
    return (archivedOnly ? archived : rooms).find(room => room.id === id);
  }
  function action(label, kind, fn, mark = kind + '-icon') {
    const b = button(label, 'room-op', () => fn(b));
    b.prepend(icon(mark));
    b.dataset.roomOp = kind;
    if (kind === 'delete') {
      b.classList.add('danger');
      b.setAttribute('aria-haspopup', 'dialog');
      b.setAttribute('aria-controls', confirm.dialog.id);
    }
    return b;
  }

  function resetMenu() {
    context?.row?.removeAttribute('data-context');
    context?.motion?.cancel();
    actions.dialog.removeAttribute('data-menu');
    for (const prop of ['left', 'top', 'max-height', 'transform-origin']) actions.dialog.style.removeProperty(prop);
  }

  // Anchor to the actual row, including after an unread-count redraw. Use
  // the available side of the row and stay in the visible safe rectangle.
  function placeMenu(animate = false) {
    const d = actions.dialog;
    if (!d.open || !d.hasAttribute('data-menu') || !context) return;
    const row = context.row?.isConnected ? context.row :
      [...all('.room-tile')].find(r => r.querySelector('[data-room-action]')?.dataset.roomAction === context.id);
    if (!row) return close(false);
    context.row = row;
    row.setAttribute('data-context', '');
    const r = row.getBoundingClientRect();
    const box = getComputedStyle($('app'));
    const y = window.visualViewport?.offsetTop || 0;
    const top = y + Math.max(10, parseFloat(box.getPropertyValue('--safe-top')) || 0);
    const bottom = y + (window.visualViewport?.height || innerHeight) -
      Math.max(10, parseFloat(box.getPropertyValue('--bottom')) || 0);
    const left = Math.max(10, parseFloat(box.paddingLeft));
    const right = innerWidth - Math.max(10, parseFloat(box.paddingRight));
    const x = Math.max(left, Math.min(right, context.x ?? r.right - 18));
    d.style.maxHeight = Math.max(0, bottom - top) + 'px';
    const w = d.offsetWidth, h = d.offsetHeight;
    const below = bottom - r.bottom, above = r.top - top;
    const up = below < h + 4 && above > below;
    const edge = up ? r.top - 4 : r.bottom + 4;
    const clamp = (p, min, max) => Math.max(min, Math.min(max, p));
    const dy = clamp(up ? edge - h : edge, top, bottom - h);
    const dx = clamp(x - (context.x == null ? w - 24 : w * .48), left, right - w);
    d.style.left = dx + 'px';
    d.style.top = dy + 'px';
    d.style.transformOrigin = clamp(x - dx, 12, w - 12) + 'px ' + (up ? '100%' : '0%');
    if (!animate || !d.animate || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const offset = (r.top + r.bottom) / 2 - dy - (up ? h : 0);
    context.motion = d.animate([
      { opacity: 0, translate: '0 ' + offset + 'px', scale: '.7 .22', easing: 'cubic-bezier(.2,.75,.22,1)' },
      { opacity: 1, translate: '0 0', scale: '1 1.018', offset: .78, easing: 'ease-in-out' },
      { opacity: 1, translate: '0 0', scale: '1' }
    ], 255);
  }
  window.addEventListener('resize', () => placeMenu());
  window.visualViewport?.addEventListener('resize', () => placeMenu());

  function open(id, origin, fromArchive = false, x) {
    const room = find(id, fromArchive);
    if (!available(room) || busy || confirm.dialog.open || actions.dialog.open) return;
    context = { room, id, origin, row: origin.closest('.room-tile'), x };
    const rows = [], manage = room.can_manage === true && isOwner();
    if (manage && !room.archived) rows.push(action('名前を変更', 'rename', () => rename(room)));
    if (room.can_pin === true) rows.push(action(room.pinned ? 'ピン留めを解除' : 'ピン留め', 'pin',
      () => mutate(actions, 'chat_pin_room', { pinned: !room.pinned })));
    if (manage) {
      rows.push(action(room.archived ? 'アーカイブを解除' : 'アーカイブ', 'archive',
        () => mutate(actions, 'admin_archive_room', { archived: !room.archived }),
        room.archived ? 'restore-icon' : 'archive-icon'));
      rows.push(action('削除', 'delete', trigger => askDelete(room, trigger)));
    }
    const cancel = cancelButton();
    cancel.setAttribute('aria-label', '閉じる');
    cancel.replaceChildren(icon('close-icon'));
    actions.panel.replaceChildren(...rows, cancel);
    actions.dialog.setAttribute('data-menu', '');
    show(actions, room.name);
    placeMenu(true);
  }
  function rename(room) {
    resetMenu();
    const form = el('form'), label = el('label', '', '部屋の名前');
    const input = el('input');
    input.id = 'rename-room-name';
    input.required = true;
    input.maxLength = 80;
    input.setAttribute('autocomplete', 'off');
    input.value = room.name;
    label.append(input);
    const row = el('div', 'row room-footer'), save = el('button', 'primary', '保存');
    save.id = 'rename-room-save';
    save.type = 'submit';
    row.append(cancelButton(), save);
    form.append(label, row);
    form.onsubmit = e => {
      e.preventDefault();
      const name = input.value.trim();
      if (!name) {
        input.setCustomValidity('部屋の名前を入力してください。');
        return input.reportValidity();
      }
      void mutate(actions, 'admin_rename_room', { name });
    };
    input.oninput = () => input.setCustomValidity('');
    actions.panel.replaceChildren(form);
    show(actions, '名前を変更', input);
    input.select();
  }
  async function mutate(s, op, args) {
    const target = context, session = sessionVersion;
    if (!target || !s.dialog.open || busy || !me) return;
    const ownerOnly = op !== 'chat_pin_room';
    if (ownerOnly && (!isOwner() || target.room.can_manage !== true)) return;
    if (!ownerOnly && target.room.can_pin !== true) return;
    if (ownerOnly && !Number.isSafeInteger(target.room.room_version)) return;
    const data = { room_id: target.id, ...args };
    if (ownerOnly) data.expected_version = target.room.room_version;
    busy = true;
    s.dialog.setAttribute('aria-busy', 'true');
    s.status.hidden = true;
    const enabled = [...s.panel.querySelectorAll('button,input')].filter(node => !node.disabled);
    enabled.forEach(node => { node.disabled = true; });
    try {
      const result = await api(op, data);
      if (session !== sessionVersion) return;
      if (result?.ok !== true) throw new Error('unconfirmed room action');
      // Keep the sheet busy until the replacement tiles are mounted.
      // Otherwise a second menu can lose its focus during the refresh.
      try {
        await refresh();
        if (session === sessionVersion) {
          close(false, true);
          restoreFocus(target);
          if (op === 'admin_delete_room') notice('部屋を削除しました。');
          if (op === 'chat_pin_room') {
            const tile = [...all('.room-tile')].find(node => node.dataset.roomId === target.id);
            pulseInk(tile?.querySelector('.folio'));
          }
          if (op === 'admin_archive_room') {
            notice(args.archived ? '部屋をアーカイブしました。AIの購読も解除されます。' : 'アーカイブを解除しました。');
            inkMotion($('alert'), [{ opacity: .15, translate: '0 -4px' }, { opacity: 1, translate: '0 0' }], 180);
          }
        }
      } catch {
        if (session === sessionVersion) {
          close(true, true);
          notice('変更しました。一覧の更新に失敗しました。');
        }
      }
    } catch (error) {
      if (session !== sessionVersion || context !== target) return;
      // An uncertain deletion is not retried against cached state.
      const changed = ['CONFLICT', 'NOT_FOUND', 'FORBIDDEN'].includes(error.code) || !error.status;
      if (changed) {
        void run(refresh);
        const cancel = cancelButton(s === confirm ? cancelDelete : close);
        s.panel.replaceChildren(cancel);
        cancel.focus({ preventScroll: true });
      }
      s.status.textContent = error.code === 'CONFLICT' ? '部屋の状態が変更されました。開き直してください。' : explain(error);
      s.status.hidden = false;
    } finally {
      if (session === sessionVersion) {
        busy = false;
        s.dialog.removeAttribute('aria-busy');
        enabled.forEach(node => { node.disabled = false; });
      }
    }
  }

  function cancelDelete() {
    if (busy) return;
    clearHold();
    confirm.dismiss(() => close());
  }
  function askDelete(room, trigger) {
    if (busy || !actions.dialog.open || confirm.dialog.open || context?.room !== room) return;
    const source = trigger.getBoundingClientRect();
    actions.dialog.close();
    resetMenu();
    const b = el('button', 'delete-commit room-hold');
    b.id = 'hold-room-delete';
    b.type = 'button';
    b.setAttribute('aria-label', '長押しして部屋を削除');
    const label = el('span', 'room-hold-label');
    label.setAttribute('aria-hidden', 'true');
    label.append(el('span', 'room-hold-idle', '長押しして削除'), el('span', 'room-hold-ready', '離して削除'));
    b.append(icon('delete-icon'), label);
    function arm(e, pointer) {
      if (hold || busy || confirm.closing) return;
      const started = { button: b, feedback, pointer, id: pointer ? e.pointerId : e.key,
        x: e.clientX, y: e.clientY, at: e.timeStamp, ready: false };
      hold = started;
      feedback.textContent = '';
      b.setAttribute('data-holding', '');
      started.timer = setTimeout(() => {
        if (hold !== started) return;
        started.ready = true;
        b.setAttribute('data-held', '');
        feedback.textContent = '離すと部屋を削除します。';
      }, holdTime);
    }
    function deleteRoom() {
      if (context?.room === room) return mutate(confirm, 'admin_delete_room', { confirm_room_id: room.id });
    }
    function withinButton(e) {
      return b.contains(document.elementFromPoint(e.clientX, e.clientY));
    }
    function releaseHold(e) {
      const started = hold;
      if (!started || started.button !== b) return;
      if (started.pointer ? e.pointerId !== started.id : e.key !== started.id) return;
      const outside = started.pointer && (e.button !== 0 || !withinButton(e) ||
        Math.hypot(e.clientX - started.x, e.clientY - started.y) > 12);
      // A delayed event from a blocked main thread is not a longer press.
      const complete = started.ready && !outside && e.timeStamp - started.at >= holdTime;
      clearHold();
      if (complete) void deleteRoom();
    }
    b.onpointerdown = e => {
      if (!e.isPrimary || e.button !== 0) return;
      arm(e, true);
      try { b.setPointerCapture(e.pointerId); } catch {}
    };
    b.onpointerup = releaseHold;
    b.onpointermove = e => {
      if (hold?.pointer && hold.id === e.pointerId &&
          (!withinButton(e) || Math.hypot(e.clientX - hold.x, e.clientY - hold.y) > 12)) clearHold();
    };
    b.onpointercancel = b.onlostpointercapture = b.onblur = clearHold;
    b.oncontextmenu = e => e.preventDefault();
    b.onkeydown = e => {
      if (![' ', 'Enter'].includes(e.key) || e.altKey || e.metaKey || e.ctrlKey) return;
      e.preventDefault();
      if (!e.repeat) arm(e, false);
    };
    b.onkeyup = e => {
      if (![' ', 'Enter'].includes(e.key)) return;
      e.preventDefault();
      releaseHold(e);
    };
    // A single activation never deletes. A hardware keyboard can perform
    // the same timed hold as a touch; Escape, blur and movement cancel it.
    const instruction = el('p', 'sr-only', 'ボタンを約1秒押したままにしてから離します。キーボードでは Space または Enter を長押しします。');
    instruction.id = 'hold-room-instruction';
    const feedback = el('span', 'sr-only');
    feedback.setAttribute('role', 'status');
    b.setAttribute('aria-describedby', instruction.id);
    b.setAttribute('aria-keyshortcuts', 'Space Enter');
    b.onclick = e => {
      e.preventDefault();
      if (!e.detail && !busy && !hold) feedback.textContent = instruction.textContent;
    };
    const cancel = cancelButton(cancelDelete);
    confirm.panel.replaceChildren(cancel, b, instruction, feedback);
    confirm.show(room.name, '会話と添付を開けなくなります。元には戻せません。', cancel, source);
  }

  bindLayer(confirm.dialog, cancelDelete);
  actions.dialog.addEventListener('cancel', e => { e.preventDefault(); close(); });
  actions.dialog.addEventListener('click', e => { if (e.target === actions.dialog) close(); });

  function menuButton(room, archivedOnly = false) {
    const b = button('', 'plain room-more', () => open(room.id, b, archivedOnly));
    b.dataset.roomAction = room.id;
    b.setAttribute('aria-label', room.name + 'の操作');
    b.setAttribute('aria-haspopup', 'dialog');
    b.setAttribute('aria-controls', 'room-actions');
    if (archivedOnly) b.append(icon('more-icon'));
    else {
      b.classList.add('room-action-access');
      b.textContent = '操作';
    }
    return b;
  }
  function pressTarget(target) {
    const tile = target?.closest?.('.room-tile');
    const label = target?.closest?.('.room-link,.archived-room-name');
    if (!tile || !label) return;
    const action = tile.querySelector('[data-room-action]');
    const opener = label.matches('.room-link') ? label : action;
    if (action) return { opener, tile, id: action.dataset.roomAction, archived: !!tile.dataset.archived };
  }
  document.addEventListener('pointerdown', e => {
    clearPress();
    ignoreClick = undefined;
    if (!e.isPrimary && hold) clearHold();
    if (!e.isPrimary || e.pointerType !== 'touch' || !inAppSwipeArea(e.clientX) ||
        document.querySelector('dialog[open]:not(#room-drawer,#management)')) return;
    const start = pressTarget(e.target);
    if (!start) return;
    press = { ...start, pointer: e.pointerId, x: e.clientX, y: e.clientY, timer: setTimeout(() => {
      if (!getSelection()?.isCollapsed) return clearPress();
      // A live unread-count refresh may redraw the same row during the press.
      const current = start.tile.isConnected ? start : pressTarget(document.elementFromPoint(e.clientX, e.clientY));
      if (current?.id !== start.id) return clearPress();
      ignoreClick = current.id;
      clearPress();
      open(current.id, current.opener, current.archived, e.clientX);
    }, 500) };
  }, true);
  document.addEventListener('pointermove', e => {
    if (press?.pointer === e.pointerId && Math.hypot(e.clientX - press.x, e.clientY - press.y) > 10) clearPress();
  }, { passive: true });
  for (const type of ['pointerup','pointercancel','visibilitychange']) document.addEventListener(type, clearPress, true);
  document.addEventListener('scroll', e => {
    if (press && e.target.contains?.(press.tile)) clearPress();
  }, true);
  document.addEventListener('visibilitychange', clearHold);
  window.addEventListener('blur', () => { clearPress(); clearHold(); });
  document.addEventListener('click', e => {
    if (!ignoreClick || (!e.detail && e.pointerType !== 'touch')) return;
    // Mobile engines can retarget the release to the newly opened top
    // layer. It must neither dismiss that menu nor activate an action.
    if (pressTarget(e.target)?.id === ignoreClick || actions.dialog.open && actions.dialog.contains(e.target)) {
      e.preventDefault();
      e.stopImmediatePropagation();
      ignoreClick = undefined;
    }
  }, true);
  document.addEventListener('contextmenu', e => {
    const start = pressTarget(e.target);
    if (!start) return;
    e.preventDefault();
    clearPress();
    ignoreClick = start.id;
    open(start.id, start.opener, start.archived, e.clientX || undefined);
  });
  document.addEventListener('keydown', e => {
    if (e.key !== 'ContextMenu' && !(e.key === 'F10' && e.shiftKey)) return;
    const start = pressTarget(e.target);
    if (!start) return;
    e.preventDefault();
    open(start.id, start.opener, start.archived);
  });

  function openArchive(id) {
    const room = find(id, true);
    if (!room?.archived || !isOwner() || managePanel !== 'settings-archive' || manageMotion.closing ||
        !Number.isSafeInteger(room.room_version) || busy || context) return;
    const live = active && !active.archive ? active : null;
    const top = $('feed').getBoundingClientRect().top;
    const anchor = live && !live.following
      ? [...$('messages').querySelectorAll('article')].find(row => row.getBoundingClientRect().bottom > top)
      : null;
    const archive = {
      room: room.id, version: room.room_version, session: sessionVersion,
      returnRoom: live?.id ?? active?.archive?.returnRoom,
      returnSeq: anchor ? Number(anchor.id.slice(4)) : live?.target ?? active?.archive?.returnSeq,
      scroll: $('settings-archive').querySelector('.content').scrollTop,
    };
    settingsBack.reset();
    manageMotion.close(() => {
      if (managePanel !== 'settings-archive' || archive.session !== sessionVersion || !isOwner()) return;
      clearManagement();
      void openRoom(room, undefined, { archive });
    });
  }
  function focusArchiveOnReturn(target) {
    archiveFocus = target;
    if (managePanel === 'settings-archive' && archiveLoaded) restoreArchiveFocus();
  }
  function restoreArchiveFocus() {
    if (!archiveFocus) return;
    const { room, scroll } = archiveFocus;
    archiveFocus = undefined;
    $('settings-archive').querySelector('.content').scrollTop = scroll;
    (archiveList.querySelector(`[data-room-id="${CSS.escape(room)}"] .archive-view`) || archiveTitle).focus();
  }

  async function loadArchived() {
    if (managePanel !== 'settings-archive' || !isOwner()) return;
    if (!archiveList.childElementCount) archiveList.append(el('p', 'subtle', '読み込み中…'));
    const version = ++archiveVersion, session = sessionVersion;
    try {
      const list = await api('admin_archived_rooms');
      if (!Array.isArray(list) || list.some(room => room.archived !== true)) throw new Error('archive');
      if (session !== sessionVersion || version !== archiveVersion || managePanel !== 'settings-archive') return;
      if (archiveLoaded && JSON.stringify(list) === JSON.stringify(archived)) return restoreArchiveFocus();
      archiveLoaded = true;
      archived = list;
      archiveList.replaceChildren(...list.map(room => {
        const tile = el('div', 'room-tile archived-room');
        tile.dataset.archived = '1';
        tile.dataset.roomId = room.id;
        const label = el('span', 'archived-room-name', room.name);
        const view = button('', 'archive-view', () => openArchive(room.id));
        view.append(label, el('span', '', '会話を見る'));
        view.setAttribute('aria-label', room.name + 'の会話を見る');
        view.setAttribute('aria-controls', 'room');
        tile.append(view, menuButton(room, true));
        return tile;
      }));
      if (!list.length) archiveList.append(el('p', 'subtle', '保管した部屋はありません。'));
      restoreArchiveFocus();
    } catch (e) {
      if (session !== sessionVersion || version !== archiveVersion || managePanel !== 'settings-archive') return;
      archived = [];
      archiveLoaded = false;
      archiveList.replaceChildren(el('p', 'danger', explain(e)));
      restoreArchiveFocus();
    }
  }

  let searchTimer, searchVersion = 0, searchKey = '', results = [];
  function renderSearch(text = '') {
    const area = $('sidebar-results');
    if (!area) return;
    const list = $('rooms');
    area.hidden = !searchKey;
    list.hidden = !!searchKey;
    if (!searchKey) { area.replaceChildren(); return; }
    const focused = area.contains(document.activeElement) && document.activeElement?.dataset.roomId;
    const visible = results.filter(r => find(r.id));
    const nodes = visible.map(hit => {
      const room = find(hit.id);
      const seq = Number.isSafeInteger(hit.match_seq) && hit.match_seq > 0 ? hit.match_seq : undefined;
      const b = roomDrawer.link('sidebar-hit', room, seq);
      b.dataset.roomId = hit.id;
      if (seq) b.dataset.seq = seq;
      if (typeof hit.match_body === 'string' && hit.match_body) b.append(el('span', 'room-snippet', hit.match_body));
      return b;
    });
    const status = el('p', 'sidebar-search-status', text || (nodes.length ? nodes.length + '件' : '該当する部屋はありません。'));
    status.setAttribute('role', 'status');
    area.replaceChildren(status, ...nodes);
    if (focused) (nodes.find(node => node.dataset.roomId === focused) || $('filter'))?.focus({ preventScroll:true });
  }
  function search(immediate = false, background = false) {
    const input = $('filter'), area = $('sidebar-results');
    if (!input || !area) return;
    const query = Array.from(input.value.trim()).slice(0, 100).join('');
    const version = ++searchVersion, session = sessionVersion;
    clearTimeout(searchTimer);
    if (query !== searchKey || !query) results = [];
    searchKey = query;
    if (!query) {
      area.removeAttribute('aria-busy');
      return renderSearch();
    }
    if (!me) return;
    if (!background || !results.length) renderSearch('検索中…');
    area.setAttribute('aria-busy', 'true');
    const dispatch = async () => {
      try {
        const list = await api('chat_list_rooms', { query });
        if (version !== searchVersion || session !== sessionVersion) return;
        if (!Array.isArray(list)) throw new Error('search');
        results = list;
        renderSearch();
      } catch (e) {
        if (version !== searchVersion || session !== sessionVersion) return;
        results = [];
        renderSearch(explain(e));
      } finally { if (version === searchVersion) area.removeAttribute('aria-busy'); }
    };
    if (immediate) void dispatch();
    else searchTimer = setTimeout(dispatch, 200);
  }
  $('filter')?.setAttribute('aria-controls', 'sidebar-results');
  $('filter')?.addEventListener('input', () => search());
  $('filter')?.addEventListener('keydown', e => {
    if (e.key !== 'ArrowDown' || e.isComposing) return;
    const first = $('sidebar-results')?.querySelector('.sidebar-hit');
    if (first && !$('sidebar-results').hidden) {
      e.preventDefault();
      first.focus({ preventScroll: true });
    }
  });
  $('filter-form')?.addEventListener('submit', e => { e.preventDefault(); search(true); });

  function leaveArchive() {
    ++archiveVersion;
    archiveFocus = undefined;
    archived = [];
    archiveLoaded = false;
    archiveList.replaceChildren();
  }

  return {
    close, menuButton, available, loadArchived, leaveArchive, focusArchiveOnReturn,
    reconcile() {
      placeMenu();
      if (searchKey) {
        results = results.filter(room => find(room.id));
        renderSearch($('sidebar-results')?.getAttribute('aria-busy') === 'true' ? '検索中…' : '');
      }
    },
    refreshSearch() { if (searchKey) search(false, true); },
    reset() {
      close(false, true);
      busy = false;
      leaveArchive();
      ++searchVersion;
      clearTimeout(searchTimer);
      results = [];
      searchKey = '';
      $('sidebar-results')?.removeAttribute('aria-busy');
      renderSearch();
    }
  };
}

function roomHint() {
  $('room-hint').textContent = $('room-visibility').value === 'private'
    ? '最初は作成者とオーナーのみ。招待はオーナーが行います。'
    : 'このHubのメンバーとAIが参加できます。Webには公開されません。';
}
$('room-visibility').onchange = roomHint;
function editRoom(open, toolbarSource) {
  if (open && !me) return;
  createMotion.reset();
  $('create').hidden = !open;
  $('add-room').setAttribute('aria-expanded', String(open));
  if (open) {
    clearNotice();
    createDialog.showModal();
    placeAlert();
    $('create').scrollTop = 0;
    $('create-title').focus({ preventScroll: true });
    createMotion.open(toolbarSource);
  } else if (createDialog.open) {
    createDialog.close();
    clearNotice();
    placeAlert();
  }
}
function dismissCreate() {
  if (creating) return;
  createMotion.close(() => {
    editRoom(false);
    $('add-room').focus({ preventScroll: true });
  });
}
$('add-room').onclick = () => {
  if (!$('create').hidden) return dismissCreate();
  editRoom(true, toolbarPress($('add-room')));
};
// Keep the same operation key across an ambiguous transport failure.
// A known validation/permission error is not an uncertain write.
function rejected(e) {
  return (e.status >= 400 && e.status < 500) || e.code === 'STORAGE_FULL';
}

function updateCreate() {
  const locked = !!createAttempt;
  $('room-name').readOnly = $('topic').readOnly = locked;
  $('room-visibility').disabled = locked;
  roomHint();
  $('cancel-room').disabled = creating;
  $('submit-room').disabled = creating || (!locked && !!control?.storage_full);
  $('submit-room').textContent = creating ? '作成中' : locked ? '再試行' : '作成';
  $('create-error').hidden = !locked || creating;
}
$('cancel-room').onclick = () => {
  if (creating || (createAttempt && !confirm('作成済みの可能性があります。再試行せず入力を破棄しますか？'))) return;
  createAttempt = null;
  $('create').reset();
  updateCreate();
  dismissCreate();
};

$('create').onsubmit = event => {
  event.preventDefault();
  if (!me || createMotion.closing || $('submit-room').disabled) return;
  const name = $('room-name').value.trim(), topic = $('topic').value.trim();
  if (!name) return notice('部屋の名前を入力してください。');
  clearNotice();
  const retrying = !!createAttempt;
  const visibility = $('room-visibility').value;
  createAttempt ??= { name, topic, visibility, client_room_id: crypto.randomUUID() };
  const origin = pageVersion;
  creating = true;
  updateCreate();
  void run(async () => {
    let room;
    try {
      room = await api('chat_create_room', createAttempt);
      if (!room?.id || room.name !== name || room.topic !== topic || room.created_by !== me.id ||
          room.visibility !== visibility || typeof room.can_write !== 'boolean') {
        throw new Error('unconfirmed');
      }
      createAttempt = null;
      $('create').reset();
      editRoom(false);
    } catch (e) {
      if (rejected(e)) {
        if (!retrying) createAttempt = null;
        throw e;
      }
      return;
    } finally {
      creating = false;
      updateCreate();
    }
    ++syncVersion;
    if (!rooms.some(r => r.id === room.id)) rooms.unshift(room);
    drawRooms();
    if (pageVersion === origin) await roomDrawer.select(room);
    else notice('部屋を作成しました。');
    await refresh();
  });
};

// A mention is a visible identifier, not a notification or an instruction.
// Never infer participants from arbitrary display names, addresses or URLs.
const mentionPattern = /(^|[^a-zA-Z0-9_+./-])@([a-zA-Z0-9_-]{1,48})(?![a-zA-Z0-9_-])/g;
let rosterGeneration = 0, roster, rosterRoom, rosterAt = 0, candidates = [], selected = 0, lookup = 0;

// Membership comes from room_access, never from the account directory,
// mention autocomplete's first 16 matches, or the loaded message window.
function clearRoomParticipants() {
  $('participant-count').textContent = '';
  $('participant-status').replaceChildren();
  $('room-participants').replaceChildren();
}
function loadRoomParticipants() {
  if (!active) return;
  roster = null;
  if (roomInfo.visible) {
    clearRoomParticipants();
    $('participant-status').textContent = '読み込み中…';
  }
  void participants(true, active.id).catch(() => {}); // Render errors inline below.
}
function roomPerson(person, action) {
  const row = el('div', 'room-person');
  const who = el('span', 'who');
  const meta = el('span', 'participant-meta');
  const labels = { owner: 'オーナー', member: 'メンバー', agent: 'AI' };
  const role = el('span', 'participant-role', labels[person.role]);
  role.hidden = person.role === 'owner' && person.display_name === labels.owner;
  meta.append(handle(person), role);
  who.append(nameLabel(person), meta);
  row.append(portrait(person.id), who);
  if (action) row.append(action);
  return row;
}
function renderRoomParticipants(people) {
  const list = $('room-participants');
  const order = { owner: 0, member: 1, agent: 2 };
  const agents = people.filter(p => p.role === 'agent').length;
  const edit = roomEdit?.invite ? null : roomEdit;
  const focused = document.activeElement;
  const focusID = list.contains(focused) && focused.dataset.seat;
  let kept = false;
  const rows = [...people].sort((a, b) => order[a.role] - order[b.role]).map(person => {
    const row = el('li', 'room-participant');
    row.dataset.role = person.role;
    const trigger = canManageRoom() && ['member','agent'].includes(person.role) && person.id !== me.id
      ? roomPermissionButton(person) : null;
    row.append(roomPerson(person, trigger));
    if (trigger && edit?.id === person.id) {
      // A profile or membership change elsewhere in the list should not
      // discard the open form or the owner's unsaved radio selection.
      kept = true;
      edit.trigger = trigger;
      trigger.setAttribute('aria-expanded', 'true');
      trigger.setAttribute('aria-controls', edit.panel.id);
      row.append(edit.panel);
    }
    return row;
  });
  list.replaceChildren(...rows);
  if (edit && !kept && !edit.saving) {
    closeRoomEditor(true);
    $('participant-change').textContent = 'この部屋の参加者が変わりました。';
  } else if (focusID) {
    (permissionButton(focusID) || $('room-invite')).focus({ preventScroll: true });
  } else if (kept && edit.panel.contains(focused)) {
    focused.focus({ preventScroll: true });
  }
  $('participant-status').replaceChildren();
  $('participant-count').textContent = (people.length - agents) + '人' + (agents ? '・AI ' + agents + '体' : '');
}
async function participants(force = false, room_id = active?.id) {
  if (active?.archive && room_id === active.id) return [];
  if (!force && roster && rosterRoom === room_id && Date.now() - rosterAt < 30000) return roster;
  const version = ++rosterGeneration;
  const view = active;
  const current = () => version === rosterGeneration && view === active && view?.id === room_id;
  let people;
  try {
    people = await api('chat_participants', { room_id });
    if (!Array.isArray(people) || !me || (room_id && !people.some(p => p.id === me.id))) throw new Error('participants');
  } catch (error) {
    if (current() && room_id) {
      roster = null;
      if (roomEdit && !roomEdit.invite && !roomEdit.saving) closeRoomEditor(true);
      clearRoomParticipants();
      if (!$('room-info').hidden) $('participant-status').append('参加者を取得できません。', button('再試行', 'mini', loadRoomParticipants));
    }
    throw error;
  }
  if (current()) {
    if (room_id && !$('room-info').hidden && (!$('room-participants').childElementCount ||
        rosterRoom !== room_id || JSON.stringify(people) !== JSON.stringify(roster))) {
      renderRoomParticipants(people);
    }
    roster = people;
    rosterRoom = room_id;
    rosterAt = Date.now();
    syncProfiles(people);
    if (active) syncDisplayNames(active, people);
  }
  return people;
}
// A name change doesn't add a message. Update existing labels in place so it
// never interrupts a draft, closes a menu or resets the reader's position.
function syncDisplayNames(view, people) {
  const old = view.names, previous = view.handles;
  const names = new Map(people.map(p => [p.id, p.display_name]));
  const handles = new Map(people.map(p => [p.id, publicID(p)]));
  if (old?.size === names.size && people.every(p => old.get(p.id) === p.display_name &&
      previous?.get(p.id) === publicID(p))) return;
  view.names = names;
  view.handles = handles;
  for (const label of all('[data-handle-id]')) {
    const value = handles.get(label.dataset.handleId);
    if (value && label.textContent !== '@' + value) drawHandle(label, value);
  }
  $('context-author').textContent = '@' + (handles.get(view.room.created_by) || view.room.created_by);
  for (const label of all('[data-display-id]')) {
    const name = names.get(label.dataset.displayId);
    if (name && label.textContent !== name) label.textContent = name;
  }
  for (const msg of view.entries.values()) {
    const ref = view.entries.get(msg.reply_to || msg.quote_of) || msg.reference;
    if (ref?.author && names.has(ref.author.id) && names.get(ref.author.id) !== old?.get(ref.author.id)) {
      const quote = $('msg-' + msg.seq)?.querySelector('.quote');
      if (quote) quote.textContent = referenceLabel(view, msg);
    }
    if (msg.reactions?.some(r => r.users.some(u => old?.get(u.id) !== names.get(u.id) ||
        previous?.get(u.id) !== handles.get(u.id)))) {
      updateReactions(view, msg);
    }
  }
  if (view.draft.quote || view.draft.reply) updateComposer();
}
// Portraits are current profile data, not copies stored in each post.
// Observe visible portraits; an address from a message is never an image URL.
const profiles = new Map();
let profileFrame, profileVersion = 0, imageCandidate, editingProfile = false;
function drawPortrait(node, profile) {
  const previous = node.querySelector('img');
  if (previous?.src === profile?.url) return;
  previous?.remove();
  if (!profile?.url) return;
  const image = el('img', 'profile-image');
  image.alt = '';
  image.onerror = () => image.remove();
  image.src = profile.url;
  node.append(image);
}
function invalidateProfile(id) {
  const old = profiles.get(id);
  if (!old) return;
  release(old.url);
  profiles.delete(id);
  for (const node of all('.avatar[data-avatar-id]')) {
    if (node.dataset.avatarId === id) drawPortrait(node);
  }
}
function setProfile(id, version) {
  if ((profiles.get(id)?.version ?? null) === version) return;
  invalidateProfile(id);
  if (/^[a-f0-9]{64}$/.test(version)) profiles.set(id, { version });
  scheduleProfiles();
  if (id === me?.id) updateProfileForm();
}
function syncProfiles(list) {
  const current = new Set(list.map(p => p.id));
  for (const id of profiles.keys()) if (!current.has(id)) invalidateProfile(id);
  for (const p of list) setProfile(p.id, p.avatar_version ?? null);
  updateProfileForm();
}
const avatarTypes = new Set(['image/png','image/jpeg','image/webp']);
async function loadPortrait(node) {
  const id = node.dataset.avatarId;
  const profile = profiles.get(id);
  if (!profile || profile.url) return drawPortrait(node, profile);
  if (profile.loading) return;
  profile.loading = true;
  try {
    const image = await api('chat_avatar', { id });
    if (profile !== profiles.get(id) || image.id !== id || image.avatar_version !== profile.version ||
        !avatarTypes.has(image.mime) || typeof image.data_base64 !== 'string' || image.data_base64.length > 175000) return;
    const bytes = Uint8Array.from(atob(image.data_base64), c => c.charCodeAt(0));
    if (!bytes.length || bytes.length > 128 * 1024) return;
    profile.url = objectURL(new Blob([bytes], { type: image.mime }));
    for (const target of all('.avatar[data-avatar-id]')) {
      if (target.dataset.avatarId === id) drawPortrait(target, profile);
    }
  } catch {
    // The locally drawn initial is the fallback if the image is unavailable.
  } finally {
    profile.loading = false;
  }
}
const visiblePortraits = new IntersectionObserver(entries => {
  for (const entry of entries) {
    if (entry.isIntersecting && entry.target.isConnected) void loadPortrait(entry.target);
  }
});
function scheduleProfiles() {
  if (profileFrame) return;
  profileFrame = requestAnimationFrame(() => {
    profileFrame = 0;
    visiblePortraits.disconnect();
    if (!me) return;
    for (const node of all('.avatar[data-avatar-id]')) visiblePortraits.observe(node);
  });
}

function updateProfileForm() {
  const pending = !!imageCandidate;
  $('avatar-current').hidden = pending;
  $('avatar-preview').hidden = !pending;
  $('avatar-save').hidden = $('avatar-cancel').hidden = !pending;
  $('avatar-clear').hidden = pending || !profiles.has(me?.id);
  for (const b of all('#my-avatar button')) b.disabled = editingProfile;
}
function resetProfileForm() {
  ++profileVersion;
  release(imageCandidate?.url);
  imageCandidate = null;
  editingProfile = false;
  closeAvatarMenu(false);
  for (const field of avatarInputs) field.value = '';
  $('avatar-preview').removeAttribute('src');
  $('avatar-status').textContent = '';
  updateProfileForm();
}
async function stageAvatar(file) {
  resetProfileForm();
  if (!file) return;
  if (!avatarTypes.has(file.type) || !file.size || file.size > 12 * 1024 * 1024) {
    $('avatar-status').textContent = '12 MiB以下のPNG・JPEG・WebPを選んでください。';
    return;
  }
  const version = profileVersion;
  const original = objectURL(file);
  editingProfile = true;
  updateProfileForm();
  try {
    const image = new Image();
    image.src = original;
    await image.decode();
    if (version !== profileVersion) return;
    const w = image.naturalWidth, h = image.naturalHeight, side = Math.min(w, h);
    if (!side || w * h > 65000000) throw new Error('dimensions');
    // Encode and preview a static square locally. No EXIF or original photo
    // leaves the browser, and the user has a distinct confirmation step.
    const canvas = document.createElement('canvas');
    for (const limit of [256, 160]) {
      canvas.width = canvas.height = Math.min(limit, side);
      const pen = canvas.getContext('2d');
      pen.imageSmoothingQuality = 'high';
      pen.drawImage(image, (w - side) / 2, (h - side) / 2, side, side, 0, 0, canvas.width, canvas.height);
      const file = await new Promise(resolve => canvas.toBlob(resolve, 'image/png'));
      if (version !== profileVersion) return;
      if (!file || file.size > 128 * 1024) continue;
      const { data_base64 } = await encodeFile({ file });
      if (version !== profileVersion) return;
      imageCandidate = { url: objectURL(file), data_base64 };
      $('avatar-preview').src = imageCandidate.url;
      $('avatar-status').textContent = '保存前のプレビュー';
      return;
    }
    throw new Error('size');
  } catch {
    if (version === profileVersion) $('avatar-status').textContent = '画像を読み込めません。別の画像をお試しください。';
  } finally {
    release(original);
    if (version === profileVersion) {
      editingProfile = false;
      updateProfileForm();
    }
  }
}
async function saveAvatar(clear) {
  if (editingProfile || !me || (!clear && !imageCandidate)) return;
  const session = sessionVersion, version = profileVersion;
  editingProfile = true;
  updateProfileForm();
  try {
    // The authenticated account is implicit. There is no target user selector.
    const payload = clear ? { clear: true } : { mime: 'image/png', data_base64: imageCandidate.data_base64 };
    const result = await api('chat_set_avatar', payload);
    if (session !== sessionVersion) return;
    if (result?.id !== me.id || (clear ? result.avatar_version !== null :
        !/^[a-f0-9]{64}$/.test(result.avatar_version))) throw new Error('avatar');
    ++rosterGeneration;
    roster = null;
    setProfile(me.id, result.avatar_version);
    if (version === profileVersion) {
      resetProfileForm();
      if (management.open && managePanel === 'settings') $('avatar-pick').focus({ preventScroll: true });
      $('avatar-status').textContent = clear ? '自分のアイコンを解除しました。' : '自分のアイコンを保存しました。';
    }
  } catch {
    if (session === sessionVersion && version === profileVersion) {
      $('avatar-status').textContent = 'アイコンの変更を確認できません。更新して状態を確認してください。';
    }
  } finally {
    if (version === profileVersion) {
      editingProfile = false;
      updateProfileForm();
    }
  }
}
const avatarMenu = $('avatar-menu'), avatarMenuSurface = $('avatar-menu-surface');
const avatarSources = $('avatar-sources'), avatarReset = $('avatar-reset');
const avatarInputs = [$('avatar-photo'), $('avatar-camera'), $('avatar-file')];
const avatarChoices = [...avatarSources.querySelectorAll('button')];
let avatarMenuTrigger, avatarMenuFrame, avatarOutside, avatarTouch;
function closeAvatarMenu(restore = true) {
  if (!avatarMenu.open) return;
  const trigger = avatarMenuTrigger;
  avatarMenuTrigger = avatarOutside = avatarTouch = null;
  if (avatarMenuFrame) cancelAnimationFrame(avatarMenuFrame);
  avatarMenuFrame = 0;
  trigger?.setAttribute('aria-expanded', 'false');
  avatarMenu.close();
  if (restore && management.open && !trigger?.disabled && trigger?.getClientRects().length) {
    trigger.focus({ preventScroll: true });
  }
}
function placeAvatarMenu() {
  if (!avatarMenu.open || !avatarMenuTrigger) return;
  const trigger = avatarMenuTrigger.getBoundingClientRect(), frame = avatarMenu.getBoundingClientRect();
  const viewport = window.visualViewport, css = getComputedStyle(document.documentElement);
  const inset = name => parseFloat(css.getPropertyValue(name)) || 0;
  const left = Math.max(frame.left, (viewport?.offsetLeft || 0) + inset('--panel-safe-left')) + 8;
  const right = Math.min(frame.right, (viewport?.offsetLeft || 0) + (viewport?.width || innerWidth) - inset('--panel-safe-right')) - 8;
  const top = Math.max(frame.top, (viewport?.offsetTop || 0) + inset('--safe-top')) + 8;
  const bottom = Math.min(frame.bottom, (viewport?.offsetTop || 0) + (viewport?.height || innerHeight) - inset('--bottom')) - 8;
  const upper = Math.max(top, Math.min(bottom, trigger.top - 6));
  const lower = Math.max(top, Math.min(bottom, trigger.bottom + 6));
  const above = bottom - lower < avatarMenuSurface.scrollHeight && upper - top > bottom - lower;
  const width = Math.min(avatarReset.hidden ? 194 : 250, Math.max(0, right - left));
  const x = Math.max(left, Math.min(trigger.left, right - width));
  avatarMenuSurface.style.width = width + 'px';
  avatarMenuSurface.style.left = x - frame.left + 'px';
  avatarMenuSurface.style.top = above ? 'auto' : lower - frame.top + 'px';
  avatarMenuSurface.style.bottom = above ? frame.bottom - upper + 'px' : 'auto';
  avatarMenuSurface.style.maxHeight = Math.max(0, above ? upper - top : bottom - lower) + 'px';
  avatarMenuSurface.style.transformOrigin = Math.max(12, Math.min(width - 12, trigger.left + trigger.width / 2 - x)) +
    'px ' + (above ? 'bottom' : 'top');
  avatarMenuSurface.toggleAttribute('data-below', !above);
}
function followAvatarMenu() {
  if (!avatarMenu.open || avatarMenuFrame) return;
  avatarMenuFrame = requestAnimationFrame(() => {
    avatarMenuFrame = 0;
    if (!avatarMenu.open) return;
    placeAvatarMenu();
    if ($('manage-card').getAnimations?.().some(a => a.playState === 'running')) followAvatarMenu();
  });
}
function focusAvatarChoice(index) {
  avatarChoices.forEach((choice, i) => { choice.tabIndex = i === index ? 0 : -1; });
  avatarChoices[index].focus({ preventScroll: true });
}
function openAvatarMenu(trigger, reset, index = 0) {
  if (!me || editingProfile || !management.open || manageMotion.closing || managePanel !== 'settings' ||
      avatarMenu.open || trigger.hidden || (reset && !profiles.has(me.id))) return;
  avatarMenuTrigger = trigger;
  avatarMenu.setAttribute('aria-label', reset ? 'アイコンを解除' : 'アイコン画像');
  avatarMenu.toggleAttribute('data-reset', reset);
  avatarSources.hidden = reset;
  avatarReset.hidden = !reset;
  avatarMenu.showModal();
  trigger.setAttribute('aria-expanded', 'true');
  placeAvatarMenu();
  followAvatarMenu();
  if (reset) $('avatar-reset-cancel').focus({ preventScroll: true });
  else focusAvatarChoice(index);
}
$('avatar-pick').onclick = e => openAvatarMenu(e.currentTarget, false);
$('avatar-pick').onkeydown = e => {
  if (!['ArrowDown','ArrowUp'].includes(e.key)) return;
  e.preventDefault();
  openAvatarMenu(e.currentTarget, false, e.key === 'ArrowUp' ? avatarChoices.length - 1 : 0);
};
$('avatar-clear').onclick = e => openAvatarMenu(e.currentTarget, true);
$('avatar-cancel').onclick = () => { resetProfileForm(); $('avatar-pick').focus({ preventScroll: true }); };
$('avatar-save').onclick = () => void saveAvatar(false);
$('avatar-reset-cancel').onclick = () => closeAvatarMenu();
$('avatar-reset-ok').onclick = () => {
  if (!avatarMenu.open || avatarReset.hidden || !profiles.has(me?.id)) return;
  closeAvatarMenu();
  void saveAvatar(true);
};
avatarSources.onkeydown = e => {
  if (e.isComposing) return;
  if (e.key === 'Tab') {
    e.preventDefault();
    return closeAvatarMenu();
  }
  const i = avatarChoices.indexOf(document.activeElement), n = avatarChoices.length;
  const next = { ArrowDown: (i + 1) % n, ArrowUp: (i + n - 1) % n, Home: 0, End: n - 1 }[e.key];
  if (!Number.isInteger(next)) return;
  e.preventDefault();
  focusAvatarChoice(next);
};
avatarMenu.oncancel = e => {
  e.preventDefault();
  e.stopPropagation();
  closeAvatarMenu();
};
// Keep the transparent hit layer above Settings until the click finishes.
// Closing on pointerdown would let a synthetic tap reach the parent backdrop.
avatarMenu.onpointerdown = e => { avatarOutside = e.target === avatarMenu && e.button === 0; };
avatarMenu.onclick = e => {
  const outside = avatarOutside && e.target === avatarMenu;
  avatarOutside = false;
  if (outside) closeAvatarMenu();
};
avatarMenu.addEventListener('touchstart', e => {
  avatarTouch = e.target === avatarMenu && e.touches.length === 1 ?
    [e.touches[0].clientX, e.touches[0].clientY] : null;
}, { passive: true });
avatarMenu.addEventListener('touchmove', e => {
  if (!avatarTouch || e.touches.length !== 1 || !e.cancelable) return;
  if (Math.hypot(e.touches[0].clientX - avatarTouch[0], e.touches[0].clientY - avatarTouch[1]) > 12) {
    avatarTouch[2] = true;
    e.preventDefault();
  }
}, { passive: false });
avatarMenu.addEventListener('touchend', e => {
  if (avatarTouch?.[2] && !e.touches.length && e.cancelable) {
    e.preventDefault();
    closeAvatarMenu();
  }
  avatarTouch = null;
}, { passive: false });
avatarMenu.addEventListener('touchcancel', () => { avatarTouch = null; });
window.addEventListener('resize', followAvatarMenu);
window.visualViewport?.addEventListener('resize', followAvatarMenu);
window.visualViewport?.addEventListener('scroll', followAvatarMenu);
for (const [i, field] of avatarInputs.entries()) {
  let start;
  avatarChoices[i].onclick = () => {
    if (!avatarMenu.open || avatarSources.hidden || !me || editingProfile || !management.open) return;
    start = { session: sessionVersion, profile: profileVersion };
    closeAvatarMenu();
    // Native capture/selection must stay in this button's user gesture.
    field.click();
  };
  field.onchange = () => {
    const file = field.files[0];
    field.value = '';
    const scope = start;
    start = null;
    if (file && scope?.session === sessionVersion && scope.profile === profileVersion &&
        management.open && managePanel === 'settings') void stageAvatar(file);
  };
  field.addEventListener('cancel', () => { start = null; });
}

let accountVersion = 0, accountDraft;
const profileForm = $('profile-editor');
const nameField = $('profile-name'), handleField = $('profile-handle');

function displayAccount(person) {
  me.display_name = person.display_name;
  me.handle = publicID(person);
  const role = isOwner() ? 'オーナー' : 'メンバー';
  $('identity-role').textContent = role;
  $('identity-role').hidden = me.display_name === role;
  $('identity-name').textContent = me.display_name;
  $('identity-id').textContent = '@' + me.handle;
}
function closeProfileEditor() {
  accountDraft = undefined;
  profileForm.hidden = true;
  profileForm.inert = false;
  profileForm.reset();
  $('profile-error').textContent = '';
  $('edit-profile').setAttribute('aria-expanded', 'false');
  $('edit-profile').disabled = false;
}
function validateProfile() {
  if (!accountDraft || accountDraft.stale) return;
  const display_name = nameField.value.trim();
  const raw = handleField.value.trim();
  let error = '';
  if ([...display_name].length > 80) error = '表示名は80文字以内です。';
  else if (raw && !/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,47}$/.test(raw)) error = 'ユーザーIDの形式を確認してください。';
  const handle = raw.toLowerCase();
  if (/^m_[a-f0-9]{24}$/.test(handle) && handle !== me.id) error = 'このユーザーIDは使えません。';
  $('profile-error').textContent = error;
  $('profile-save').disabled = !!error || !display_name || !handle ||
    (display_name === accountDraft.expected_display_name && handle === accountDraft.expected_handle);
  if (!$('profile-save').disabled) return { display_name, handle };
}
$('edit-profile').onclick = () => {
  if (!me || profileForm.inert) return;
  if (accountDraft) return closeProfileEditor();
  accountDraft = { viewer: viewer(), expected_display_name: me.display_name, expected_handle: me.handle };
  nameField.value = me.display_name;
  handleField.value = me.handle;
  profileForm.hidden = false;
  $('edit-profile').setAttribute('aria-expanded', 'true');
  validateProfile();
  nameField.focus();
};
$('profile-cancel').onclick = () => {
  closeProfileEditor();
  $('edit-profile').focus({ preventScroll: true });
};
profileForm.onkeydown = event => {
  if (event.key === 'Escape' && !event.isComposing && !profileForm.inert) {
    event.preventDefault();
    $('profile-cancel').click();
  }
};
handleField.oninput = event => {
  if (!event.isComposing && handleField.value.startsWith('@')) handleField.value = handleField.value.slice(1);
};
profileForm.oninput = validateProfile;
profileForm.onsubmit = async event => {
  event.preventDefault();
  if (!me || profileForm.inert) return;
  const update = validateProfile();
  if (!update) return;
  const edit = accountDraft, session = sessionVersion;
  profileForm.inert = true;
  $('edit-profile').disabled = true;
  try {
    const saved = await api('my_profile', { ...edit, ...update });
    if (session !== sessionVersion) return;
    if (saved?.id !== me.id || saved.display_name !== update.display_name || saved.handle !== update.handle)
      throw new Error('profile');
    ++accountVersion;
    displayAccount(saved);
    ++rosterGeneration;
    roster = null;
    if (accountDraft === edit) {
      closeProfileEditor();
      $('edit-profile').focus({ preventScroll: true });
      notice('プロフィールを更新しました。');
    }
    invalidate(0);
  } catch (error) {
    if (session !== sessionVersion || accountDraft !== edit) return;
    profileForm.inert = false;
    $('edit-profile').disabled = false;
    if (error.code === 'HANDLE_TAKEN') {
      $('profile-error').textContent = 'このユーザーIDは使えません。別のIDを入力してください。';
      handleField.focus();
    } else if (error.code === 'CONFLICT' || error.code === 'ACCESS_CHANGED') {
      edit.stale = true;
      $('profile-save').disabled = true;
      $('profile-error').textContent = '設定が変わりました。キャンセルして編集し直してください。';
      invalidate(0);
    } else {
      $('profile-error').textContent = error.code === 'INVALID_INPUT' ?
        '表示名とユーザーIDを確認してください。' : explain(error);
      invalidate(0);
    }
  }
};

function mentionIDs(source) {
  const ids = new Set();
  // Parse exactly the same text runs as the reader. Code, escapes and links
  // stay literal even when a bot's ID appears inside a sample.
  if (source.includes('@')) window.RondclaveMarkdown?.render(source, (node, value) => {
    for (const match of value.matchAll(mentionPattern)) ids.add(match[2].toLowerCase());
    node.append(value);
  });
  return ids;
}

function decorateMarkdown(root) {
  for (const code of root.querySelectorAll('pre > code')) {
    const pre = code.parentElement;
    const box = el('div', 'code-block');
    const label = code.dataset.language || 'コード';
    const tools = el('div', 'row code-tools');
    const copy = button('コピー', 'copy-code mini', async () => {
      try {
        await navigator.clipboard.writeText(code.textContent);
        pulseInk(copy);
        notice('コードをコピーしました。');
      } catch {
        if (!box.isConnected) return;
        const selection = window.getSelection();
        const range = document.createRange();
        range.selectNodeContents(code);
        selection.removeAllRanges();
        selection.addRange(range);
        notice('コードを選択しました。手動でコピーしてください。');
      }
    });
    copy.setAttribute('aria-label', label + 'をコピー');
    tools.append(el('span', '', label), copy);
    pre.before(box);
    pre.tabIndex = 0;
    box.append(tools, pre);
  }
  for (const table of root.querySelectorAll('.md-table-wrap')) {
    table.tabIndex = 0;
    table.setAttribute('aria-label', '表');
  }
}
function mentionedAs(msg, id) {
  // Agent IDs can also be names such as 'constructor'.
  return msg.mention_handles && Object.hasOwn(msg.mention_handles, id) ? msg.mention_handles[id] : id;
}
function textWithMentions(msg) {
  const text = el('div', 'text markdown');
  // The spelling in old posts must never be rebound to another person.
  const ids = new Map((msg.mentions || []).map(id => [mentionedAs(msg, id), id]));
  const found = new Set();
  function tag(id, spelling) {
    const b = el('bdi', 'mention', '@' + spelling);
    b.dataset.id = id;
    return b;
  }
  function inline(parent, value) {
    let start = 0;
    for (const match of value.matchAll(mentionPattern)) {
      const id = ids.get(match[2].toLowerCase());
      if (!id) continue;
      parent.append(value.slice(start, match.index + match[1].length), tag(id, match[2]));
      found.add(id);
      start = match.index + match[0].length;
    }
    parent.append(value.slice(start));
  }
  if (msg.body) {
    if (window.RondclaveMarkdown) text.append(window.RondclaveMarkdown.render(msg.body, inline));
    else text.textContent = msg.body;
    decorateMarkdown(text);
  }
  const labels = el('div', 'mentions');
  for (const [spelling, id] of ids) if (!found.has(id)) labels.append(tag(id, spelling));
  const block = document.createDocumentFragment();
  if (labels.childElementCount) block.append(labels);
  if (msg.body) block.append(text);
  return block;
}
function closeMentions() {
  ++lookup;
  candidates = [];
  $('mention-options').hidden = true;
  $('mention-options').replaceChildren();
  $('body').removeAttribute('aria-activedescendant');
  $('mention').setAttribute('aria-expanded', 'false');
}
function mentionPrefix() {
  const field = $('body');
  if (field.selectionStart !== field.selectionEnd || field.readOnly || composing) return;
  const before = field.value.slice(0, field.selectionStart);
  const match = /(?:^|[^a-zA-Z0-9_+./-])@([\p{L}\p{N}\p{M}_-]{0,80})$/u.exec(before);
  if (!match || before.length > 16000) return;
  // An unfinished code fence should not turn Return into a recipient pick.
  if (before.includes('`') || before.includes('~~~')) {
    const plain = before.split('\n').at(-1).replace(/\\`/g, '');
    if (plain.match(/`+/g)?.length % 2) return;
    const marker = 'rclv_cursor_preview';
    const probe = before.slice(0, before.length - match[1].length) + marker;
    if (!mentionIDs(probe).has(marker)) return;
  }
  return match[1];
}
function chooseMention(person) {
  const prefix = mentionPrefix(), field = $('body');
  closeMentions();
  if (prefix == null || !active || field.readOnly) return;
  const end = field.selectionStart;
  const rest = /^[a-zA-Z0-9_-]*/.exec(field.value.slice(end))[0];
  field.setRangeText('@' + publicID(person) + ' ', end - prefix.length - 1, end + rest.length, 'end');
  field.focus({ preventScroll: true });
  updateComposer();
}
function mentionAuthor(view, msg) {
  const field = $('body');
  if (view !== active || !canWrite(view.room) || field.readOnly || composing ||
      msg.kind !== 'text' || msg.author.id === me?.id) return;
  const spelling = view.handles?.get(msg.author.id) || publicID(msg.author);
  if (!mentionIDs(field.value).has(spelling)) {
    // Preserve a leading Markdown block instead of splicing into its opening
    // line (such as a heading, quoted paragraph, table, or code fence).
    const separator = /[\r\n]|^(?:[ \t#>`~]|(?:[-+*]|\d+[.)])\s)/.test(field.value) ? '\n\n' : ' ';
    const prefix = '@' + spelling + separator;
    const atStart = field.selectionStart === 0 && field.selectionEnd === 0;
    field.setRangeText(prefix, 0, 0, 'preserve');
    if (atStart) field.setSelectionRange(prefix.length, prefix.length);
  }
  (view.draft.authorMentions ??= new Map()).set(spelling, msg.author.id);
  closeMentions();
  field.focus({ preventScroll: true });
  updateComposer();
}

function selectCandidate(i) {
  selected = (i + candidates.length) % candidates.length;
  const rows = $('mention-options').children;
  for (let j = 0; j < rows.length; ++j) rows[j].setAttribute('aria-selected', String(j === selected));
  $('body').setAttribute('aria-activedescendant', rows[selected].id);
  rows[selected].scrollIntoView({ block: 'nearest' });
}
async function suggest() {
  closeMentions();
  const version = lookup, prefix = mentionPrefix();
  if (prefix == null || !active) return;
  let people;
  try { people = await participants(); }
  catch {
    if (version === lookup) notice('メンション候補を取得できませんでした。');
    return;
  }
  if (lookup !== version || prefix !== mentionPrefix()) return;
  const query = prefix.toLowerCase();
  candidates = people.filter(p => publicID(p).startsWith(query) || p.display_name.toLowerCase().startsWith(query)).slice(0, 16);
  if (!candidates.length) return;
  const menu = $('mention-options');
  menu.replaceChildren(...candidates.map((person, i) => {
    const row = button('', 'mention-option', () => chooseMention(person));
    row.tabIndex = -1;
    row.id = 'option-' + i;
    row.dataset.id = person.id;
    row.setAttribute('role', 'option');
    row.onmousedown = e => e.preventDefault();
    row.append(portrait(person.id), displayName(person));
    return row;
  }));
  menu.hidden = false;
  $('mention').setAttribute('aria-expanded', 'true');
  selectCandidate(0);
}
$('mention').onclick = () => {
  const field = $('body');
  if (field.readOnly || composing) return;
  field.focus({ preventScroll: true });
  if (mentionPrefix() == null) {
    const spacer = /[a-zA-Z0-9_+./-]$/.test(field.value.slice(0, field.selectionStart)) ? ' ' : '';
    field.setRangeText(spacer + '@', field.selectionStart, field.selectionEnd, 'end');
    updateComposer();
  }
  void suggest();
};
$('body').onclick = suggest;
document.addEventListener('pointerdown', e => {
  if (!e.target.closest('#mention-options, #body, #mention')) closeMentions();
  if (!e.target.closest('.action-menu, .more, #emoji-dialog')) closeActions();
});

const MiB = 1024 * 1024, BYTE_LIMIT = 20 * MiB, PART_BYTES = 768 * 1024;
const limitHint = '添付は原本のまま最大4個、合計20 MiBまでです。';
let downloading = false;
const imageTypes = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);
const objectURLs = new Set();
function objectURL(blob) {
  const url = URL.createObjectURL(blob);
  objectURLs.add(url);
  return url;
}
function release(url) {
  if (url && objectURLs.delete(url)) URL.revokeObjectURL(url);
}
function releasePreviews(view) {
  visibleThumbnails.disconnect();
  if (view) for (const record of view.thumbnails.values()) release(record.url);
}
function discardFiles(draft) {
  for (const f of draft.files) release(f.thumbnail);
  draft.files = [];
  draft.fileError = '';
}
function fileLabel(file) {
  const label = el('span', 'file-name');
  label.append(el('bdi', '', file.name), el('small', '', file.size >= MiB
    ? (file.size / MiB).toLocaleString('ja-JP', { maximumFractionDigits: 2 }) + ' MiB' : file.size < 1024
    ? file.size + ' B' : Math.ceil(file.size / 1024).toLocaleString('ja-JP') + ' KiB'));
  return label;
}
function drawFiles(draft) {
  const staged = $('draft-files');
  staged.hidden = !draft.files.length;
  $('file-error').hidden = !draft.fileError;
  $('file-error').textContent = draft.fileError || '';
  if (draft.fileError) $('draft-tray').scrollTop = 0;
  staged.replaceChildren(...draft.files.map(f => {
    const line = el('div', 'file');
    if (f.thumbnail) {
      const img = el('img', 'file-thumb');
      img.alt = '';
      img.src = f.thumbnail;
      img.onerror = () => img.remove();
      line.append(img);
    } else line.append(icon('clip-icon'));
    const remove = button('', 'plain remove-file', () => {
      if (draft.attempt || draft.sending || draft !== active?.draft) return;
      draft.files = draft.files.filter(value => value !== f);
      release(f.thumbnail);
      draft.fileError = '';
      drawFiles(draft);
      updateComposer();
    });
    remove.setAttribute('aria-label', f.file.name + ' の添付を取り消す');
    remove.append(icon('close-icon'));
    remove.disabled = !!(draft.sending || draft.attempt);
    line.append(fileLabel(f.file), remove);
    return line;
  }));
}
function addFiles(files) {
  if (!canWrite(active?.room) || !files.length) return;
  const draft = active.draft;
  if (draft.attempt || draft.sending) return;
  const allFiles = [...draft.files.map(f => f.file), ...files];
  let otherDrafts = 0;
  for (const other of drafts.values()) if (other !== draft) {
    for (const { file } of other.files) otherDrafts += file.size;
  }
  const bytes = allFiles.reduce((sum, file) => sum + file.size, 0);
  let error = '';
  if (allFiles.length > 4 || bytes > BYTE_LIMIT) error = limitHint;
  else if (otherDrafts + bytes > 2 * BYTE_LIMIT) error = 'ほかの部屋の下書きにある添付を送信または取り消してください。';
  else if (files.some(f => !f.size)) error = '空のファイルは添付できません。';
  else if (files.some(f => !f.name.trim() || f.name === '.' || f.name === '..' || [...f.name].length > 180 ||
      /[\\/\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/u.test(f.name))) {
    error = 'ファイル名は180文字以内で、区切り文字や制御文字を含めずに指定してください。';
  }
  if (!error) {
    for (const file of files) stageFile(draft, file);
  }
  draft.fileError = error;
  drawFiles(draft);
  updateComposer();
}
const attachmentMenu = $('attach-menu');
const attachmentTrigger = $('attach');
const attachmentAnchor = attachmentTrigger.parentElement;
const attachmentActions = [...attachmentMenu.querySelectorAll('button')];
let attachmentLayout;

function closeAttachmentMenu(restore = false) {
  if (attachmentMenu.hidden) return;
  const restoreTrigger = restore && attachmentMenu.contains(document.activeElement);
  attachmentMenu.hidden = true;
  attachmentTrigger.setAttribute('aria-expanded', 'false');
  if (restoreTrigger && !attachmentTrigger.disabled) attachmentTrigger.focus({ preventScroll: true });
}

function fitAttachmentMenu() {
  if (attachmentMenu.hidden || attachmentLayout !== undefined) return;
  attachmentLayout = requestAnimationFrame(() => {
    attachmentLayout = undefined;
    if (attachmentMenu.hidden) return;
    const room = $('room');
    if (!canWrite(active?.room) || !room.getClientRects().length || room.inert ||
        $('room-drawer').open || roomInfo.visible) return closeAttachmentMenu();
    const top = Math.max(room.getBoundingClientRect().top, window.visualViewport?.offsetTop || 0);
    const safe = parseFloat(getComputedStyle($('app')).paddingTop) || 0;
    const space = attachmentAnchor.getBoundingClientRect().top - top - safe - 14;
    attachmentMenu.style.setProperty('--attach-space', Math.max(0, space) + 'px');
  });
}

function openAttachmentMenu(focus) {
  if (!canWrite(active?.room) || attachmentTrigger.disabled) return;
  closeMentions();
  closeActions();
  attachmentMenu.hidden = false;
  attachmentTrigger.setAttribute('aria-expanded', 'true');
  fitAttachmentMenu();
  focus?.focus({ preventScroll: true });
}
attachmentTrigger.onclick = e => {
  if (!attachmentMenu.hidden) return closeAttachmentMenu();
  openAttachmentMenu(e.detail === 0 && document.activeElement === attachmentTrigger ? attachmentActions[0] : null);
};
attachmentTrigger.onkeydown = e => {
  if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
  e.preventDefault();
  openAttachmentMenu(attachmentActions[e.key === 'ArrowDown' ? 0 : attachmentActions.length - 1]);
};
attachmentMenu.onkeydown = e => {
  if (e.key === 'Tab') return closeAttachmentMenu(true);
  const i = attachmentActions.indexOf(document.activeElement);
  const n = attachmentActions.length;
  const next = { ArrowDown: (i + 1) % n, ArrowUp: (i + n - 1) % n, Home: 0, End: n - 1 }[e.key];
  if (!Number.isInteger(next)) return;
  e.preventDefault();
  attachmentActions[next].focus();
};

// The browser can move focus on pointerdown (or a compatibility mousedown)
// before click. Don't blur an already-focused composer just to show this menu.
function preserveAttachmentFocus(e) {
  if (e.button === 0 && document.activeElement === $('body')) e.preventDefault();
}
for (const event of ['pointerdown', 'mousedown']) attachmentAnchor.addEventListener(event, preserveAttachmentFocus);
document.addEventListener('pointerdown', e => {
  if (!attachmentAnchor.contains(e.target)) closeAttachmentMenu();
});
document.addEventListener('focusin', e => {
  if (e.target !== $('body') && !attachmentAnchor.contains(e.target)) closeAttachmentMenu();
});
document.addEventListener('visibilitychange', () => { if (document.hidden) closeAttachmentMenu(); });
const attachmentResize = new ResizeObserver(fitAttachmentMenu);
attachmentResize.observe($('room'));
attachmentResize.observe(attachmentAnchor);
window.visualViewport?.addEventListener('resize', fitAttachmentMenu);
window.visualViewport?.addEventListener('scroll', fitAttachmentMenu);
window.addEventListener('resize', fitAttachmentMenu);

for (const [buttonID, pickerID] of [['attach-media', 'pick-media'], ['attach-camera', 'pick-camera'], ['attach-file', 'pick']]) {
  const picker = $(pickerID);
  let originDraft;
  $(buttonID).onclick = () => {
    if (!canWrite(active?.room) || attachmentTrigger.disabled || attachmentMenu.hidden) return;
    originDraft = active.draft;
    closeAttachmentMenu(true);
    // Keep this in the original click's activation for the platform picker.
    picker.click();
  };
  picker.onchange = () => {
    if (!originDraft || originDraft === active?.draft) addFiles(Array.from(picker.files));
    originDraft = undefined;
    picker.value = '';
  };
  picker.addEventListener('cancel', () => { originDraft = undefined; });
}
$('body').onpaste = e => {
  if (!e.clipboardData || $('body').readOnly) return;
  const files = Array.from(e.clipboardData.files);
  if (!files.length) {
    for (const item of e.clipboardData.items) {
      const f = item.kind === 'file' && item.getAsFile();
      if (f) files.push(f);
    }
  }
  if (!files.length) return; // Text-only paste belongs to the browser and IME.
  e.preventDefault();
  closeMentions();
  addFiles(files);
};

// Generate a separate thumbnail once per draft attachment. It must never replace
// the original. Only an acknowledged send may release its draft.
function stageFile(draft, file) {
  const entry = { file };
  draft.files.push(entry);
  if ((!imageTypes.has(file.type) && file.type !== 'image/jpg') || !window.RondclaveMedia) return;
  const session = sessionVersion;
  entry.ready = window.RondclaveMedia.thumbnail(file).then(thumb => {
    if (!thumb || session !== sessionVersion || !draft.files.includes(entry)) return;
    const bytes = Uint8Array.from(atob(thumb.data_base64), c => c.charCodeAt(0));
    if (!avatarTypes.has(thumb.mime) || !bytes.length || bytes.length > 32768) return;
    entry.preview = thumb;
    entry.thumbnail = objectURL(new Blob([bytes], { type: thumb.mime }));
    if (active?.draft === draft) drawFiles(draft);
  }).catch(() => {}); // Unsupported images can still be sent as files.
}

async function encodeBytes(file) {
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (bytes.length !== file.size) throw new Error('read');
  let binary = '';
  for (let i = 0; i < bytes.length; i += 8192) binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return btoa(binary);
}
async function encodeFile(entry) {
  const { file } = entry;
  await entry.ready;
  return { name: file.name, mime: file.type.split(';')[0], data_base64: await encodeBytes(file), thumbnail: entry.preview };
}

function cancelUploads(attempt) {
  if (!attempt?.viewer || !me) return;
  // Deleting an abandoned draft must not delete an acknowledged message,
  // even if this tab never received the final response.
  void api('chat_cancel_upload', { client_msg_id: attempt.client_msg_id }).catch(() => {});
}

// The send key also names this draft's temporary slots. Only the final
// chat_send makes them visible. Never convert a whole large file to JSON.
async function prepareUploads(draft, attempt, session) {
  const files = [];
  const check = () => {
    if (session !== sessionVersion || drafts.get(attempt.room_id) !== draft) throw new Error('expired');
  };
  for (const [slot, entry] of draft.files.entries()) {
    const { file } = entry;
    const mime = file.type.split(';')[0];
    let ack;
    for (let offset = 0; offset < file.size; offset += PART_BYTES) {
      const end = Math.min(offset + PART_BYTES, file.size);
      const body = {
        room_id: attempt.room_id, client_msg_id: attempt.client_msg_id, viewer: attempt.viewer,
        slot, size: file.size, part: offset / PART_BYTES, upload_id: ack?.upload_id,
        data_base64: await encodeBytes(file.slice(offset, end))
      };
      check();
      try {
        ack = await api('chat_upload', body);
      } catch (error) {
        // A dropped acknowledgement isn't a reason to hash a chunk twice.
        check();
        if (rejected(error)) throw error;
        ack = await api('chat_upload', body);
      }
      check();
      if (ack?.received !== end || !/^[a-f0-9]{64}$/.test(ack.upload_id)) throw new Error('upload');
      if (active?.draft === draft) {
        const progress = $('draft-files').children[slot]?.querySelector('small');
        if (progress) progress.textContent = Math.floor(100 * end / file.size) + '%';
      }
    }
    await entry.ready;
    check();
    if (!/^[a-f0-9]{64}$/.test(ack.sha256)) throw new Error('digest');
    files.push({ name: file.name, mime, upload_id: ack.upload_id, sha256: ack.sha256,
      thumbnail: ack.raster === (mime === 'image/jpg' ? 'image/jpeg' : mime) ? entry.preview : undefined });
  }
  return files;
}

async function fileBytes(file, seq, thumbnail = false) {
  const expected = thumbnail ? file.thumbnail : file;
  const max = thumbnail ? 32768 : BYTE_LIMIT;
  if (!Number.isInteger(expected.size) || expected.size <= 0 || expected.size > max) throw new Error('size');
  const key = JSON.stringify([file.id, thumbnail, expected.sha256, expected.mime, expected.size, file.previewable]);
  const saved = fileCache.get(key), epoch = cacheEpoch;
  const chunked = !thumbnail && file.part_bytes !== undefined;
  if (chunked ? file.part_bytes !== PART_BYTES : expected.size > MiB) return;
  const step = chunked ? PART_BYTES : expected.size;
  const scope = viewer();
  let bytes;
  for (let offset = 0; offset < expected.size; offset += step) {
    const part = chunked ? offset / step : undefined;
    const data = await api('chat_attachment', {
      id: file.id, variant: thumbnail ? 'thumbnail' : undefined, part,
      cache: { ...scope, revision: saved ? expected.sha256 : undefined }
    });
    if (epoch !== cacheEpoch) return;
    if (data.not_modified === true) {
      if (!saved || file.id !== data.id || expected.sha256 !== data.revision) return;
      fileCache.delete(key);
      fileCache.set(key, saved);
      return saved.bytes;
    }
    const length = Math.min(step, expected.size - offset);
    if (file.id !== data.id || data.size !== expected.size || expected.sha256 !== data.sha256 ||
        data.part !== part || (chunked && data.part_bytes !== step) ||
        typeof data.data_base64 !== 'string' || data.data_base64.length !== 4 * Math.ceil(length / 3) ||
        data.mime !== expected.mime || (thumbnail ? !data.previewable : !!data.previewable !== !!file.previewable)) return;
    const binary = atob(data.data_base64);
    if (binary.length !== length) return;
    bytes ??= new Uint8Array(expected.size);
    for (let i = 0; i < length; ++i) bytes[offset + i] = binary.charCodeAt(i);
  }
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  if (epoch !== cacheEpoch || Array.from(digest, b => b.toString(16).padStart(2, '0')).join('') !== expected.sha256) return;
  if (bytes.byteLength <= 8 * MiB) rememberPrivate(fileCache, key, { bytes, seq }, bytes.byteLength, 8 * MiB);
  return bytes;
}

// Only material visible in the current room may request a thumbnail. Keep the
// loading slot the same size before and after decode to avoid moving the feed.
const visibleThumbnails = new IntersectionObserver(entries => {
  const view = active;
  if (!view) return;
  for (const { target, isIntersecting } of entries) {
    const record = view.thumbnails.get(target.dataset.fileId);
    if (!record || record.button !== target) continue;
    record.visible = isIntersecting;
    if (isIntersecting) {
      record.failed = false;
      record.lastSeen = performance.now();
    }
  }
  fillThumbnails(view);
}, { root: $('feed') });

function paintThumbnail(record) {
  const image = el('img', 'image-preview');
  image.alt = record.file.name;
  image.onerror = () => {
    if (image.isConnected) image.replaceWith('画像を開く');
  };
  image.src = record.url;
  record.button.replaceChildren(image);
}

function fillThumbnails(view) {
  if (view !== active || document.hidden) return;
  for (const record of view.thumbnails.values()) {
    if (view.loadingThumbs >= 3) break;
    if (record.visible && record.button.isConnected && !record.loading && !record.failed && !record.url) {
      void loadThumbnail(view, record);
    }
  }
}
document.addEventListener('visibilitychange', () => { if (active) fillThumbnails(active); });

async function loadThumbnail(view, record) {
  ++view.loadingThumbs;
  record.loading = true;
  try {
    const bytes = await fileBytes(record.file, record.seq, true);
    if (!bytes || view !== active || view.thumbnails.get(record.file.id) !== record) return;
    record.url = objectURL(new Blob([bytes], { type: record.file.thumbnail.mime }));
    paintThumbnail(record);
    // Keep a bounded cache even when many image-heavy pages have been visited.
    const cached = [...view.thumbnails.values()].filter(item => item.url);
    if (cached.length > 48) {
      const oldest = cached.filter(item => !item.visible).sort((a, b) => a.lastSeen - b.lastSeen)[0];
      if (oldest) {
        release(oldest.url);
        oldest.url = null;
        oldest.button.replaceChildren('画像を開く');
      }
    }
  } catch {
    // A thumbnail failure never fetches the original without a tap.
  } finally {
    record.failed = !record.url;
    record.loading = false;
    --view.loadingThumbs;
    fillThumbnails(view);
  }
}

function attachments(view, files, seq) {
  const list = el('div', 'attachments');
  for (const file of files) {
    const entry = el('div', 'attachment');
    const line = el('div', 'file');
    line.append(icon('clip-icon'), fileLabel(file));
    if (view.archive) {
      entry.append(line);
      list.append(entry);
      continue;
    }
    const save = button('', 'plain download-file', () => fetchFile(false));
    save.setAttribute('aria-label', file.name + ' を保存');
    save.title = 'ファイルを保存';
    save.append(icon('download-icon'));
    const open = button('開く', 'mini preview-file', () => fetchFile(true));
    open.setAttribute('aria-label', file.name + ' を開く');
    open.setAttribute('aria-haspopup', 'dialog');
    if (file.previewable && imageTypes.has(file.mime) && window.RondclaveMedia) {
      const thumb = file.thumbnail;
      if (thumb && avatarTypes.has(thumb.mime)) {
        const { width, height } = thumb;
        const ratio = Number.isInteger(width) && Number.isInteger(height) &&
          width > 0 && height > 0 && width <= 256 && height <= 256 ? width / height : 2;
        open.classList.add('thumbnail');
        open.style.aspectRatio = String(ratio);
        open.style.width = Math.max(52, Math.min(256, Math.round(188 * ratio))) + 'px';
        open.dataset.fileId = file.id;
        open.textContent = '画像を開く';
        const record = view.thumbnails.get(file.id) || { file, seq };
        record.button = open;
        record.visible = false;
        view.thumbnails.set(file.id, record);
        if (record.url) paintThumbnail(record);
        visibleThumbnails.observe(open);
        entry.append(open);
      } else line.append(open);
    }
    line.append(save);
    entry.append(line);
    list.append(entry);

    async function fetchFile(preview) {
      if (view !== active) return;
      if (downloading) return notice('別の添付ファイルを取得中です。');
      const request = preview && ++view.previewVersion;
      downloading = open.disabled = save.disabled = true;
      let bytes;
      try {
        bytes = await fileBytes(file, seq);
      } finally {
        downloading = open.disabled = save.disabled = false;
      }
      if (active !== view || !entry.isConnected || (preview && request !== view.previewVersion)) return;
      if (!bytes) return notice('添付ファイルの整合性を確認できませんでした。');
      const name = file.name.replace(/[\u202a-\u202e\u2066-\u2069/\\]/gu, '_');
      if (!preview) return download([bytes], 'application/octet-stream', '', name);
      if (!file.previewable || !imageTypes.has(file.mime)) return notice('この形式は表示できません。');
      view.previewSeq = seq;
      window.RondclaveMedia.open({ file: new File([bytes], name, { type: file.mime }), trigger: open });
    }
  }
  return list;
}

function closeEmojiDialog(view, seq) {
  const picker = view?.emojiDialog;
  if (picker && (seq === undefined || picker.seq === seq)) picker.close();
}
function myEmoji(msg) {
  return new Set((msg.reactions || []).filter(mine).map(r => r.emoji));
}
function closeActions(restore = false) {
  const owner = document.querySelector('.more[aria-expanded="true"]');
  if (!owner) return;
  owner.setAttribute('aria-expanded', 'false');
  owner.closest('article').querySelector('.action-menu')?.remove();
  if (active && !active.historical) active.following = atBottom();
  if (restore) owner.focus({ preventScroll: true });
}
function startReference(view, msg, quote) {
  if (active !== view || !canWrite(view.room) || !view.entries.has(msg.seq) || msg.kind === 'deleted') return;
  const draft = view.draft;
  if (draft.attempt || draft.sending) return notice('送信結果を確認してください。');
  closeActions();
  clearReplyAlignment();
  draft.quote = quote ? msg : null;
  draft.reply = quote ? null : msg;
  if (!quote) {
    replyAlignment = { view, seq: msg.seq, lead: 0 };
    view.following = false;
  }
  updateComposer();
  $('body').focus({ preventScroll: true });
  if (!quote) alignReply();
}

let replyAlignment;
function alignReply() {
  const pin = replyAlignment;
  if (!pin) return;
  const feed = $('feed'), row = $('msg-' + pin.seq);
  if (pin.view !== active || !row || active.draft.reply?.seq !== pin.seq) return clearReplyAlignment();
  const desired = feed.scrollTop - pin.lead + row.getBoundingClientRect().bottom -
    feed.getBoundingClientRect().bottom + 6;
  const lead = Math.ceil(Math.max(0, -desired));
  if (lead !== pin.lead) {
    pin.lead = lead;
    feed.style.setProperty('--reply-lead', lead + 'px');
  }
  feed.scrollTop = Math.max(0, desired + lead);
  pin.top = feed.scrollTop;
  pin.view.box = feedBox();
}

function clearReplyAlignment() {
  const pin = replyAlignment;
  if (!pin) return;
  replyAlignment = null;
  const feed = $('feed'), top = feed.scrollTop - pin.lead;
  feed.style.removeProperty('--reply-lead');
  if (pin.lead) feed.scrollTop = Math.max(0, top);
}

function mine(reaction) {
  return !!reaction?.users.some(user => user.id === me.id);
}
function whoReacted(reaction) {
  // Preserve stored snapshots, resolving current names for visible participants only.
  return reaction.users.map(user => (active?.names?.get(user.id) || user.display_name) + ' (@' +
    (active?.handles?.get(user.id) || publicID(user)) + ')').join('、');
}
function actionMenu(view, msg, trigger) {
  const wasOpen = trigger.getAttribute('aria-expanded') === 'true';
  closeActions();
  if (wasOpen || view !== active) return;
  trigger.setAttribute('aria-expanded', 'true');
  view.following = false;
  const menu = el('div', 'action-menu');
  menu.id = 'actions-' + msg.seq;
  const picker = el('div', 'emoji-picker');
  const recent = window.RondclaveEmoji?.recent(me.id) || [];
  const shortcuts = new Set([...recent, '👍', '❤️', '😂', '🎉', '👀', '🙏', '🔥']);
  for (const emoji of [...shortcuts].slice(0, 7)) {
    const choice = button(emoji, 'plain emoji', () => react(view, msg, emoji, undefined, choice));
    choice.dataset.emoji = emoji;
    choice.setAttribute('aria-label', emoji + ' でリアクション');
    picker.append(choice);
  }
  const more = button('', 'plain emoji-more', () => {
    if (!window.RondclaveEmoji) return notice('絵文字を読み込めませんでした。画面を再読み込みしてください。');
    if (active !== view || view.emojiDialog || view.reacting.has(msg.seq)) return;
    const dialog = window.RondclaveEmoji.open({
      trigger: more, pressed: myEmoji(msg), sheetMotion,
      choose: (glyph, closing, source) => react(view, view.entries.get(msg.seq), glyph, closing, source),
      dismiss: () => { view.emojiDialog = null; }
    });
    view.emojiDialog = { seq: msg.seq, ...dialog };
  });
  more.replaceChildren(icon('more-icon'));
  more.setAttribute('aria-label', 'ほかの絵文字を選ぶ');
  more.setAttribute('aria-haspopup', 'dialog');
  picker.append(more);
  const reply = button('返信', 'mini reply-action', () => startReference(view, msg, false));
  reply.prepend(icon('reply-icon'));
  const quote = button('引用する', 'mini quote-action', () => startReference(view, msg, true));
  quote.prepend(icon('cite-icon'));
  menu.append(picker, reply, quote, el('div', 'react-who'));
  if (deletable(view, msg)) quote.after(deleteAction(view, msg));
  trigger.closest('article').append(menu);
  updateReactions(view, msg);
  menu.scrollIntoView({ block: 'nearest' });
  // Reveal in place so fast taps on a shortcut are not aimed at a
  // moving hit box while the menu paints.
  inkMotion(menu, [{ opacity: .32 }, { opacity: 1 }], 160);
}

const reactionPops = new WeakMap();
function pressReaction(source) {
  if (!source) return;
  // A press is instant, but it is not a count or a confirmed reaction.
  source.setAttribute('data-pick-pending', '');
  const contact = inkMotion(source.querySelector('.reaction-glyph') || source, [
    { scale: '.86', translate: '0 1px' }, { scale: '1', translate: '0 0' }
  ], 125);
  return () => { contact?.cancel(); source.removeAttribute('data-pick-pending'); };
}
function popReaction(glyph) {
  reactionPops.get(glyph)?.cancel();
  // The emoji jumps; its count, tap target and neighbours do not.
  const motion = inkMotion(glyph, [
    { opacity: .55, scale: '.38', translate: '0 5px', rotate: '-16deg' },
    { opacity: 1, scale: '1.55', translate: '0 -5px', rotate: '9deg', offset: .41, easing: 'ease-in-out' },
    { opacity: 1, scale: '.87', translate: '0 1px', rotate: '-4deg', offset: .73, easing: 'ease-out' },
    { opacity: 1, scale: '1', translate: '0 0', rotate: '0deg' }
  ], 325);
  if (motion) reactionPops.set(glyph, motion);
}

function unstampReaction(chip) {
  if (!chip.isConnected || reducedInkMotion.matches || document.hidden || !chip.animate) return chip.remove();
  // The outgoing mark is decorative. Do not retain stale focus, a handle
  // list, or a button someone can hit while its confirmed removal settles.
  const ghost = el('span', 'reaction-exit', chip.textContent);
  if (chip.getAttribute('aria-pressed') === 'true') ghost.setAttribute('data-stamped', '');
  ghost.setAttribute('aria-hidden', 'true');
  const box = chip.getBoundingClientRect(), group = chip.parentElement;
  ghost.style.width = box.width + 'px';
  ghost.style.height = box.height + 'px';
  ghost.style.borderRadius = getComputedStyle(chip).borderRadius;
  ghost.style.opacity = '0';
  chip.replaceWith(ghost);
  const motion = inkMotion(ghost, [
    { opacity: 1, scale: '1' },
    { opacity: .65, scale: '.9', offset: .35 },
    { opacity: 0, scale: '.64', translate: '0 3px' }
  ], 156);
  const dispose = () => { ghost.remove(); group.hidden = !group.childElementCount; };
  if (!motion) return dispose();
  motion.onfinish = motion.oncancel = dispose;
}

function updateReactions(view, msg, root = $('msg-' + msg.seq), changed) {
  if (active !== view || !root) return;
  const group = root.querySelector('.reactions');
  if (!group) return;
  if (view.emojiDialog?.seq === msg.seq) view.emojiDialog.update(myEmoji(msg));
  const reactions = msg.reactions || [];
  if (reactions.length) group.hidden = false;
  const live = new Map([...group.querySelectorAll('.reaction')].map(chip => [chip.dataset.emoji, chip]));
  const nextKeys = new Set(reactions.map(r => r.emoji));
  const previousFocus = document.activeElement;
  const hadFocus = group.contains(previousFocus);
  for (const [emoji, chip] of live) {
    if (nextKeys.has(emoji)) continue;
    live.delete(emoji);
    if (changed === emoji) unstampReaction(chip);
    else chip.remove();
  }
  let after;
  for (const reaction of reactions) {
    const { emoji, count } = reaction;
    let chip = live.get(emoji);
    if (!chip) {
      chip = el('button', 'reaction');
      chip.type = 'button';
      chip.dataset.emoji = emoji;
      const glyph = el('span', 'reaction-glyph', emoji), value = el('span', 'reaction-count');
      glyph.setAttribute('aria-hidden', 'true');
      value.setAttribute('aria-hidden', 'true');
      chip.append(glyph, ' ', value);
      // react() already guards in-flight work; a temporary disabled button
      // would drop keyboard focus before a confirmed removal can restore it.
      chip.onclick = () => run(() => react(view, view.entries.get(msg.seq), emoji, undefined, chip));
    }
    const value = chip.querySelector('.reaction-count');
    if (value.textContent !== String(count)) value.textContent = count;
    chip.disabled = !canWrite(view.room);
    const pressed = String(mine(reaction));
    if (chip.getAttribute('aria-pressed') !== pressed) chip.setAttribute('aria-pressed', pressed);
    const people = whoReacted(reaction);
    const label = emoji + ' ' + count + '人：' + people;
    if (chip.title !== people) chip.title = people;
    if (chip.getAttribute('aria-label') !== label) chip.setAttribute('aria-label', label);
    let next = after ? after.nextElementSibling : group.firstElementChild;
    while (next?.matches('.reaction-exit')) next = next.nextElementSibling;
    if (next !== chip) group.insertBefore(chip, next);
    after = chip;
    if (changed === emoji) {
      const glyph = chip.querySelector('.reaction-glyph');
      if (pressed === 'true') popReaction(glyph);
      else {
        reactionPops.get(glyph)?.cancel();
        pulseInk(chip);
      }
    }
  }
  group.hidden = !group.childElementCount;
  if (hadFocus && document.activeElement === document.body) {
    const fallback = group.contains(previousFocus) && !previousFocus.disabled ? previousFocus :
      group.querySelector('.reaction:enabled') || root.querySelector('.more');
    fallback?.focus({ preventScroll: true });
  }
  const menu = root.querySelector('.action-menu');
  if (!menu) return;
  for (const b of menu.querySelectorAll('.emoji')) {
    b.setAttribute('aria-pressed', String(mine(reactions.find(r => r.emoji === b.dataset.emoji))));
  }
  menu.querySelector('.react-who').replaceChildren(...reactions.map(r => el('p', '', r.emoji + ' ' + whoReacted(r))));
}
async function readReactions(seqs) {
  try { return await api('chat_reactions', { seqs }); }
  catch (error) {
    if (error.code !== 'TOO_LONG' || seqs.length < 2) throw error;
    const split = seqs.length >> 1;
    return (await readReactions(seqs.slice(0, split))).concat(await readReactions(seqs.slice(split)));
  }
}
async function pollReactions(view) {
  if (view !== active || view?.archive || view?.reacting.size) return;
  // A deletion doesn't advance last_seq. Reconcile the entire retained
  // window, including off-page sources, without downloading all their bodies
  // or reaction lists on every update.
  const tracked = new Set(), visible = [];
  for (const draft of drafts.values()) {
    const target = draft.reply || draft.quote;
    if (target) tracked.add(target.seq);
  }
  for (const hit of $('results').children) tracked.add(Number(hit.dataset.seq));
  if (view?.loaded) {
    const bounds = $('feed').getBoundingClientRect();
    if ($('media-viewer')?.open && view.previewSeq) tracked.add(view.previewSeq);
    for (const msg of view.entries.values()) {
      if (msg.kind === 'deleted') continue;
      tracked.add(msg.seq);
      if (msg.reference && !msg.reference.deleted) tracked.add(msg.reference.seq);
      const region = $('msg-' + msg.seq)?.getBoundingClientRect();
      if (region && region.bottom > bounds.top && region.top < bounds.bottom) visible.push(msg.seq);
    }
  }
  if (visible.length) {
    const version = ++view.reactionVersion;
    const updates = await readReactions(visible);
    if (view !== active) return;
    applyDeletions(new Set(updates.filter(r => r.deleted).map(r => r.seq)));
    for (const result of updates) {
      tracked.delete(result.seq);
      const msg = view.entries.get(result.seq);
      if (version !== view.reactionVersion || !msg || msg.kind === 'deleted' ||
          JSON.stringify(result.reactions) === JSON.stringify(msg.reactions)) continue;
      msg.reactions = result.reactions;
      updateReactions(view, msg);
    }
  }
  const hidden = [...tracked];
  for (let i = 0; i < hidden.length; i += 100) {
    const updates = await api('chat_reactions', { seqs: hidden.slice(i, i + 100), deleted_only: true });
    applyDeletions(new Set(updates.filter(r => r.deleted).map(r => r.seq)));
  }
}
async function react(view, msg, emoji, afterPicker, source) {
  if (!msg || msg.kind === 'deleted') return;
  const seq = msg.seq;
  if (active !== view || view.reacting.has(seq) || !canWrite(view.room)) return;
  const target = !mine(msg.reactions?.find(r => r.emoji === emoji));
  const finishPick = target ? window.RondclaveEmoji?.track(me.id, emoji) : null;
  view.reacting.add(seq);
  ++view.reactionVersion;
  const releasePress = pressReaction(source);
  let result, confirmed = false;
  try {
    try {
      result = await api('chat_react', { seq, emoji, active: target });
    } catch (error) {
      if (active !== view || rejected(error)) throw error;
      [result] = await readReactions([seq]);
    }
    // The request runs in parallel with a normal picker dismissal. Paint
    // the confirmed mark as the dialog hands focus back to the message.
    if (afterPicker) await afterPicker;
    const current = view.entries.get(seq);
    if (view !== active || !current || current.kind === 'deleted') return;
    if (result?.seq !== seq || !Array.isArray(result.reactions)) throw new Error('reaction');
    if (result.deleted) return applyDeletions(new Set([seq]));
    current.reactions = result.reactions;
    confirmed = mine(result.reactions.find(r => r.emoji === emoji)) === target;
    const article = $('msg-' + seq);
    if (article?.querySelector('.action-menu')) closeActions(true);
    updateReactions(view, current, article, confirmed ? emoji : undefined);
    if (!confirmed) notice('リアクションの変更を確認できませんでした。');
  } catch (error) {
    if (afterPicker) await afterPicker;
    throw error;
  } finally {
    view.reacting.delete(seq);
    releasePress?.();
    finishPick?.(confirmed);
  }
}

function deletable(view, msg) {
  return canWrite(view.room) && msg.kind === 'text' && msg.author.id === me.id;
}

const postDeletion = installPostDeletion();
function installPostDeletion() {
  const confirm = deletionConfirmation('post-confirm', '投稿を削除');
  let target;
  const allowed = (view, seq) => {
    const msg = me && view === active && view.entries.get(seq);
    return msg && deletable(view, msg) && !view.deleting.has(seq) ? msg : null;
  };
  function close(restore = false) {
    const old = target;
    target = undefined;
    confirm.close();
    if (!restore || old?.view !== active || old?.session !== sessionVersion) return;
    const more = $('msg-' + old.seq)?.querySelector('.more');
    (more?.getClientRects().length ? more : $('feed')).focus({ preventScroll: true });
  }
  function cancel() { confirm.dismiss(() => close(true)); }
  bindLayer(confirm.dialog, cancel);
  function show(view, seq, trigger) {
    const msg = allowed(view, seq);
    if (!msg || target || confirm.dialog.open) return;
    const source = trigger.getBoundingClientRect();
    target = { view, seq, session: sessionVersion };
    dismissSwipe();
    closeActions();
    const back = button('キャンセル', 'quiet', cancel);
    const commit = button('削除', 'delete-commit', remove);
    confirm.panel.replaceChildren(back, commit);
    const points = Array.from(msg.body.replace(/\s+/g, ' ').trim());
    const snippet = points.length ? points.slice(0, 108).join('') + (points.length > 108 ? '…' : '')
      : msg.attachments?.length ? '添付ファイル ' + msg.attachments.length + '件' : '引用した投稿';
    confirm.show(snippet, msg.attachments?.length
      ? '添付ファイルも削除されます。元には戻せません。' : '元には戻せません。', back, source);
  }
  async function remove() {
    if (!target || confirm.closing || !confirm.dialog.open) return;
    const { view, seq, session } = target;
    if (session !== sessionVersion || !allowed(view, seq)) return close(true);
    close(true);
    view.deleting.add(seq);
    const row = $('msg-' + seq);
    row?.setAttribute('aria-busy', 'true');
    try {
      try {
        const result = await api('chat_delete', { seq });
        if (result?.seq !== seq || result.deleted !== true) throw new Error('unconfirmed');
      } catch (error) {
        if (session !== sessionVersion || rejected(error)) throw error;
        // The server may have committed before the acknowledgement was lost.
        const [result] = await readReactions([seq]);
        if (result?.seq !== seq || result.deleted !== true) throw error;
      }
      if (session === sessionVersion) applyDeletions(new Set([seq]));
    } finally {
      view.deleting.delete(seq);
      row?.removeAttribute('aria-busy');
    }
  }
  return {
    show,
    reset: () => { if (target) close(); },
    reconcile(removed) {
      if (target && (removed?.has(target.seq) || !allowed(target.view, target.seq))) close(true);
    }
  };
}

function deleteAction(view, msg, slide = false) {
  const b = button('削除', slide ? 'swipe-delete' : 'mini danger delete-action',
    () => postDeletion.show(view, msg.seq, b));
  b.prepend(icon('delete-icon'));
  b.setAttribute('aria-label', '投稿 #' + msg.seq + ' を削除');
  b.setAttribute('aria-haspopup', 'dialog');
  b.setAttribute('aria-controls', 'post-confirm');
  if (slide) {
    // A browser may suppress the click immediately after a fling. Require a
    // separate, stationary touch on the revealed button; never use the swipe's
    // own pointerup. Cancel the compatibility click so confirmation opens once.
    let start;
    b.addEventListener('touchstart', e => {
      start = e.touches.length === 1 ? e.touches[0] : null;
    }, { passive: true });
    b.addEventListener('touchend', e => {
      const end = e.changedTouches[0];
      if (!start || !e.cancelable || e.touches.length || !swipe?.open || swipe.action !== b ||
          start.identifier !== end.identifier || Math.hypot(end.clientX - start.clientX, end.clientY - start.clientY) > 10) return;
      e.preventDefault();
      b.click();
    }, { passive: false });
  }
  return b;
}

// A left swipe reveals a button, never commits a deletion. Keep native
// scrolling, room navigation, text selection and controls independent.
let swipe;
function drawerEdgeInset() {
  return installed.matches || navigator.standalone === true ? 4 : 8;
}
function inAppSwipeArea(x, inset = 28) {
  // iPhone Safari can recognize Back/Forward at the physical edges before
  // dispatching any touch events. Leave that strip to the browser.
  const style = getComputedStyle($('app'));
  const left = Math.max(inset, parseFloat(style.paddingLeft));
  const right = Math.max(inset, parseFloat(style.paddingRight));
  return x >= left && x <= innerWidth - right;
}
function deleteSwipeRow(point) {
  return point?.closest('.bubble')?.closest('article.deletable');
}
function dismissSwipe() {
  if (!swipe) return;
  swipe.row.classList.remove('swiping', 'swipe-open');
  swipe.row.style.removeProperty('--reveal');
  swipe.action?.remove();
  swipe = null;
}
document.addEventListener('pointerdown', e => {
  if (e.isPrimary && swipe?.action?.contains(e.target)) return;
  dismissSwipe();
  if (!active || !e.isPrimary || e.pointerType !== 'touch' ||
      viewport?.scale > 1 || !inAppSwipeArea(e.clientX) ||
      !getSelection()?.isCollapsed) return;
  // Touch hit testing can snap a short post to the reply button above it.
  // Decide gesture eligibility at the actual contact point, not that button.
  const point = document.elementFromPoint(e.clientX, e.clientY);
  const row = deleteSwipeRow(point);
  if (!row || point.closest('button,a,pre,.md-table-wrap,.action-menu')) return;
  swipe = { row, id: e.pointerId, x: e.clientX, y: e.clientY, time: e.timeStamp };
});
document.addEventListener('pointermove', e => {
  if (!swipe || swipe.open || swipe.id !== e.pointerId) return;
  const { row, x, y, time } = swipe;
  const dx = x - e.clientX, dy = Math.abs(y - e.clientY);
  if (!swipe.action) {
    if (Math.max(Math.abs(dx), dy) < 9) return;
    if (dx < 1.8 * dy || dx < 0 || e.timeStamp - time > 400 || !getSelection()?.isCollapsed) return dismissSwipe();
    const msg = active?.entries.get(Number(row.id.slice(4)));
    if (!msg || !deletable(active, msg)) return dismissSwipe();
    swipe.action = deleteAction(active, msg, true);
    swipe.action.style.setProperty('--finger', y - row.getBoundingClientRect().top - 24 + 'px');
    row.classList.add('swiping');
    row.append(swipe.action);
  }
  row.style.setProperty('--reveal', Math.min(76, Math.max(0, dx)) + 'px');
});
document.addEventListener('pointerup', e => {
  if (!swipe || swipe.open || swipe.id !== e.pointerId) return;
  const dx = swipe.x - e.clientX;
  if (!swipe.action || dx < 48 || dx < 1.5 * Math.abs(e.clientY - swipe.y)) return dismissSwipe();
  swipe.open = true;
  swipe.row.style.removeProperty('--reveal');
  swipe.row.classList.replace('swiping', 'swipe-open');
});
document.addEventListener('pointercancel', dismissSwipe);
document.addEventListener('focusin', e => {
  if (swipe?.open && !swipe.action.contains(e.target)) dismissSwipe();
});
$('feed').addEventListener('scroll', dismissSwipe);
window.addEventListener('blur', dismissSwipe);

// Use a bubble for reply and the surrounding chat surface for room navigation.
// A fixed axis lock leaves links, text selection, zoom and vertical scroll alone.
const swipeReplyReduced = matchMedia('(prefers-reduced-motion: reduce)');
const swipeReplyControl = 'button,a,pre,.md-table-wrap,.attachments,.action-menu,input,textarea,select,[contenteditable]';
const swipeReplyDistance = 48;
let replyGesture, bubbleTouch;
function replyBubble(point) {
  return point?.closest('article.message:not(.deleted) .bubble');
}
function stopReplyGesture(animate = false) {
  const g = replyGesture;
  if (!g) return;
  replyGesture = null;
  if (g.cue && animate && !swipeReplyReduced.matches && Number(g.cue.style.opacity) > 0) {
    const fade = g.cue.animate?.([{ opacity: g.cue.style.opacity }, { opacity: 0 }],
      { duration: 135, easing: 'ease-out' });
    if (fade) fade.finished.then(() => g.cue.remove(), () => g.cue.remove());
    else g.cue.remove();
  } else g.cue?.remove();
  g.bubble.removeAttribute('data-swipe-reply');
  g.bubble.style.removeProperty('--reply-shift');
  if (animate && g.shift && !swipeReplyReduced.matches)
    g.bubble.animate?.([{ translate: g.shift + 'px 0' }, { translate: '0 0' }],
      { duration: 195, easing: 'cubic-bezier(.2,.78,.25,1)' });
}
function canSwipeReply() {
  return phone.matches && active?.loaded && canWrite(active.room) && !active.draft.sending && !active.draft.attempt &&
    !roomInfo.visible && !swipe?.open && !composing && !candidates.length && !document.hidden &&
    !document.querySelector('dialog[open], .action-menu') &&
    !document.documentElement.hasAttribute('data-zoomed') && getSelection()?.isCollapsed;
}
const messageFeed = $('feed');
let authorTap, feedScrollAt = -Infinity, feedScrollTop = 0;
const mentionTapSlop = 8, mentionScrollQuiet = 120;
const movedOffTap = (e, tap) => Math.hypot(e.clientX - tap.x, e.clientY - tap.y) >= mentionTapSlop;
const overAuthor = (e, action) => document.elementFromPoint(e.clientX, e.clientY)?.closest('.author-mention') === action;
document.addEventListener('pointerdown', e => {
  authorTap = null;
  const action = e.target.closest('#feed .author-mention');
  if (!action || !e.isPrimary || e.button !== 0 || !overAuthor(e, action) ||
      (e.pointerType !== 'mouse' && performance.now() - feedScrollAt < mentionScrollQuiet) ||
      viewport?.scale > 1 || !getSelection()?.isCollapsed) return;
  authorTap = { action, view: active, id: e.pointerId, x: e.clientX, y: e.clientY, top: messageFeed.scrollTop };
}, true);
document.addEventListener('pointermove', e => {
  if (authorTap?.id === e.pointerId && movedOffTap(e, authorTap)) authorTap = null;
}, true);
document.addEventListener('pointerup', e => {
  const tap = authorTap;
  if (tap?.id !== e.pointerId) return;
  if (movedOffTap(e, tap) || !overAuthor(e, tap.action) || Math.abs(messageFeed.scrollTop - tap.top) >= 1) authorTap = null;
  else tap.ready = true;
}, true);
const cancelAuthorTap = () => { authorTap = null; };
document.addEventListener('pointercancel', cancelAuthorTap, true);
document.addEventListener('lostpointercapture', e => {
  if (authorTap?.id === e.pointerId && !authorTap.ready) cancelAuthorTap();
}, true);
document.addEventListener('visibilitychange', cancelAuthorTap);
window.addEventListener('blur', cancelAuthorTap);
messageFeed.addEventListener('scroll', () => {
  const top = messageFeed.scrollTop;
  if (top !== feedScrollTop) {
    feedScrollTop = top;
    feedScrollAt = performance.now();
    cancelAuthorTap();
  }
}, { passive: true });

function authorMentionButton(view, msg, label) {
  const action = el('button', 'author-mention');
  action.type = 'button';
  action.append(label, el('span', 'sr-only', ' をメンション'));
  // Preserve an already focused composer (including iOS's keyboard).
  action.onmousedown = e => { if (document.activeElement === $('body')) e.preventDefault(); };
  action.onclick = e => {
    const tap = authorTap;
    cancelAuthorTap();
    // Keyboard and assistive-technology activation need no pointer record.
    if ((e.pointerType || e.detail) && (!tap?.ready || tap.action !== action || tap.view !== view ||
        Math.abs(messageFeed.scrollTop - tap.top) >= 1)) return;
    mentionAuthor(view, msg);
  };
  return action;
}
document.addEventListener('pointerdown', e => {
  stopReplyGesture();
  bubbleTouch = null;
  if (!e.isPrimary || e.pointerType !== 'touch' || !canSwipeReply() || !inAppSwipeArea(e.clientX)) return;
  const point = document.elementFromPoint(e.clientX, e.clientY);
  const bubble = replyBubble(point);
  const row = bubble?.closest('article');
  if (!row || point.closest(swipeReplyControl)) return;
  const msg = active.entries.get(Number(row.id.slice(4)));
  if (!msg || msg.kind === 'deleted') return;
  bubbleTouch = { row, x: e.clientX, y: e.clientY };
  const distance = Math.min(swipeReplyDistance, Math.max(30, innerWidth - e.clientX - 4));
  replyGesture = { view: active, msg, row, bubble, distance, id: e.pointerId, x: e.clientX, y: e.clientY, time: e.timeStamp };
}, true);
document.addEventListener('pointermove', e => {
  const g = replyGesture;
  if (!g || e.pointerId !== g.id) return;
  if (!canSwipeReply() || active !== g.view || !g.row.isConnected) return stopReplyGesture();
  const dx = e.clientX - g.x, dy = Math.abs(e.clientY - g.y);
  if (!g.cue) {
    if (Math.max(Math.abs(dx), dy) < 9) return;
    if (dx < 1.8 * dy || dx < 0 || e.timeStamp - g.time > 420) return stopReplyGesture();
    clearReplyAlignment();
    const row = g.row.getBoundingClientRect(), bubble = g.bubble.getBoundingClientRect();
    g.cue = el('span', 'reply-gesture-cue');
    g.cue.setAttribute('aria-hidden', 'true');
    g.cue.style.left = Math.max(0, bubble.left - row.left + 4) + 'px';
    g.cue.style.top = Math.max(0, Math.min(row.height - 30, g.y - row.top - 15)) + 'px';
    g.cue.append(icon('reply-icon'));
    g.row.append(g.cue);
    g.bubble.setAttribute('data-swipe-reply', '');
  }
  g.shift = swipeReplyReduced.matches ? 0 : Math.min(64, Math.max(0, dx));
  g.bubble.style.setProperty('--reply-shift', g.shift + 'px');
  g.cue.style.opacity = String(Math.min(1, Math.max(0, (dx - 9) / 34)));
  g.cue.toggleAttribute('data-ready', dx >= g.distance && dx > 1.6 * dy);
});
document.addEventListener('pointerup', e => {
  const g = replyGesture;
  if (!g || e.pointerId !== g.id) return;
  const dx = e.clientX - g.x;
  const commits = g.cue && canSwipeReply() && active === g.view && g.row.isConnected &&
    dx >= g.distance && dx > 1.6 * Math.abs(e.clientY - g.y);
  stopReplyGesture(true);
  // Keep focus in the trusted release event: iOS only opens the software
  // keyboard for this focus while handling the touch, not after an animation.
  if (commits) startReference(g.view, g.msg, false);
});
document.addEventListener('pointercancel', () => stopReplyGesture(true));
document.addEventListener('lostpointercapture', e => {
  if (replyGesture?.id === e.pointerId) stopReplyGesture(true);
});
document.addEventListener('visibilitychange', () => stopReplyGesture());
window.addEventListener('blur', () => stopReplyGesture());
phone.addEventListener('change', () => stopReplyGesture());
messageFeed.addEventListener('touchmove', e => {
  if (e.touches.length !== 1) {
    bubbleTouch = null;
    return stopReplyGesture();
  }
  const touch = bubbleTouch;
  if (touch?.row.isConnected && !touch.axis) {
    const point = e.touches[0], dx = Math.abs(point.clientX - touch.x), dy = Math.abs(point.clientY - touch.y);
    if (Math.max(dx, dy) >= 9) touch.axis = dx >= 1.8 * dy ? 'x' : 'y';
  }
  // Prevent a horizontal bubble fling (even in a direction without an
  // action) from being interpreted as a scroll that swallows the next tap.
  // Physical edges, zoom, and horizontally scrollable content never opt in.
  if (replyGesture?.cue || (touch?.row.isConnected && touch.axis === 'x')) {
    if (e.cancelable) e.preventDefault();
  } else if (!touch || touch.axis === 'y') clearReplyAlignment();
}, { passive: false });
for (const type of ['touchend', 'touchcancel']) messageFeed.addEventListener(type, () => { bubbleTouch = null; });
messageFeed.addEventListener('wheel', clearReplyAlignment, { passive: true });
messageFeed.addEventListener('keydown', e => {
  if (['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' '].includes(e.key)) clearReplyAlignment();
});

// Reuse the live room list so grants, unread counts and the active room stay
// in sync. Opening the drawer never navigates or re-creates the conversation.
const roomDrawer = installRoomDrawer();
function installRoomDrawer() {
  const dialog = $('room-drawer'), panel = $('sidebar'), shade = $('drawer-shade');
  const opener = $('open-drawer'), head = panel.querySelector('.sidebar-head');
  const behind = $('split').querySelector('main');
  const reduce = matchMedia('(prefers-reduced-motion: reduce)');
  let drag, motion, dim, stackMotion, progress = 0, swiped = false;
  const inks = ['underline', 'underline-sweep', 'underline-wave', 'underline-dry'];
  let choice, settledInk, latestInk;
  const currentInk = () => settledInk && settledInk.id === active?.id ? settledInk.ink : inks[0];

  function nextInk() {
    // An abandoned choice should not repeat immediately, but neither should the
    // mark still visible on the active room. Pick only at deliberate selection.
    const available = inks.filter(ink => ink !== latestInk && (!active || ink !== currentInk()));
    return latestInk = available[Math.floor(Math.random() * available.length)];
  }
  function underline(ink) {
    const stroke = icon(ink);
    stroke.setAttribute('class', 'selected-stroke');
    return stroke;
  }
  function link(cls, room, seq) {
    const b = el('button', cls);
    b.type = 'button';
    const label = el(cls === 'room-link' ? 'span' : 'strong', 'room-name', room.name);
    b.append(label);
    if (cls === 'room-link' && room.id === active?.id) {
      b.setAttribute('aria-current', 'page');
      label.append(underline(currentInk()));
    }
    // A live unread-count refresh can rebuild this row while the pen is moving.
    if (choice?.id === room.id && choice.cls === cls && choice.seq === seq) label.append(choice.pen);
    b.onclick = () => run(() => choose(label, cls, room.id, seq));
    return b;
  }
  function cancelChoice() {
    if (!choice) return;
    choice.pen.remove();
    choice.animation.cancel();
    choice = null;
  }
  async function choose(label, cls, id, seq) {
    if (choice?.pen.parentNode === label || dialog.open && motion && !progress) return;
    cancelChoice();
    const ink = nextInk();
    if (!reduce.matches && label.animate && !document.hidden) {
      const pen = underline(ink);
      pen.classList.add('drawing');
      label.append(pen);
      // Reveal the existing hand-drawn mark without stretching it. Leave the
      // completed tip visible for a beat before the board begins to turn.
      const animation = pen.animate([
        { clipPath: 'inset(0 100% 0 0)' },
        { clipPath: 'inset(0 0% 0 0)', offset: .84 },
        { clipPath: 'inset(0 0% 0 0)' }
      ], { duration: 225, easing: 'cubic-bezier(.32,.14,.48,1)' });
      choice = { id, cls, seq, pen, animation };
      try { await animation.finished; }
      catch {
        if (choice?.animation === animation) cancelChoice();
        return;
      }
      if (choice?.animation !== animation) return;
      const visible = pen.getClientRects().length;
      cancelChoice();
      if (!visible || document.hidden || document.querySelector('dialog[open]:not(#room-drawer)')) return;
    }
    const allowed = rooms.find(r => r.id === id);
    if (!allowed) return;
    settledInk = { id, ink };
    // Re-selecting the active room closes the drawer without redrawing its rows.
    // Keep the completed mark there too, without resetting the list or the feed.
    if (id === active?.id) panel.querySelector('.room-link[aria-current] .selected-stroke use')?.setAttribute('href', '#' + ink);
    return roomDrawer.select(allowed, seq);
  }
  function mount() {
    if (dialog.open) return;
    dialog.append(panel);
    head.append($('notices'));
    dialog.showModal();
    opener.setAttribute('aria-expanded', 'true');
    head.focus({ preventScroll: true });
    panel.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest' });
  }
  function reveal(value) {
    progress = Math.min(1, Math.max(0, value));
    Object.assign(panel.style, boardFace(progress - 1));
    shade.style.opacity = progress;
    Object.assign(behind.style, boardFace(progress));
  }
  function stop() {
    if (!motion) return;
    reveal(Number(getComputedStyle(shade).opacity));
    motion.onfinish = null;
    motion.cancel();
    dim.cancel();
    stackMotion?.cancel();
    motion = dim = stackMotion = null;
  }
  function reset() {
    cancelChoice();
    drag = null;
    stop();
    if (!dialog.open) return false;
    roomOrder.reset();
    dialog.close();
    $('split').prepend(panel, $('notices'));
    opener.setAttribute('aria-expanded', 'false');
    panel.style.removeProperty('transform');
    shade.style.removeProperty('opacity');
    behind.style.removeProperty('transform');
    progress = 0;
    return true;
  }
  function settle(open) {
    cancelChoice();
    drag = null;
    stop();
    if (open) mount();
    if (!dialog.open) return;
    const from = progress;
    reveal(open ? 1 : 0);
    function done() {
      motion = dim = stackMotion = null;
      if (open) return;
      reset();
      if (phone.matches && !inbox.open) (active?.archive ? $('archive-return') : opener).focus({ preventScroll: true });
      if (active) void run(() => mark(active));
    }
    if (reduce.matches || !panel.animate || progress === from) return done();
    // Retreat a short, abandoned drag quickly, without trapping the next tap.
    const options = boardTiming(progress - from);
    motion = panel.animate([boardFace(from - 1), boardFace(progress - 1)], options);
    dim = shade.animate({ opacity: [from, progress] }, options);
    stackMotion = behind.animate([boardFace(from), boardFace(progress)], options);
    motion.onfinish = done;
  }
  function eligible() {
    return me && phone.matches && !document.hidden && !roomInfo.turning &&
      !document.querySelector('dialog[open]:not(#room-drawer), .action-menu') &&
      (active || page === 'welcome' || dialog.open) && !swipe?.open && !composing && !candidates.length &&
      !document.documentElement.hasAttribute('data-zoomed') && getSelection()?.isCollapsed;
  }
  function finishTurn(open) {
    const info = drag.info;
    drag = null;
    if (info) roomInfo.settle(open);
    else settle(open);
  }
  function cancel() {
    if (drag?.locked) finishTurn(drag.closing);
    else drag = null;
  }
  document.addEventListener('pointerdown', e => {
    if (choice && !choice.pen.closest('button')?.contains(e.target)) cancelChoice();
    cancel(); // A second contact never commits the first gesture.
    swiped = false;
    if (e.pointerType !== 'touch' || !e.isPrimary || !eligible() || !inAppSwipeArea(e.clientX, drawerEdgeInset())) return;
    const point = document.elementFromPoint(e.clientX, e.clientY);
    if (!point) return;
    const closing = dialog.open || roomInfo.visible;
    let left = dialog.open, right = roomInfo.visible;
    if (dialog.open) {
      if (!dialog.contains(point) || point.closest('a,pre,.md-table-wrap,input,textarea,select,[contenteditable],.room-order,.room-order-options')) return;
    } else if (roomInfo.visible) {
      if (!point.closest('#room-info') || point.closest(swipeReplyControl + ',summary,label')) return;
    } else {
      const control = point.closest(swipeReplyControl);
      if (!point.closest('#welcome, #feed, #room > .pane-header') ||
          (control && !control.matches('.author-mention'))) return;
      // Assign ownership at contact, not after a short/abandoned delete or
      // reply. Only the bubble reserves right, and left if deletable.
      right = !replyBubble(point);
      left = !!active && !active.archive && !deleteSwipeRow(point);
      if (!left && !right) return;
    }
    drag = { closing, left, right, view: active, id: e.pointerId, x: e.clientX, y: e.clientY, time: e.timeStamp };
  }, true);
  document.addEventListener('pointermove', e => {
    if (!drag || drag.id !== e.pointerId) return;
    const delta = e.clientX - drag.x, dy = Math.abs(e.clientY - drag.y);
    if (!eligible() || drag.view !== active) return cancel();
    if (!drag.locked) {
      if (Math.max(Math.abs(delta), dy) < 10) return;
      if (e.timeStamp - drag.time > 400 || dy >= 18 && dy > 1.2 * Math.abs(delta)) return cancel();
      if (Math.abs(delta) < 1.6 * dy) return;
      if (delta < 0 ? !drag.left : !drag.right) return cancel();
      swiped = true;
      drag.locked = true;
      drag.sign = Math.sign(delta);
      drag.info = drag.closing ? roomInfo.visible : delta < 0;
      if (!drag.info) {
        cancelChoice();
        stop();
        if (!reduce.matches) mount();
      }
      drag.width = drag.info ? behind.offsetWidth : panel.offsetWidth;
    }
    if (reduce.matches) return;
    const distance = delta * drag.sign / drag.width;
    const value = drag.closing ? 1 - distance : distance;
    if (drag.info) roomInfo.reveal(value);
    else reveal(value);
  });
  document.addEventListener('pointerup', e => {
    if (!drag || drag.id !== e.pointerId) return;
    if (!drag.locked || !eligible() || drag.view !== active) return cancel();
    const dx = (e.clientX - drag.x) * drag.sign;
    const accept = dx >= Math.min(112, innerWidth * .24) && dx > 1.8 * Math.abs(e.clientY - drag.y);
    finishTurn(accept !== drag.closing);
  });
  // Consume a horizontal fling only after axis lock. Otherwise Chromium
  // can eat the user's next tap, including a tap on the revealed room list.
  for (const surface of [$('welcome'), $('feed'), $('room').querySelector('.pane-header'), $('room-info'), dialog]) surface.addEventListener('touchmove', e => {
    if (swiped && e.cancelable && e.touches.length === 1) e.preventDefault();
  }, { passive: false });
  // A swipe across a room button must not also activate it.
  dialog.addEventListener('click', e => {
    if (swiped && e.detail) { e.preventDefault(); e.stopPropagation(); }
  }, true);
  document.addEventListener('pointercancel', cancel);
  document.addEventListener('keydown', e => {
    if (e.key !== 'Enter' && e.key !== ' ') cancelChoice();
  }, true);
  document.addEventListener('visibilitychange', cancelChoice);
  document.addEventListener('visibilitychange', cancel);
  window.addEventListener('blur', cancel);
  phone.addEventListener('change', () => {
    // A width change may precede pointercancel during a turn.
    if (drag?.info) cancel();
    reset();
  });
  opener.onclick = () => {
    if (!me || !phone.matches || document.hidden || roomInfo.visible || document.querySelector('dialog[open]')) return;
    closeActions();
    closeMentions();
    dismissSwipe();
    settle(true);
  };
  shade.onclick = () => settle(false);
  dialog.oncancel = e => { e.preventDefault(); settle(false); };
  return {
    reset, link,
    initial() { mount(); reveal(1); },
    close() { settle(false); },
    select(room, seq) {
      if (dialog.open && !active?.archive && room.id === active?.id && !seq) return settle(false);
      const load = openRoom(room, seq, { keepDrawer: true });
      if (dialog.open) settle(false);
      return load;
    }
  };
}

// On browsers that expose a cancellable start, reserve the outer edge
// before history navigation begins. OS-owned gestures may never reach us.
// Keep native controls, selection, media zoom and horizontal scrollers usable.
document.addEventListener('touchstart', e => {
  if (e.touches.length !== 1 || !e.cancelable || e.defaultPrevented ||
      root.hasAttribute('data-zoomed') || !getSelection()?.isCollapsed) return;
  const x = e.touches[0].clientX;
  const edge = phone.matches && e.target.closest('#welcome,#feed,#room > .pane-header,#room-drawer,#room-info')
    ? drawerEdgeInset() : 18;
  if (x >= edge && x <= innerWidth - edge) return;
  if (e.target.closest('button,input,textarea,label,select,a,summary,[contenteditable],#media-stage,pre,.md-table-wrap')) return;
  e.preventDefault();
}, { capture: true, passive: false });

// Limit WebKit's page pinch on app surfaces at normal scale. The media viewer
// owns its own pinch, and the browser's zoom controls are untouched.
if ('GestureEvent' in window && navigator.maxTouchPoints) {
  document.addEventListener('gesturestart', e => {
    if (e.cancelable && e.target.closest('#app, #gate, dialog') && !e.target.closest('#media-stage') &&
        !document.documentElement.hasAttribute('data-zoomed')) e.preventDefault();
  }, { passive: false });
}

function renderDeleted(article) {
  const meta = article.querySelector('.meta');
  const mention = meta.querySelector('.author-mention');
  if (mention) mention.replaceWith(mention.firstElementChild);
  const date = article.querySelector('.delivery time');
  if (date) meta.append(date);
  for (const action of article.querySelectorAll('.post-actions, .action-menu')) action.remove();
  delete article.dataset.groupAuthor;
  article.classList.remove('deletable');
  article.classList.add('deleted');
  article.querySelector('.entry').replaceChildren(meta, el('p', 'deleted-label', '削除された投稿'));
}
function applyDeletions(seqs) {
  if (!seqs.size) return;
  postDeletion.reconcile(seqs);
  if ([...seqs].some(seq => active?.entries.get(seq)?.kind === 'text') ||
      [...pageCache.values()].some(page => page.seqs.some(seq => seqs.has(seq))) ||
      [...fileCache.values()].some(file => seqs.has(file.seq))) dropCache();
  const view = active;
  const results = $('results');
  const previous = results.childElementCount;
  for (const hit of [...results.children]) if (seqs.has(Number(hit.dataset.seq))) hit.remove();
  if (previous !== results.childElementCount) searchCount(results.childElementCount, results.hasAttribute('data-more'));
  for (const draft of drafts.values()) {
    if (!seqs.has((draft.reply || draft.quote)?.seq)) continue;
    draft.reply = draft.quote = null;
    if (view?.draft === draft) {
      updateComposer();
      notice('参照先の投稿が削除されたため、返信・引用を解除しました。');
    }
  }
  if (!view?.loaded) return;
  const feed = $('feed'), top = feed.getBoundingClientRect().top;
  const anchor = [...all('#messages article')].find(row => row.getBoundingClientRect().bottom > top);
  const y = anchor?.getBoundingClientRect().top;
  if (seqs.has(view.previewSeq)) window.RondclaveMedia?.close();
  let changed = false;
  for (const seq of seqs) {
    const msg = view.entries.get(seq);
    if (!msg || msg.kind === 'deleted') continue;
    const row = $('msg-' + seq);
    if (swipe?.row === row) dismissSwipe();
    closeEmojiDialog(view, seq);
    const focused = row.contains(document.activeElement);
    for (const file of msg.attachments || []) {
      const record = view.thumbnails.get(file.id);
      if (!record) continue;
      visibleThumbnails.unobserve(record.button);
      release(record.url);
      view.thumbnails.delete(file.id);
    }
    Object.assign(msg, { kind: 'deleted', body: '', reply_to: null, quote_of: null,
      reference: null, mentions: [], reactions: [], attachments: [] });
    view.receipts.delete(seq);
    renderDeleted(row);
    changed = true;
    if (focused) {
      row.tabIndex = -1;
      row.focus({ preventScroll: true });
    }
  }
  for (const msg of view.entries.values()) {
    if (!seqs.has(msg.reference?.seq)) continue;
    Object.assign(msg.reference, { deleted: true, body: '', truncated: false });
    $('msg-' + msg.seq).querySelector('.quote').textContent = referenceLabel(view, msg);
  }
  if (changed) updatePostGroups();
  if (anchor && !view.following) feed.scrollTop += anchor.getBoundingClientRect().top - y;
}

function referenceLabel(view, msg) {
  const reference = msg.reply_to || msg.quote_of;
  const ref = view.entries.get(reference) || msg.reference;
  return (msg.quote_of ? '引用 ・ ' : '返信 ・ ') + (ref ? preview(ref) : '#' + reference);
}
function preview(msg) {
  if (msg.kind === 'deleted' || msg.deleted) return '削除された投稿';
  return (active?.names?.get(msg.author.id) || msg.author.display_name) + '：' + (msg.body.replace(/\s+/g, ' ').slice(0, 90) ||
    msg.attachments?.[0]?.name || 'メッセージ #' + msg.seq);
}
function writePost(msg, view) {
  const own = msg.author.id === me.id;
  const article = el('article', own ? 'message mine' : 'message');
  article.id = 'msg-' + msg.seq;
  if (msg.kind === 'text') article.dataset.groupAuthor = msg.author.id;
  const line = el('div', 'message-line');
  const avatar = portrait(msg.author.id, !!view.archive);
  const entry = el('div', 'entry');
  const meta = el('div', 'meta');
  const date = el('time', '', clock.format(new Date(msg.created_at)));
  date.dateTime = msg.created_at;
  date.title = new Date(msg.created_at).toLocaleString('ja-JP') + ' · #' + msg.seq;
  const id = handle(msg.author);
  const mentionable = !own && msg.kind === 'text' && canWrite(view.room);
  meta.append(nameLabel(msg.author), mentionable ? authorMentionButton(view, msg, id) : id, date);
  entry.append(meta);
  line.append(avatar, entry);
  article.append(line);
  if (msg.kind === 'deleted') {
    renderDeleted(article);
    return article;
  }
  const removable = deletable(view, msg);
  article.classList.toggle('deletable', removable);
  // The action hitbox belongs to the bubble, not to the (often wider)
  // author or reaction row. Keep its distance identical in a visual run.
  const contents = el('div', 'bubble-line');
  if (canWrite(view.room)) {
    const more = button('', 'more', () => actionMenu(view, msg, more));
    const actionsLabel = removable ? '返信・引用・リアクション・削除' : '返信・引用・リアクション';
    more.setAttribute('aria-label', 'メッセージ #' + msg.seq + ' の操作（' + actionsLabel + '）');
    more.setAttribute('aria-expanded', 'false');
    more.setAttribute('aria-controls', 'actions-' + msg.seq);
    more.title = actionsLabel;
    more.append(icon('more-icon'));
    const actions = el('div', 'post-actions');
    actions.append(more);
    contents.append(actions);
  }
  if (own && msg.kind === 'text') {
    const stamp = el('div', 'delivery');
    if (!view.archive) stamp.append(el('span', 'read-count', view.receipts.get(msg.seq)));
    stamp.append(date);
    contents.append(stamp);
  }
  const bubble = el('div', 'bubble');
  const reference = msg.reply_to || msg.quote_of;
  if (reference) {
    const quote = button(referenceLabel(view, msg), msg.quote_of ? 'quote explicit' : 'quote', () => {
      if (!$('msg-' + reference)) return openRoom(view.room, reference, { archive: view.archive });
      focusPost(reference);
    });
    bubble.append(quote);
  }
  bubble.append(textWithMentions(msg));
  if (msg.attachments?.length) bubble.append(attachments(view, msg.attachments, msg.seq));
  contents.prepend(bubble);
  entry.append(contents);
  if (!view.archive) {
    entry.append(el('div', 'reactions'));
    updateReactions(view, msg, article);
  }
  return article;
}

function updatePostGroups() {
  // Keep each sequence as a separate message and interaction target.
  // A date divider, deletion or non-text entry breaks a visual run.
  let previous;
  for (const row of $('messages').children) {
    const author = row.dataset.groupAuthor;
    const joins = !!author && author === previous?.dataset.groupAuthor;
    if (row.matches('article')) {
      row.classList.toggle('continued', joins);
      const mention = row.querySelector('.author-mention');
      if (mention) mention.tabIndex = joins ? -1 : 0;
    }
    if (previous?.matches('article')) previous.classList.toggle('continues', joins);
    previous = row;
  }
  previous?.classList.remove('continues');
}

let postSpotlightTimer;
function clearPostSpotlight() {
  clearTimeout(postSpotlightTimer);
  $('messages').querySelector('.message.focused')?.classList.remove('focused');
}
messageFeed.addEventListener('pointerdown', clearPostSpotlight, { capture: true, passive: true });

function focusPost(seq) {
  clearReplyAlignment();
  const target = $('msg-' + seq);
  if (!target) return;
  clearPostSpotlight();
  target.classList.add('focused');
  target.scrollIntoView({ block: 'center' });
  // Update following now, before a layout observer can restore the old
  // scroll position. A jump that stays at the bottom still follows live posts.
  if (active) active.following = atBottom() && !active.historical;
  if (focusRoot.dataset.focusInput === 'keyboard') {
    target.tabIndex = -1;
    target.focus({ preventScroll: true });
    if (document.activeElement === target) {
      target.addEventListener('blur', () => target.classList.remove('focused'), { once: true });
      return;
    }
  }
  // Touch jumps get a brief tint, not a persistent keyboard focus ring.
  postSpotlightTimer = setTimeout(clearPostSpotlight, 1100);
}

function atBottom() {
  const f = $('feed');
  return f.scrollHeight - f.clientHeight - f.scrollTop < 32;
}

function hasNewerPosts(view) {
  return view.newer || (view.archive ? view.archiveHead : rooms.find(room => room.id === view.id)?.last_seq) > view.last;
}

function syncLatest(view = active) {
  if (active !== view) return;
  const button = $('latest');
  const last = view?.last && $('messages').lastElementChild;
  const feed = $('feed');
  // Read/pagination controls can extend below the actual latest message.
  const show = view?.loaded && (hasNewerPosts(view) || (last &&
    last.getBoundingClientRect().bottom > feed.getBoundingClientRect().bottom + 1));
  if (!show && document.activeElement === button) feed.focus({ preventScroll: true });
  button.hidden = !show;
}

// Receipts are not unread cursors. Wait for the viewport to settle; never
// acknowledge intervening history on a jump, search, or "mark all" action.
function scheduleReads() {
  const view = active;
  if (!view || view.archive) return;
  clearTimeout(view.readTimer);
  view.readTimer = setTimeout(() => syncReads(view), 250);
}
document.addEventListener('visibilitychange', scheduleReads);
document.addEventListener('close', scheduleReads, true);

function exposedPosts(view) {
  const feed = $('feed').getBoundingClientRect();
  const top = Math.max(feed.top, document.querySelector('#room > .pane-header').getBoundingClientRect().bottom);
  const bottom = Math.min(feed.bottom, window.innerHeight);
  const seqs = [];
  if (bottom <= top) return seqs;
  for (const msg of view.entries.values()) {
    if (msg.kind !== 'text' || view.receipts.get(msg.seq) === null) continue;
    const bubble = $('msg-' + msg.seq)?.querySelector('.bubble');
    if (!bubble) continue;
    const rect = bubble.getBoundingClientRect();
    const start = Math.max(rect.top, top), end = Math.min(rect.bottom, bottom);
    // A sliver behind the floating header isn't a view. For a tall post
    // use the available viewport, rather than requiring the entire body.
    if (end - start < Math.min(rect.height, bottom - top) / 2) continue;
    const hit = document.elementFromPoint(rect.left + rect.width / 2, (start + end) / 2);
    if (bubble.contains(hit)) seqs.push(msg.seq);
  }
  return seqs;
}

async function syncReads(view) {
  if (view !== active || view.archive || !view.loaded || !visible() || document.visibilityState !== 'visible' ||
      page !== 'room' || roomInfo.visible || document.querySelector('dialog[open]')) return;
  if (view.reading) { view.checkAgain = true; return; }
  const seqs = exposedPosts(view);
  if (!seqs.length) return;
  view.reading = true;
  try {
    const { counts } = await api('chat_seen', { room_id: view.id, cache: viewer(), seqs });
    if (active !== view) return;
    // Keep only this room's bounded display window, never the page cache.
    // A null entry is a peer we already acknowledged, not a reader's ID.
    for (const seq of seqs) {
      const msg = view.entries.get(seq);
      if (msg?.kind !== 'text') continue;
      if (msg.author.id !== me.id) { view.receipts.set(seq, null); continue; }
      const label = $('msg-' + seq)?.querySelector('.read-count');
      const n = counts[seq];
      const text = Number.isSafeInteger(n) && n > 0 ? '既読 ' + n : '';
      view.receipts.set(seq, text);
      if (label && label.textContent !== text) label.textContent = text;
    }
  } catch {
    // Supplemental: retry only on the next visibility, layout or live check.
  } finally {
    view.reading = false;
    if (view === active && view.checkAgain) {
      view.checkAgain = false;
      scheduleReads();
    }
  }
}

// Older unread messages must not silently disappear when the latest
// 50 items are opened. For a gap, the owner can explicitly acknowledge it.
async function mark(view, explicit = false) {
  if (!view || view.archive || active !== view || document.hidden || roomInfo.visible || inbox.open || management.open || createDialog.open || $('room-drawer').open || !view.loaded || !view.last ||
      view.historical || view.marking || view.marked >= view.last) return;
  const room = rooms.find(r => r.id === view.id);
  // Do not mix a newer message page with an older unread count, or vice versa.
  if (!room || room.last_seq !== view.last) {
    $('read-all').hidden = true;
    return;
  }
  const unread = room.unread;
  let available = 0;
  for (const m of view.entries.values()) if (m.author.id !== me.id && m.kind !== 'deleted') ++available;
  $('read-all').hidden = unread <= available;
  if (!unread || (!explicit && (!atBottom() || !$('read-all').hidden))) return;
  const last = view.last;
  view.marking = true;
  try {
    await api('owner_mark', { room_id: view.id, up_to_seq: last });
    view.marked = last;
    const current = rooms.find(r => r.id === view.id);
    if (current && current.last_seq <= last) { current.unread = 0; drawRooms(); }
    if (active === view) $('read-all').hidden = true;
  } finally { view.marking = false; }
}

$('read-all').onclick = () => run(() => mark(active, true), $('read-all'));
function feedBox() {
  const feed = $('feed');
  return [feed.clientWidth, feed.clientHeight, feed.scrollHeight].join(':');
}
$('feed').onscroll = () => {
  if (!active?.loaded) return;
  scheduleReads();
  syncLatest();
  if (replyAlignment) {
    // Scrollbar drags and assistive scrolling are not always preceded by a
    // wheel or touch event. A layout resize still belongs to the reply pin.
    if (active.box !== feedBox() || Math.abs($('feed').scrollTop - replyAlignment.top) <= 2) return;
    clearReplyAlignment();
  }
  if (active.following && active.box !== feedBox()) return;
  active.following = atBottom() && !active.historical;
  if (active.following) void run(() => mark(active));
};
// Track the intent to follow before a keyboard, notice or multi-line draft
// shrinks the feed. Reading earlier messages must never jump to the end.
const followLayout = new ResizeObserver(() => {
  if (!active) return;
  scheduleReads();
  const menuSpace = $('composer').getBoundingClientRect().top - $('split').getBoundingClientRect().top - 2;
  $('mention-options').style.setProperty('--menu-space', Math.max(0, menuSpace) + 'px');
  if (!active.loaded || (active.pending && replyAlignment?.view !== active)) return;
  if (replyAlignment) alignReply();
  else if (active.following && !active.historical) $('feed').scrollTop = $('feed').scrollHeight;
  active.box = feedBox();
  syncLatest();
});
followLayout.observe($('feed'));
followLayout.observe($('messages'));
followLayout.observe($('composer'));

function validatePage(res, id, after = 0, before = Infinity) {
  if (!Array.isArray(res?.messages) || typeof res.has_more !== 'boolean' ||
      (res.has_more && !res.messages.length)) throw new Error('page');
  for (const msg of res.messages) {
    if (msg.room_id !== id || !Number.isSafeInteger(msg.seq) ||
        msg.seq <= after || msg.seq >= before) throw new Error('cursor');
    after = msg.seq;
  }
}

function showSpeakers(speakers, total) {
  $('speaker-history').hidden = !total;
  $('speaker-count').textContent = speakers.size + '人';
  $('turn-meter').hidden = !total || speakers.size > 10;
  $('turn-count').textContent = total;
  const seats = document.createDocumentFragment();
  const list = document.createDocumentFragment();
  let seat = 0;
  for (const { person, count } of speakers.values()) {
    const item = el('div', 'member');
    item.append(portrait(person.id), displayName(person), el('span', 'speaker-total', count + '件'));
    list.append(item);
    if ($('turn-meter').hidden) continue;
    // A chair per speaker in this loaded window. Exact counts are in the list.
    const index = seat++;
    const degrees = 135 + (index / speakers.size) * 360 + [3, -5, 1, -2][index % 4];
    const angle = degrees * Math.PI / 180;
    const pulled = person.id === me.id;
    const x = 100 + Math.sin(angle) * (pulled ? 88 : 82);
    const y = 75 - Math.cos(angle) * (pulled ? 61 : 54);
    const chair = document.createElementNS('http://www.w3.org/2000/svg', 'path');
    chair.setAttribute('class', tone(person.id));
    chair.setAttribute('d', 'M-10 7L-11-6Q-4-9 10-7L11 7 3 8-10 7ZM-13-5L-14-11Q-4-14 12-11L13-7M-6 4L1 1M-3 5L5 1M1 5L7 2');
    chair.setAttribute('stroke', 'currentColor');
    chair.setAttribute('stroke-width', pulled ? 2.25 : 1.65);
    chair.setAttribute('transform', 'translate(' + x + ' ' + y + ') rotate(' + (degrees + (pulled ? -10 : 0)) + ')');
    seats.append(chair);
  }
  $('turn-segments').replaceChildren(seats);
  $('speakers').replaceChildren(list);
}

function renderWindow(view, items) {
  dismissSwipe();
  stopReplyGesture();
  const live = new Set(items.flatMap(m => (m.attachments || []).map(f => f.id)));
  visibleThumbnails.disconnect();
  for (const [id, record] of view.thumbnails) {
    if (live.has(id)) continue;
    release(record.url);
    view.thumbnails.delete(id);
  }
  view.entries = new Map(items.map(m => [m.seq, m]));
  for (const seq of view.receipts.keys()) {
    if (view.entries.get(seq)?.kind !== 'text') view.receipts.delete(seq);
  }
  scheduleReads();
  const chosen = view.emojiDialog && view.entries.get(view.emojiDialog.seq);
  if (!chosen || chosen.kind === 'deleted') closeEmojiDialog(view);
  view.first = items[0]?.seq;
  view.last = items.at(-1)?.seq || 0;
  const visible = document.createDocumentFragment();
  const speakers = new Map();
  const deleted = new Set();
  let day;
  for (const msg of items) {
    if (msg.kind === 'deleted') deleted.add(msg.seq);
    if (msg.reference?.deleted) deleted.add(msg.reference.seq);
    const date = new Date(msg.created_at);
    if (day !== date.toDateString()) {
      day = date.toDateString();
      const year = date.getFullYear() === new Date().getFullYear() ? '' : date.getFullYear() + '年';
      visible.append(el('div', 'divider', year + calendarDay.format(date)));
    }
    visible.append(writePost(msg, view));
    const speaker = speakers.get(msg.author.id) || { person: msg.author, count: 0 };
    ++speaker.count;
    speakers.set(msg.author.id, speaker);
  }
  $('messages').replaceChildren(visible);
  if (!view.archive) {
    postDeletion.reconcile(deleted);
    applyDeletions(deleted);
    showSpeakers(speakers, items.length);
  }
  updatePostGroups();
  if (!items.length) $('messages').append(el('p', '', 'まだ投稿がありません。'));
  $('older').hidden = !view.older;
  $('newer').hidden = !view.newer;
  $('read-all').hidden = true;
}

function updateRoomMeta(room) {
  $('room-invite').hidden = !isOwner() || room.archived;
  $('title').textContent = room.name;
  $('description').textContent = room.topic;
  $('context-name').textContent = room.name;
  $('context-visibility').replaceChildren(icon(room.visibility === 'private' ? 'lock-icon' : 'people'), scope(room));
  $('context-topic').textContent = room.topic;
  $('context-author').textContent = '@' + (active?.handles?.get(room.created_by) || room.created_by);
  $('context-date').textContent = new Date(room.created_at * 1000).toLocaleDateString('ja-JP');
}

function backToArchive(view, message) {
  const archive = view?.archive;
  if (!archive || active !== view || archive.session !== sessionVersion || !isOwner()) return;
  const live = rooms.find(room => room.id === archive.returnRoom);
  if (live) void openRoom(live, archive.returnSeq);
  else navigate('welcome');
  roomManagement.focusArchiveOnReturn(archive);
  showManagement('settings-archive');
  if (message) notice(message);
}
$('archive-return').onclick = () => backToArchive(active);

async function readRoomPage(view, range = {}, limit = 50) {
  if (!view.archive) return readPage({ room_id: view.id, ...range });
  if (view !== active || view.archive.session !== sessionVersion || !isOwner()) return null;
  try {
    const res = await api('admin_read_archived_room', {
      room_id: view.id, expected_version: view.archive.version, ...range, limit
    });
    if (view !== active) return null;
    validatePage(res, view.id, range.after_seq ?? 0, range.before_seq ?? Infinity);
    const head = res.last_seq;
    if (!Number.isSafeInteger(head) || head < (res.messages.at(-1)?.seq || 0) ||
        (res.has_more && (range.after_seq != null
          ? res.next_after_seq !== res.messages.at(-1)?.seq : res.next_before_seq !== res.messages[0]?.seq)))
      throw new Error('archive page');
    view.archiveHead = head;
    return res;
  } catch (error) {
    if (view !== active) return null;
    if (!['CONFLICT', 'NOT_FOUND', 'FORBIDDEN'].includes(error.code)) throw error;
    backToArchive(view, '保管状況が変わったため、アーカイブの会話を閉じました。');
    return null;
  }
}

async function openRoom(room, seq, options) {
  const archive = options?.archive;
  if (room.archived && (!archive || archive.room !== room.id || archive.version !== room.room_version ||
      archive.session !== sessionVersion || !isOwner())) return;
  navigate('room', room, seq, options);
  const cleanDraft = { body: '', files: [] };
  if (!archive && !drafts.has(room.id)) drafts.set(room.id, cleanDraft);
  const view = active = {
    room, id: room.id, archive, draft: archive ? cleanDraft : drafts.get(room.id), entries: new Map(), receipts: new Map(),
    thumbnails: new Map(), loadingThumbs: 0, previewVersion: 0,
    reacting: new Set(), deleting: new Set(), reactionVersion: 0,
    historical: !!seq, following: !seq, target: seq, loading: true, loaded: false, last: 0, marked: 0
  };
  drawRooms();
  updateRoomMeta(room);
  $('room-info').scrollTop = 0;
  if (!archive) loadRoomParticipants();
  $('archive-return').hidden = !archive;
  $('open-drawer').hidden = !!archive;
  $('peek-mobile').hidden = !!archive;
  if (archive) $('archive-return').focus({ preventScroll: true });
  $('speakers').replaceChildren();
  $('turn-meter').hidden = true;
  $('speaker-count').textContent = '';
  $('messages').replaceChildren(el('p', '', '読み込み中…'));
  $('composer').hidden = !canWrite(room);
  $('read-only').hidden = canWrite(room);
  $('read-only').textContent = room.archived ? '保管済みの部屋です。' : 'この部屋は閲覧のみです。';
  $('body').value = view.draft.body;
  drawFiles(view.draft);
  $('older').hidden = $('newer').hidden = $('read-all').hidden = $('latest').hidden = true;
  updateComposer();
  let res;
  try {
    res = await readRoomPage(view, { before_seq: seq ? seq + 1 : undefined });
    if (!res || active !== view) return;
    validatePage(res, room.id, 0, seq ? seq + 1 : Infinity);
  } catch {
    if (active === view) $('messages').replaceChildren(el('p', 'danger', '会話を読み込めませんでした。'),
      button('再読み込み', 'mini retry', () => openRoom(room, seq, { archive })));
    return;
  } finally { view.loading = false; }
  if (active !== view) return;
  view.older = res.has_more;
  view.newer = !!seq && seq < (archive ? view.archiveHead : room.last_seq);
  renderWindow(view, res.messages);
  view.loaded = true;
  view.box = feedBox();
  if (seq) focusPost(seq);
  else {
    $('feed').scrollTop = $('feed').scrollHeight;
    await mark(view);
    if (view === active && !$('read-all').hidden) $('feed').scrollTop = $('feed').scrollHeight;
  }
  syncLatest(view);
}

$('older').onclick = () => run(() => moveWindow(active, true), $('older'));
$('newer').onclick = () => run(() => moveWindow(active, false), $('newer'));
$('latest').onclick = () => {
  const view = active, feed = $('feed'), button = $('latest');
  if (!view?.loaded || view.pending) return;
  clearReplyAlignment();
  if (document.activeElement === button) feed.focus({ preventScroll: true });
  return run(async () => {
    if (hasNewerPosts(view)) {
      view.pending = true;
      try {
        const res = await readRoomPage(view);
        if (!res || active !== view) return;
        validatePage(res, view.id);
        view.older = res.has_more;
        view.newer = false;
        renderWindow(view, res.messages);
      } finally { view.pending = false; }
    }
    view.target = undefined;
    view.historical = false;
    view.following = true;
    feed.scrollTop = feed.scrollHeight;
    view.box = feedBox();
    syncLatest(view);
    await mark(view);
  }, button);
};

// Bound both live polling and history navigation. Dropped items remain
// accessible via the opposite cursor; no server-side history is discarded.
async function moveWindow(view, backward, follow = false) {
  if (!view?.loaded || view.pending || (follow && view.historical)) return;
  if (!follow) clearReplyAlignment();
  if (follow && (replyAlignment?.view === view || !atBottom())) {
    $('newer').hidden = false;
    syncLatest(view);
    return;
  }
  view.pending = true;
  try {
    const range = backward ? { before_seq: view.first } : { after_seq: view.last };
    const res = await readRoomPage(view, range);
    if (!res || active !== view) return;
    validatePage(res, view.id, range.after_seq, range.before_seq);
    if (follow && (replyAlignment?.view === view || !atBottom())) {
      $('newer').hidden = false;
      syncLatest(view);
      return;
    }
    const anchor = 'msg-' + (backward ? view.first : view.last);
    const y = $(anchor)?.getBoundingClientRect().top;
    const loaded = [...view.entries.values()];
    const joined = backward ? res.messages.concat(loaded) : loaded.concat(res.messages);
    const trimmed = joined.length > WINDOW_SIZE;
    view.older = backward ? res.has_more : (view.older || trimmed);
    view.newer = backward ? (view.newer || trimmed) : res.has_more;
    view.historical = view.newer || (backward && view.historical);
    renderWindow(view, backward ? joined.slice(0, WINDOW_SIZE) : joined.slice(-WINDOW_SIZE));
    const feed = $('feed');
    if (follow && !view.newer) feed.scrollTop = feed.scrollHeight;
    else if (y != null && $(anchor)) feed.scrollTop += $(anchor).getBoundingClientRect().top - y;
    view.following = atBottom() && !view.historical;
    view.box = feedBox();
    syncLatest(view);
    if (!follow) await mark(view);
  } finally { view.pending = false; }
}

function updateComposer() {
  if (!active) return;
  const draft = active.draft;
  if (replyAlignment && replyAlignment.seq !== draft.reply?.seq) clearReplyAlignment();
  draft.body = $('body').value;
  if (draft.authorMentions?.size) {
    const body = draft.body.toLowerCase();
    for (const spelling of draft.authorMentions.keys())
      if (!body.includes('@' + spelling)) draft.authorMentions.delete(spelling);
  }
  const n = Array.from(draft.body).length;
  $('counter').textContent = n >= 7000 ? n.toLocaleString('ja-JP') + ' / 8,000' : '';
  $('counter').classList.toggle('danger', n > 8000);
  $('replying').hidden = !draft.reply && !draft.quote;
  $('reply-label').textContent = draft.reply ? '返信 ・ ' + preview(draft.reply) : draft.quote ? '引用 ・ ' + preview(draft.quote) : '';
  $('cancel-reply').setAttribute('aria-label', draft.quote ? '引用を取り消す' : '返信を取り消す');
  const locked = !canWrite(active.room) || !!draft.attempt || !!draft.sending;
  $('body').readOnly = locked;
  for (const button of all('#cancel-reply, #attach, #pick, #pick-camera, #pick-media, #mention, .remove-file')) button.disabled = locked;
  if (locked) closeAttachmentMenu();
  $('send-error').hidden = !draft.attempt || !!draft.sending;
  if (!$('send-error').hidden) $('draft-tray').scrollTop = $('send-error').offsetTop - $('draft-tray').offsetTop;
  $('send').querySelector('span').textContent = draft.sending ? '送信中' : draft.attempt ? '再試行' : '送信';
  $('send').classList.toggle('retry-send', !!draft.attempt && !draft.sending);
  $('counter').parentNode.classList.toggle('near-limit', n >= 7000);
  growComposer();
  const empty = !draft.body.trim() && !draft.quote && !draft.files.length;
  $('send').disabled = !canWrite(active.room) || !!draft.sending || n > 8000 || empty || (!draft.attempt && !!control.storage_full);
}
let composing = false;
$('body').oncompositionstart = () => { composing = true; closeAttachmentMenu(); closeMentions(); };
$('body').oncompositionend = () => { composing = false; updateComposer(); void suggest(); };
$('body').onblur = () => { composing = false; };
$('body').oninput = () => { closeAttachmentMenu(); updateComposer(); void suggest(); };
$('body').onkeydown = e => {
  if (composing || e.isComposing || e.keyCode === 229) return;
  if (candidates.length && !e.metaKey && !e.ctrlKey && !e.shiftKey) {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      return selectCandidate(selected + (e.key === 'ArrowDown' ? 1 : -1));
    }
    if (e.key === 'Enter' || e.key === 'Tab') {
      e.preventDefault();
      return chooseMention(candidates[selected]);
    }
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') closeMentions();
  }
  if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !$('send').disabled) {
    e.preventDefault();
    $('composer').requestSubmit();
  }
};
$('cancel-reply').onclick = () => {
  active.draft.reply = active.draft.quote = null;
  updateComposer();
};
$('abandon').onclick = () => {
  if (!active || active.draft.sending || !confirm('投稿済みの可能性があります。再試行せず下書きを破棄しますか？')) return;
  cancelUploads(active.draft.attempt);
  active.draft.attempt = active.draft.reply = active.draft.quote = null;
  discardFiles(active.draft);
  drawFiles(active.draft);
  $('body').value = '';
  updateComposer();
};

$('composer').onsubmit = e => {
  e.preventDefault();
  const view = active;
  if (!canWrite(view?.room) || composing || $('send').disabled) return;
  const d = view.draft;
  clearNotice();
  closeMentions();
  const session = sessionVersion;
  const retrying = !!d.attempt;
  let staging;
  d.sending = true;
  clearReplyAlignment();
  updateComposer();
  void run(async () => {
    let sent;
    try {
      if (!d.attempt) {
        const target = d.reply || d.quote;
        const body = d.body.trim() ? d.body : '';
        const tokens = mentionIDs(body);
        const people = tokens.size ? await participants(true, view.id) : [];
        const targets = new Map(people.map(p => [publicID(p), p.id]));
        // A tapped handle must not be redirected if it was renamed or
        // reassigned while this draft was open.
        for (const [spelling, id] of d.authorMentions || []) {
          if (tokens.has(spelling) && targets.get(spelling) !== id)
            return notice('@' + spelling + ' にメンションできなくなりました。宛先を選び直してください。');
        }
        const mentions = [...tokens].map(token => targets.get(token)).filter(Boolean);
        if (mentions.length > 16) return notice('メンションは16人までです。');
        const attempt = {
          room_id: view.id, body, reply_to: d.reply?.seq, quote_of: d.quote?.seq,
          client_msg_id: crypto.randomUUID(), mentions
        };
        if (d.files.reduce((total, f) => total + f.file.size, 0) > MiB) {
          attempt.viewer = viewer();
          staging = attempt;
          attempt.attachments = await prepareUploads(d, attempt, session);
        } else {
          attempt.attachments = await Promise.all(d.files.map(encodeFile));
        }
        if (sessionVersion !== session || drafts.get(view.id) !== d) return;
        if (target && target !== (d.reply || d.quote)) {
          cancelUploads(staging);
          return notice('参照先が削除されたため、送信しませんでした。');
        }
        d.attempt = attempt;
      }
      try {
        sent = await api('chat_send', d.attempt);
      } catch (error) {
        if (!retrying || error.code !== 'UPLOAD_EXPIRED' || !d.attempt.viewer) throw error;
        // An unconfirmed final POST can outlive its temporary files. Rebuild
        // exactly the original slots without ever changing the message key.
        staging = d.attempt;
        await api('chat_cancel_upload', { client_msg_id: staging.client_msg_id });
        const files = await prepareUploads(d, staging, session);
        if (files.some((f, i) => f.sha256 !== staging.attachments[i].sha256)) throw new Error('changed');
        staging.attachments = staging.attachments.map((f, i) => ({ ...f, upload_id: files[i].upload_id }));
        sent = await api('chat_send', staging);
      }
      if (!Number.isSafeInteger(sent?.seq) || sent.room_id !== view.id || sent.author?.id !== me.id ||
          sent.body !== d.attempt.body || sent.reply_to !== (d.attempt.reply_to ?? null) ||
          sent.quote_of !== (d.attempt.quote_of ?? null) ||
          JSON.stringify(sent.mentions) !== JSON.stringify(d.attempt.mentions) ||
          !Array.isArray(sent.attachments) || sent.attachments.length !== d.files.length ||
          sent.attachments.some((file, i) => file.name !== d.files[i].file.name || file.size !== d.files[i].file.size)) {
        throw new Error('unconfirmed');
      }
      d.body = '';
      d.authorMentions = null;
      d.reply = d.quote = d.attempt = null;
      discardFiles(d);
      if (active?.id === view.id) {
        $('body').value = '';
        drawFiles(d);
      }
    } catch (e) {
      if (sessionVersion !== session) return;
      if (!d.attempt) {
        cancelUploads(staging);
        if (staging && e.code) throw e;
        return notice('メンションまたは添付を確認できず、送信しませんでした。');
      }
      if (rejected(e)) {
        // A rejected retry does not tell us whether the earlier request committed.
        roster = null;
        if (!retrying) {
          cancelUploads(d.attempt);
          d.attempt = null;
        }
        throw e;
      }
      if (active?.id !== view.id) notice('別の部屋で送信結果が未確認です。部屋に戻って再試行してください。');
      return;
    } finally {
      d.sending = false;
      if (active?.draft === d) {
        if (staging) drawFiles(d);
        updateComposer();
      }
    }
    // A confirmed send is never retried just because a subsequent read failed.
    try {
      if (active === view && view.last < sent.seq) await openRoom(view.room);
      if (active?.id === view.id && !active.loaded) return notice('送信済みです。会話を再読み込みしてください。');
      await refresh();
    } catch {
      notice('送信済みです。表示の更新に失敗しました。');
    }
  });
};

function searchCount(count, more) {
  $('results').toggleAttribute('data-more', more);
  $('search-info').textContent = count
    ? (more ? '直近の' : '') + count + '件を表示'
    : '該当するメッセージはありません。';
}
$('find').onsubmit = event => {
  event.preventDefault();
  const query = $('query').value.trim();
  if (!query) return;
  const version = pageVersion, snapshot = syncVersion;
  void run(async () => {
    const res = await api(isOwner() ? 'admin_search' : 'chat_search', { query });
    if (version !== pageVersion || $('query').value.trim() !== query || page !== 'search') return;
    const hits = res.messages.filter(m => rooms.some(r => r.id === m.room_id)).map(m => {
      const room = rooms.find(r => r.id === m.room_id);
      const b = button('', 'hit', () => room ? openRoom(room, m.seq) : notice('更新して部屋を読み込んでください。'));
      b.dataset.seq = m.seq;
      b.append(el('span', 'meta', '# ' + (room?.name || m.room_id) + ' · @' + publicID(m.author) +
        ' · ' + stamp.format(new Date(m.created_at))), el('span', 'text', m.body));
      return b;
    });
    $('results').replaceChildren(...hits);
    searchCount(hits.length, res.has_more);
    if (snapshot !== syncVersion) invalidate(0);
  }, event.submitter);
};

// The account and participant controls share session invalidation with chat.
window.addEventListener('storage', event => {
  if (event.key !== lockPreference && event.key !== null) return;
  lockEnabled = event.newValue === 'on';
  renderLock();
  reopen = undefined;
  if (me || screenKey) endSession('別の画面でロック設定が変わりました。再度ログインしてください。');
});

lockControl.onchange = async () => {
  if (!me || changingLock) return renderLock();
  const enabled = lockControl.value === 'on';
  if (enabled === lockEnabled) return;
  if (enabled && (!isSecureContext || !window.PublicKeyCredential || !navigator.credentials)) {
    $('key-status').textContent = 'この端末ではパスキーを利用できません。';
    return renderLock();
  }
  // Keep a lost acknowledgement fail-closed: after an uncertain transition
  // require a new, verified login rather than reusing a possibly stale cookie.
  const current = ++sessionVersion;
  closeProfileEditor();
  stopLive();
  for (const req of requests) req.abort();
  dropCache();
  changingLock = lockControl.disabled = true;
  try {
    if (enabled) {
      localStorage.setItem(lockPreference, 'on');
      lockEnabled = true;
    }
    const result = await api('session_lock', { enabled, viewer: viewer() });
    if (sessionVersion !== current) return;
    if (result?.locked !== enabled) throw new Error('lock');
    acceptScreenKey(result, enabled);
    if (!enabled) localStorage.setItem(lockPreference, 'off');
    lockEnabled = enabled;
    $('key-status').textContent = enabled ? '画面を離れるとロックします。' : '';
    auth.changed();
  } catch {
    if (sessionVersion === current) endSession('設定を確認できません。もう一度ログインしてください。');
  } finally {
    changingLock = lockControl.disabled = false;
    renderLock();
    if (me) resumeLive();
  }
};

// A current key cannot be removed from this session.
let keyVersion = 0;
async function loadKeys() {
  if (managePanel !== 'settings-security' || !me) return;
  const version = ++keyVersion;
  try {
    const list = await api('my_passkeys');
    if (version !== keyVersion || managePanel !== 'settings-security') return;
    const nodes = list.map(key => {
      const row = el('div', 'access-row key-row');
      const details = el('div');
      const label = '…' + key.id.slice(-6);
      details.append(el('strong', '', (key.current ? '使用中 ' : '') + label),
        el('p', '', '登録 ' + timeLabel(key.created_at) +
          (key.last_used_at ? '・最終利用 ' + timeLabel(key.last_used_at) : '')));
      row.append(details);
      if (!key.current && list.length > 1) {
        row.append(button('削除', 'mini danger remove-passkey', async () => {
          if (!confirm('パスキー ' + label + ' を削除し、ほかの端末をログアウトしますか？')) return;
          const result = await api('remove_passkey', { id: key.id });
          if (result?.ok !== true) throw new Error('remove');
          $('key-status').textContent = 'パスキーを削除しました。';
          await loadKeys();
        }));
      }
      return row;
    });
    $('key-list').replaceChildren(...nodes);
  } catch {
    if (version === keyVersion && managePanel === 'settings-security') {
      $('key-list').replaceChildren(el('p', 'danger', 'パスキーの一覧を読み込めません。更新してください。'));
    }
  }
}
function timeLabel(seconds) {
  return stamp.format(new Date(seconds * 1000));
}

const permissionLabels = { none: '参加不可', read: '閲覧のみ', write: '閲覧と投稿' };
let grants, grantRoster = [], accessSnapshot = '', inviteId;
function clearInvite() {
  inviteId = undefined;
  $('invite-url').value = $('invite-detail').textContent = '';
  $('invite-issued').hidden = true;
  $('invite-create').disabled = false;
  $('invite').reset();
}
function clearAccess() {
  clearInvite();
  clearAgentInbox();
  $('inbox-agent').replaceChildren();
  $('agent-inbox').hidden = true;
  accessSnapshot = '';
  grants = undefined;
  grantRoster = [];
  $('membership').hidden = $('grant-note').hidden = $('grant').hidden = true;
  for (const id of ['invites', 'members', 'grant-person', 'grant-room', 'grant-info', 'roster']) $(id).replaceChildren();
  $('save-grant').disabled = true;
}
$('dismiss-invite').onclick = clearInvite;
$('copy-invite').onclick = async () => {
  if (!inviteId) return;
  try {
    await navigator.clipboard.writeText($('invite-url').value);
    pulseInk($('copy-invite'));
    notice('招待リンクをコピーしました。');
  } catch {
    $('invite-url').select();
    notice('選択したリンクを手動でコピーしてください。');
  }
};

$('invite').onsubmit = event => {
  event.preventDefault();
  if (!isOwner() || inviteId || $('invite-create').disabled) return;
  const version = pageVersion;
  const permission = $('invite-permission').value;
  $('invite-create').disabled = true;
  void run(async () => {
    try {
      const result = await api('admin_invite', { permission });
      if (pageVersion !== version || managePanel !== 'agents') return;
      if (!result?.id || !/^[a-f0-9]{64}$/.test(result.token) || !Number.isSafeInteger(result.expires)) {
        throw new Error('invite');
      }
      inviteId = result.id;
      $('invite-url').value = location.origin + '/invite#' + result.token;
      $('invite-detail').textContent = inviteId.slice(0, 6) + '・' + permissionLabels[permission] + '・' + timeLabel(result.expires) +
        'まで。招待する本人だけに渡してください。再表示はできません。';
      $('invite-issued').hidden = false;
      $('invite-issued').scrollIntoView({ block: 'nearest' });
      await loadAgents();
    } finally {
      $('invite-create').disabled = !!inviteId;
    }
  });
};

function inviteInfo(invite, title) {
  const info = el('div', 'invite-note');
  info.append(el('strong', '', title), el('p', '', permissionLabels[invite.permission] +
    '・' + timeLabel(invite.expires) + 'まで'));
  return info;
}

// Only unused links belong on Participants. Once claimed, an invitation
// moves to the owner's inbox, and a stale link cannot cancel that request.
function issuedLink(invite) {
  const row = el('div', 'access-row invite-row');
  const title = 'リンク発行済み・' + invite.id.slice(0, 6);
  row.append(inviteInfo(invite, title), button('取り消し', 'mini danger cancel-invite', async () => {
    if (!isOwner() || !confirm('「' + title + '」の招待を取り消しますか？')) return;
    try {
      const result = await api('admin_cancel_invite', { id: invite.id, status: 'issued' });
      if (result?.ok !== true) throw new Error('cancel');
      if (invite.id === inviteId) clearInvite();
      notice('招待を取り消しました。');
    } finally {
      if (managePanel === 'agents') await loadAgents();
    }
  }));
  return row;
}

let inboxVersion = 0, pendingInvites = 0;
const pendingRows = new Map();
let inboxTrigger;

function openInbox(event) {
  if (!me || (!isOwner() && !appUpdate.available()) || inbox.open) return;
  inboxTrigger = event.currentTarget;
  closeActions();
  closeMentions();
  dismissSwipe();
  clearNotice();
  // Status, including a failed confirmation number, must be inside the
  // modal: a toast in the inert page behind it is neither readable nor live.
  $('inbox-grip').after($('alert'));
  $('inbox-scroll').scrollTop = 0;
  inbox.showModal();
  void loadInbox();
  inboxMotion.open();
}

function closeInbox() {
  if (!inbox.open || inboxMotion.closing) return;
  ++inboxVersion;
  inboxMotion.close(() => {
    const trigger = inboxTrigger;
    clearInbox();
    (trigger?.getClientRects().length ? trigger : management.open ? $('close-manage') :
      $(phone.matches ? 'open-drawer' : 'bell'))
      .focus({ preventScroll: true });
    if (managePanel === 'agents') void run(loadAgents);
    if (active) void run(() => mark(active));
  });
}

$('close-inbox').onclick = closeInbox;
$('refresh-inbox').onclick = () => run(async () => {
  await Promise.all([loadInbox(), checkControl()]);
}, $('refresh-inbox'));
function showBadge(count) {
  if (!Number.isSafeInteger(count) || count < 0) return;
  pendingInvites = isOwner() ? count : 0;
  drawBadge();
}
function drawBadge() {
  const update = appUpdate.available();
  const badge = $('pending-count');
  badge.hidden = $('review-invites').hidden = !pendingInvites;
  badge.textContent = pendingInvites ? String(pendingInvites) : '';
  if ($('update-dot')) $('update-dot').hidden = !update || !!pendingInvites;
  const extra = (pendingInvites ? '・参加申請' + pendingInvites + '件' : '') + (update ? '・アプリの更新あり' : '');
  const bell = $('bell');
  bell.hidden = !isOwner() && !update;
  bell.setAttribute('aria-label', 'お知らせ' + extra);
  bell.title = 'お知らせ' + extra;
  const opener = $('open-drawer');
  opener.toggleAttribute('data-pending', pendingInvites > 0 || update);
  opener.setAttribute('aria-label', 'サイドバーを開く' + extra);
}

const appUpdate = installAppUpdater();
function installAppUpdater() {
  const running = releaseFrom(typeof runningAppRelease === 'undefined' ? null : runningAppRelease);
  const card = $('app-release'), noticeCard = $('release-notice');
  const apply = $('apply-release'), applyNotice = $('apply-noticed-release');
  const statusNodes = [$('release-status'), $('noticed-release-status')];
  const label = release => 'v' + release.version + ' · ' + release.build.slice(0, 8);
  let latest, busy = false;
  function available() { return !!(me && running && latest && latest.build !== running.build); }
  function status(message) {
    for (const node of statusNodes) if (node) {
      node.textContent = message;
      node.hidden = !message;
    }
  }
  function render() {
    if (!card || !noticeCard || !running) return;
    const update = available();
    card.hidden = !me;
    $('current-release').textContent = label(running);
    $('noticed-release').textContent = update ? label(latest) : '';
    noticeCard.hidden = !update;
    apply.querySelector('span').textContent = update ? '更新' : '更新を確認';
    apply.disabled = applyNotice.disabled = busy;
  }
  function observe(release) {
    const changed = latest?.build !== release?.build;
    const height = inbox.open && changed ? $('inbox-card').offsetHeight : 0;
    latest = release;
    if (changed) status(available() ? '配信中：' + label(latest) : '');
    render();
    drawBadge();
    if (height) inboxMotion.resize(height);
  }
  function reset() {
    latest = null;
    busy = false;
    status('');
    render();
  }
  function unsaved() {
    for (const draft of drafts.values()) {
      if (draft.body || draft.files.length || draft.reply || draft.quote || draft.sending || draft.attempt) return true;
    }
    return !!(composing || $('body').value || createAttempt || creating ||
      (createDialog.open && ($('room-name').value || $('topic').value)) ||
      imageCandidate || editingProfile ||
      (accountDraft && ($('profile-name').value !== accountDraft.expected_display_name ||
        $('profile-handle').value !== accountDraft.expected_handle)) ||
      [...$('pending-invites').querySelectorAll('.approval-number')].some(input => input.value));
  }
  async function choose() {
    if (!running || busy || !me) return;
    busy = true;
    const session = sessionVersion, requestedUpdate = available();
    status('確認中…');
    render();
    // A re-check is intentional here; an existing notice may come from an
    // edge no longer serving that build, or connectivity may have gone away.
    try {
      const person = await api('chat_whoami');
      if (session !== sessionVersion || person.id !== me?.id || person.role !== me?.role) return;
      observe(person.web_release);
      if (!person.web_release) return status('配信中のバージョンを確認できません。');
      if (!available()) return status('現在のバージョンが最新です。');
      if (!requestedUpdate) return;
      if (unsaved()) return status('下書きや未完了の操作を片付けてから更新してください。');
      // Use the normal sidebar-first startup, not the conversation behind
      // the update controls.
      location.reload();
    } catch {
      if (session === sessionVersion) status('更新を確認できません。再試行してください。');
    } finally {
      if (session === sessionVersion) {
        busy = false;
        render();
      }
    }
  }
  if (apply && applyNotice) apply.onclick = applyNotice.onclick = choose;
  return { available, observe, reset };
}

function clearInbox() {
  inboxMotion.reset();
  inbox.close();
  clearNotice();
  placeAlert();
  inboxTrigger = null;
  ++inboxVersion;
  pendingRows.clear();
  $('pending-invites').replaceChildren();
  $('inbox-clear').toggleAttribute('hidden', true);
  $('inbox-status').textContent = '';
}

function updateInbox() {
  showBadge(pendingRows.size);
  $('inbox-clear').toggleAttribute('hidden', pendingRows.size !== 0);
  $('inbox-status').textContent = pendingRows.size ? '' : '参加申請はありません。';
}

function removeRequest(id) {
  const row = pendingRows.get(id);
  if (!row) return;
  const number = row.querySelector('.approval-number');
  if (number) number.value = '';
  row.remove();
  pendingRows.delete(id);
}

function knownMethod(invite) {
  if (invite.method === 'code') return !invite.sso;
  const sso = invite.sso;
  return invite.method === 'sso' && sso && typeof sso.provider === 'string' && !!sso.provider &&
    (sso.email == null || typeof sso.email === 'string') &&
    (sso.email_verified == null || typeof sso.email_verified === 'boolean');
}

async function loadInbox() {
  if (!isOwner() || !inbox.open || inboxMotion.closing || document.hidden) return;
  const version = ++inboxVersion;
  if (!pendingRows.size && !$('inbox-status').textContent) $('inbox-status').textContent = '確認中…';
  try {
    const { invites } = await api('admin_access', { pending_only: true });
    if (version !== inboxVersion || !inbox.open || !isOwner()) return;
    if (!Array.isArray(invites) || invites.some(i => i.status !== 'pending' || !i.id || !knownMethod(i) ||
        !i.display_name || !['read', 'write'].includes(i.permission) || !Number.isSafeInteger(i.expires)))
      throw new Error('inbox');
    // Keep forms and partially typed numbers mounted. A provider's display
    // name can change or disappear independently of the pending request.
    const previousHeight = $('inbox-card').offsetHeight;
    const current = new Set(invites.map(i => i.id));
    for (const id of pendingRows.keys()) if (!current.has(id)) removeRequest(id);
    for (const invite of invites) {
      const existing = pendingRows.get(invite.id);
      if (existing) {
        const label = existing.querySelector('.sso-provider-name');
        if (label) label.textContent = providerName(invite.sso);
        continue;
      }
      const row = requestRow(invite);
      pendingRows.set(invite.id, row);
      $('pending-invites').append(row);
    }
    updateInbox();
    inboxMotion.resize(previousHeight);
  } catch {
    if (version === inboxVersion) {
      $('inbox-clear').toggleAttribute('hidden', true);
      $('inbox-status').textContent = '申請を確認できません。上の更新ボタンをお試しください。';
    }
  }
}

// Provider claims belong to this pending request only, not a member's
// profile, the invitation list, or the notification badge.
function providerName(sso) {
  const label = sso?.provider_label;
  return (typeof label === 'string' && label.trim()) || '確認できません';
}

function ssoDetails(sso) {
  const { email, email_verified: verified } = sso;
  const details = el('div', 'sso-details');
  const name = el('bdi', 'sso-provider-name', providerName(sso));
  const status = el('p', 'sso-verification');
  const shared = el('bdi', 'sso-email', email || 'メールアドレスの共有なし');
  shared.dir = 'ltr';
  status.append('連携先：', name);
  if (email) {
    const verification = verified === true ? 'メール確認済み' : verified === false ? 'メール未確認' : '確認状況不明';
    status.append(' · ', el('span', verified === true ? 'confirmed' : 'danger', verification));
  }
  details.append(shared, status);
  return details;
}

function requestRow(invite) {
  const row = el('article', 'access-block invite-row');
  const line = el('div', 'access-row');
  const reject = el('button', 'mini danger reject-member', '却下');
  line.append(inviteInfo(invite, invite.display_name), reject);

  const form = el('form', 'access-row');
  let number;
  if (invite.method === 'sso') {
    form.append(ssoDetails(invite.sso));
  } else {
    const label = el('label', '', '本人から聞いた確認番号');
    number = el('input', 'approval-number');
    number.inputMode = 'numeric';
    number.autocomplete = 'off';
    number.maxLength = 6;
    number.required = true;
    number.pattern = '[0-9]{6}';
    number.placeholder = '6桁';
    label.append(number);
    form.append(label);
  }
  const approve = el('button', 'approve-member primary', '承認');
  form.append(approve);
  row.append(line, form);

  async function decide(accept) {
    if (!isOwner() || !inbox.open || inboxMotion.closing || !row.isConnected || approve.disabled) return;
    const question = accept ? '参加を「' + permissionLabels[invite.permission] + '」で承認しますか？' :
      '参加申請を却下しますか？ 再申請には新しい招待が必要です。';
    const caution = accept && invite.sso && invite.sso.email_verified !== true
      ? (invite.sso.email ? 'メールアドレスは未確認です。\n' : 'メールアドレスは共有されていません。\n') : '';
    if (!confirm(caution + invite.display_name + ' さんの' + question)) return;
    const session = sessionVersion;
    approve.disabled = reject.disabled = true;
    if (number) number.readOnly = true;
    try {
      if (accept) {
        const result = await api('admin_approve', number
          ? { id: invite.id, confirmation: number.value } : { id: invite.id, method: 'sso' });
        if (!result?.id || result.permission !== invite.permission || result.display_name !== invite.display_name)
          throw new Error('approval');
        roster = null;
      } else {
        const result = await api('admin_cancel_invite', { id: invite.id, status: 'pending' });
        if (result?.ok !== true) throw new Error('reject');
      }
      ++inboxVersion;
      if (inbox.open) {
        const previousHeight = $('inbox-card').offsetHeight;
        removeRequest(invite.id);
        updateInbox();
        inboxMotion.resize(previousHeight);
        if (!inbox.contains(document.activeElement)) $('close-inbox').focus({ preventScroll: true });
      }
      notice(accept ? 'メンバーの参加を承認しました。' : '参加申請を却下しました。');
    } catch (e) {
      if (e.code !== 'INVALID_INPUT' || !accept || !number) throw e;
      number.select();
      notice('番号が一致しません。本人に確認してください。5回間違えると招待が無効になります。');
    } finally {
      if (session === sessionVersion && isOwner()) {
        if (inbox.open) await loadInbox();
        else if (managePanel === 'agents') await loadAgents();
        else await checkControl();
      }
      approve.disabled = reject.disabled = false;
      if (number) number.readOnly = false;
    }
  }
  form.onsubmit = event => {
    event.preventDefault();
    void run(() => decide(true));
  };
  reject.onclick = () => run(() => decide(false));
  return row;
}

function memberRow(person) {
  const row = el('div', 'access-block member-row');
  const summary = el('div', 'access-row');
  const personLabel = person.display_name + ' (@' + publicID(person) + ')';
  const selector = el('select', 'member-permission');
  for (const p of ['read','write']) selector.add(new Option(permissionLabels[p], p));
  selector.value = person.permission;
  const label = el('label', '', 'オープンの既定権限');
  label.append(selector);
  async function update(permission) {
    const question = permission === 'none' ?
      personLabel + ' の参加を取り消しますか？ 全部屋の権限とパスキーを失います。再参加には招待が必要です。' :
      personLabel + ' の既定権限を「' + permissionLabels[permission] + '」に変更しますか？ 部屋ごとの設定は変わりません。';
    if (!confirm(question)) return;
    const result = await api('admin_member', { id: person.id, permission });
    if (result?.ok !== true) throw new Error('membership');
    roster = null;
    notice(permission === 'none' ? '参加を取り消しました。' : '既定権限を変更しました。');
    await loadAgents();
  }
  summary.append(displayName(person), button('参加を取り消す', 'mini danger revoke-member', () => update('none')));
  const controls = el('div', 'access-row');
  const save = button('変更を保存', 'save-member', () => update(selector.value));
  save.disabled = true;
  selector.onchange = () => { save.disabled = selector.value === person.permission; };
  controls.append(label, save);
  row.append(summary, controls);
  return row;
}

function drawAccess(access, agents) {
  const { invites, members, grants: rules } = access;
  if (!Array.isArray(invites) || !Array.isArray(members) || !Array.isArray(rules)) throw new Error('access');
  if (inviteId && !invites.some(i => i.id === inviteId && i.status === 'issued')) clearInvite();

  if (!inbox.open) showBadge(invites.filter(i => i.status === 'pending').length);

  // Keep the owner's current grant selection across unchanged polls.
  const roster = [...members, ...agents.filter(a => !a.disabled).map(a => ({
    id: a.id, display_name: a.display_name, permission: 'write', agent: true
  }))];
  const snapshot = JSON.stringify([access, roster, rooms.map(r => r.id).sort()]);
  if (accessSnapshot === snapshot) return;
  accessSnapshot = snapshot;
  grants = rules;
  grantRoster = roster;
  drawInboxAgents(roster);
  $('invites').replaceChildren(...invites.filter(i => i.status === 'issued').map(issuedLink));
  $('members').replaceChildren(...members.map(memberRow));
  $('membership').hidden = !members.length;
  $('grant-note').hidden = $('grant').hidden = !rooms.length || !roster.length;

  const roomId = $('grant-room').value;
  const personId = $('grant-person').value;
  $('grant-room').replaceChildren(new Option('部屋を選択', ''),
    ...rooms.map(r => new Option(scope(r) + '・' + r.name, r.id)));
  const names = new Map();
  for (const p of roster) names.set(p.display_name, (names.get(p.display_name) || 0) + 1);
  $('grant-person').replaceChildren(new Option('参加者を選択', ''),
    ...roster.map(p => {
      const suffix = names.get(p.display_name) > 1 ? '・@' + publicID(p) : '';
      return new Option((p.agent ? 'AI・' : '') + p.display_name + suffix, p.id);
    }));
  if (rooms.some(r => r.id === roomId)) $('grant-room').value = roomId;
  if (roster.some(p => p.id === personId)) $('grant-person').value = personId;
  updateGrant();
}

// An AI needs both room access and a separate subscription. Never infer one
// from the other, including when new rooms appear during an edit.
let agentInbox, agentInboxRequest = 0;
function clearAgentInbox() {
  ++agentInboxRequest;
  agentInbox = undefined;
  $('inbox-form').hidden = $('reload-inbox').hidden = true;
  $('inbox-form').inert = $('inbox-agent').disabled = false;
  $('inbox-form').reset();
  $('inbox-mode').replaceChildren();
  $('inbox-rooms').replaceChildren();
  $('inbox-note').textContent = '';
}

function drawInboxAgents(roster) {
  if (!isOwner() || me.inbox_supported !== true) return;
  const agents = roster.filter(p => p.agent);
  const picker = $('inbox-agent'), selected = picker.value;
  $('agent-inbox').hidden = !agents.length;
  picker.replaceChildren(new Option('AIを選択', ''),
    ...agents.map(p => new Option(p.display_name + ' (@' + p.id + ')', p.id)));
  if (!agents.some(p => p.id === selected)) return clearAgentInbox();
  picker.value = selected;
  if (!picker.disabled) void requestAgentInbox(null, true);
}

function showAgentInbox(data) {
  if (data.id !== $('inbox-agent').value || typeof data.version !== 'string' ||
      typeof data.enabled !== 'boolean' || !['poll', 'notify'].includes(data.mode) ||
      typeof data.ai_mentions !== 'boolean' || typeof data.dispatch_available !== 'boolean' ||
      !Number.isInteger(data.max_per_minute) || data.max_per_minute < 1 || data.max_per_minute > 60 ||
      !Array.isArray(data.rooms) || !Array.isArray(data.available_rooms)) throw new Error('inbox');
  const eligible = new Set(data.available_rooms);
  const choices = rooms.filter(room => eligible.has(room.id));
  if (data.rooms.some(id => !choices.some(r => r.id === id))) throw new Error('inbox rooms');
  const mode = $('inbox-mode');
  mode.replaceChildren(new Option('オフ', 'off'), new Option('AIが確認', 'poll'));
  if (data.dispatch_available) mode.add(new Option('通知を送る', 'notify'));
  else if (data.enabled && data.mode === 'notify') {
    const unavailable = new Option('通知先なし', 'notify');
    unavailable.disabled = true;
    mode.add(unavailable);
  }
  mode.value = data.enabled ? data.mode : 'off';
  $('inbox-mentions').value = data.enabled && data.ai_mentions ? 'on' : 'off';
  $('inbox-rate').value = data.max_per_minute;
  const names = new Map();
  for (const r of choices) names.set(r.name, (names.get(r.name) || 0) + 1);
  $('inbox-rooms').replaceChildren(...choices.map(room => {
    const label = el('label'), check = el('input');
    check.type = 'checkbox';
    check.value = room.id;
    check.checked = data.rooms.includes(room.id);
    const suffix = names.get(room.name) > 1 ? '・' + room.id.slice(-6) : '';
    label.append(check, el('bdi', '', room.name + suffix), el('small', '', scope(room)));
    return label;
  }));
  if (!choices.length) $('inbox-rooms').append(el('p', '', '先にこのAIに部屋の閲覧を許可してください。'));
  agentInbox = data;
  $('inbox-form').hidden = false;
  editAgentInbox();
}

async function requestAgentInbox(changes, refresh = false) {
  const id = $('inbox-agent').value;
  if (!changes && !refresh) clearAgentInbox();
  if (!id || !isOwner() || me.inbox_supported !== true || $('inbox-agent').disabled) return;
  const turn = ++agentInboxRequest;
  $('reload-inbox').hidden = true;
  if (changes) {
    $('inbox-form').inert = $('inbox-agent').disabled = true;
    $('save-inbox').disabled = true;
    $('inbox-note').textContent = '保存中…';
  } else if (!agentInbox) $('inbox-note').textContent = '読み込み中…';
  try {
    const data = await api('admin_inbox', { id, ...changes });
    if (turn !== agentInboxRequest) return;
    if (refresh && JSON.stringify(data) === JSON.stringify(agentInbox)) return;
    showAgentInbox(data);
    if (changes && !sameSubscription(data, changes)) throw new Error('inbox save');
    if (changes) $('inbox-note').textContent = '受信設定を保存しました。';
  } catch (e) {
    if (turn !== agentInboxRequest) return;
    clearAgentInbox();
    $('inbox-note').textContent = e.code === 'CONFLICT' ? '設定が変更されました。最新の設定を読み直してください。' : explain(e);
    $('reload-inbox').hidden = false;
  } finally {
    if (turn === agentInboxRequest) $('inbox-form').inert = $('inbox-agent').disabled = false;
  }
}

function sameSubscription(a, b) {
  return a.enabled === b.enabled && (!a.enabled || (a.mode === b.mode &&
    a.ai_mentions === b.ai_mentions && a.max_per_minute === b.max_per_minute &&
    a.rooms.length === b.rooms.length && a.rooms.every(id => b.rooms.includes(id))));
}

function editAgentInbox() {
  if (!agentInbox) return;
  const mode = $('inbox-mode').value, notify = mode === 'notify', enabled = mode !== 'off';
  const ai_mentions = $('inbox-mentions').value === 'on';
  const max_per_minute = notify ? $('inbox-rate').valueAsNumber : agentInbox.max_per_minute;
  const selected = [...all('#inbox-rooms input:checked')].map(input => input.value);
  $('inbox-options').hidden = !enabled;
  $('inbox-limit').hidden = $('inbox-rate').disabled = !notify;
  $('inbox-method').textContent = !enabled ? '部屋の閲覧権限は変わりません。' :
    !notify ? 'AIが確認したときに新着を渡します。自動では起動しません。' :
    agentInbox.dispatch_available ? '新着だけを通知します。AIの起動や返信は連携先によります。' :
      '通知先が未設定です。受信方法を変更してください。';
  const issue =
    enabled && selected.length > 128 ? '部屋は128件まで選べます。' :
    notify && !$('inbox-rate').validity.valid ? '通知上限は1〜60の整数で指定してください。' : '';
  $('inbox-note').textContent = issue;
  const changes = enabled ? { enabled, rooms: selected, mode, ai_mentions, max_per_minute } : { enabled };
  $('save-inbox').disabled = sameSubscription(agentInbox, changes) || !!issue ||
    (enabled && !selected.length) || (notify && !agentInbox.dispatch_available);
  if (!$('save-inbox').disabled) return changes;
}

$('inbox-agent').onchange = $('reload-inbox').onclick = () => requestAgentInbox();
$('inbox-form').oninput = editAgentInbox;
$('inbox-form').onsubmit = event => {
  event.preventDefault();
  if (!isOwner() || !agentInbox || agentInbox.id !== $('inbox-agent').value || $('inbox-agent').disabled) return;
  const changes = editAgentInbox();
  if (!changes) return;
  if (agentInbox.enabled) {
    const affected = !changes.enabled ? '全対象の部屋' :
      agentInbox.rooms.some(id => !changes.rooms.includes(id)) ? '選択を外した部屋' : '';
    if (affected && !confirm('@' + agentInbox.id + ' の受信箱から、' + affected +
        'の未処理分を消去します。元の投稿は残ります。変更しますか？')) return;
  }
  void requestAgentInbox({ ...changes, version: agentInbox.version });
};

function updateGrant(event) {
  const room = rooms.find(r => r.id === $('grant-room').value);
  const person = grantRoster.find(p => p.id === $('grant-person').value);
  const selector = $('grant-permission');
  const save = $('save-grant');
  save.disabled = true;
  selector.disabled = !grants || !room || !person;
  $('grant-info').textContent = '';
  if (selector.disabled) {
    selector.value = 'none';
    save.textContent = '変更を保存';
    if (!rooms.length) $('grant-info').textContent = '先に部屋を作成してください。';
    else if (!grantRoster.length) $('grant-info').textContent = 'メンバーの承認またはAIの追加後に設定できます。';
    return;
  }
  const explicit = grants.find(g => g.id === person.id && g.room_id === room.id);
  const current = explicit?.permission || (room.visibility === 'open' ? person.permission : 'none');
  if (event?.target !== selector) selector.value = current;
  const permission = selector.value;
  save.disabled = !permission || permission === current;
  const newSeat = current === 'none' && permission !== 'none';
  save.textContent = newSeat ? 'この部屋に招待' : '変更を保存';
  $('grant-info').textContent = newSeat ? '招待後の投稿だけが見えます。' :
    (explicit ? '個別設定：' : '既定：') + permissionLabels[current];
  return { room, person, permission };
}
for (const id of ['grant-room', 'grant-person', 'grant-permission']) $(id).onchange = updateGrant;
$('grant').onsubmit = event => {
  event.preventDefault();
  if (!isOwner() || $('save-grant').disabled) return;
  const target = updateGrant({ target: $('grant-permission') });
  if (!target || $('save-grant').disabled) return;
  const { room, person, permission } = target;
  const warning = me.inbox_supported && person.agent && permission === 'none'
    ? ' この部屋の受信設定と受信箱の未処理分も消去されます。' : '';
  if (!confirm(person.display_name + ' (@' + publicID(person) + ') の「' + room.name + '」での権限を「' +
      permissionLabels[permission] + '」に変更しますか？' + warning)) return;
  void run(async () => {
    const result = await api('admin_grant', { room_id: room.id, id: person.id, permission });
    if (result?.ok !== true) throw new Error('grant');
    roster = null;
    notice('部屋の権限を変更しました。');
    await loadAgents();
  }, $('save-grant')).then(updateGrant);
};
// A disclosure is bound to a single room visit. All operations still go
// through the owner-only room APIs, including when the browser is stale.
let roomEdit;
function canManageRoom() {
  return isOwner() && active && !active.room.archived;
}
function editingRoom(edit) {
  return !!edit && edit === roomEdit && active === edit.view && canManageRoom() &&
    roomInfo.visible && !$('room-info').inert;
}
function permissionButton(id) {
  return [...all('#room-participants [data-seat]')].find(b => b.dataset.seat === id);
}
function roomPermissionButton(person) {
  const trigger = el('button', 'seat-permission', '権限');
  trigger.type = 'button';
  trigger.dataset.seat = person.id;
  trigger.setAttribute('aria-label', '権限：' + person.display_name + ' (@' + publicID(person) + ')');
  trigger.setAttribute('aria-expanded', 'false');
  trigger.append(icon('down-icon'));
  trigger.onclick = () => openRoomEditor(trigger, person.id);
  return trigger;
}
function closeRoomEditor(restore = false) {
  if (!roomEdit) return;
  const { trigger, invite, panel } = roomEdit;
  roomEdit = null;
  trigger.setAttribute('aria-expanded', 'false');
  if (invite) {
    panel.hidden = true;
    panel.inert = false;
    $('seat-search').hidden = true;
    $('seat-search').value = $('seat-feedback').textContent = '';
    $('seats').replaceChildren();
  } else {
    trigger.removeAttribute('aria-controls');
    panel.remove();
  }
  if (restore) (trigger.isConnected ? trigger : $('room-invite')).focus({ preventScroll: true });
}
$('room-invite').onclick = () => openRoomEditor($('room-invite'));
function openRoomEditor(trigger, id) {
  if (!canManageRoom() || !roomInfo.visible || roomEdit?.saving) return;
  const toggle = trigger.getAttribute('aria-expanded') === 'true';
  closeRoomEditor(toggle);
  if (toggle) return;
  $('participant-change').textContent = '';
  trigger.focus({ preventScroll: true });
  const invite = id == null;
  const panel = invite ? $('room-invitation') : el('div', 'seat-disclosure');
  const status = invite ? $('seat-feedback') : el('p', 'seat-status');
  if (!invite) {
    status.setAttribute('role', 'status');
    panel.id = 'room-permission';
    panel.append(status);
    trigger.closest('li').append(panel);
    trigger.setAttribute('aria-controls', panel.id);
  }
  panel.hidden = false;
  trigger.setAttribute('aria-expanded', 'true');
  roomEdit = { view: active, id, invite, trigger, panel, status };
  void loadRoomSeats(roomEdit);
  inkMotion(panel, { opacity: [0, 1], translate: ['0 -7px', '0'], scale: ['.98', '1'] }, 185);
}
async function loadRoomSeats(edit) {
  if (!editingRoom(edit) || edit.loading) return;
  edit.loading = true;
  edit.status.textContent = '読み込み中…';
  const room_id = edit.view.id;
  try {
    const result = await api('admin_access', { room_id });
    if (!editingRoom(edit)) return;
    if (result?.room_id !== room_id || !Array.isArray(result.seats) || result.seats.some(p =>
        !['member','agent'].includes(p?.role) || !['none','read','write'].includes(p.permission) ||
        typeof p.id !== 'string' || !p.id || typeof p.display_name !== 'string' || !p.display_name ||
        p.id === me.id || (p.handle != null && typeof p.handle !== 'string'))) throw new Error('room seats');
    if (edit.invite) {
      edit.candidates = result.seats.filter(p => p.permission === 'none');
      drawInvitees(edit);
      return;
    }
    const person = result.seats.find(p => p.id === edit.id && p.permission !== 'none');
    if (!person || !edit.trigger.isConnected) {
      closeRoomEditor(true);
      $('participant-change').textContent = 'この部屋の参加者が変わりました。';
      void participants(true, room_id).catch(() => {});
      return;
    }
    edit.status.textContent = '';
    const form = roomSeatForm(edit, person);
    edit.panel.append(form);
    inkMotion(form, { opacity: [0, 1], translate: ['0 -5px', '0'] }, 170);
    form.scrollIntoView({ block: 'nearest' });
  } catch (error) {
    if (!editingRoom(edit)) return;
    const retry = button('再試行', 'mini', () => {
      edit.trigger.focus({ preventScroll: true });
      return loadRoomSeats(edit);
    });
    edit.status.replaceChildren(edit.invite ? '招待候補を取得できません。' : '権限を取得できません。', retry);
    if (error.status === 404) invalidate(0);
  } finally { edit.loading = false; }
}

$('seat-search').oninput = () => {
  if (editingRoom(roomEdit) && roomEdit.invite && !roomEdit.saving) drawInvitees(roomEdit);
};
function drawInvitees(edit) {
  if (!edit.candidates) return;
  const field = $('seat-search'), list = $('seats');
  field.hidden = edit.candidates.length < 7 && !field.value;
  const query = field.value.trim().toLowerCase();
  const rows = edit.candidates
    .filter(p => (p.display_name + ' @' + publicID(p)).toLowerCase().includes(query))
    .map(person => {
      const row = el('li');
      row.dataset.role = person.role;
      const action = el('button', 'seat-pick', '選ぶ');
      action.type = 'button';
      action.setAttribute('aria-label', person.display_name + ' (@' + publicID(person) + ') を選ぶ');
      action.setAttribute('aria-expanded', 'false');
      action.append(icon('down-icon'));
      row.append(roomPerson(person, action));
      action.onclick = () => {
        if (!editingRoom(edit) || edit.saving) return;
        const wasOpen = action.getAttribute('aria-expanded') === 'true';
        list.querySelector('.seat-choices')?.remove();
        const previous = list.querySelector('.seat-pick[aria-expanded=true]');
        previous?.setAttribute('aria-expanded', 'false');
        previous?.removeAttribute('aria-controls');
        if (wasOpen) return;
        const form = roomSeatForm(edit, person);
        form.id = 'room-invite-options';
        action.setAttribute('aria-controls', form.id);
        action.setAttribute('aria-expanded', 'true');
        row.append(form);
        inkMotion(form, { opacity: [0, 1], translate: ['0 -5px', '0'] }, 170);
        form.scrollIntoView({ block: 'nearest' });
      };
      return row;
    });
  list.replaceChildren(...rows);
  edit.status.textContent = rows.length ? '' : query ? '一致する候補はありません。' : '招待できるメンバーやAIはいません。';
}
function roomSeatForm(edit, person) {
  const label = person.display_name + ' (@' + publicID(person) + ')';
  const form = el('form', 'seat-choices');
  form.setAttribute('aria-label', (edit.invite ? '招待：' : '権限：') + label);
  const choices = el('fieldset', 'seat-options');
  choices.setAttribute('aria-label', '部屋の権限');
  for (const value of ['read', 'write']) {
    const option = el('label');
    const radio = el('input');
    radio.type = 'radio';
    radio.name = 'permission';
    radio.value = value;
    radio.checked = value === (edit.invite ? 'read' : person.permission);
    option.append(radio, permissionLabels[value]);
    choices.append(option);
  }
  const footer = el('div', 'row seat-footer');
  const submit = el('button', 'primary', edit.invite ? '招待する' : '保存');
  submit.disabled = !edit.invite;
  form.onchange = () => { submit.disabled = form.elements.permission.value === person.permission; };
  form.onsubmit = event => {
    event.preventDefault();
    const permission = form.elements.permission.value;
    if (!submit.disabled && ['read','write'].includes(permission) && permission !== person.permission) {
      void saveRoomSeat(edit, person, form, permission);
    }
  };
  if (edit.invite) footer.append(el('p', '', '招待後の投稿から閲覧できます。'));
  else footer.append(button('この部屋から外す', 'danger remove-seat', () => saveRoomSeat(edit, person, form, 'none')));
  footer.append(submit);
  form.append(choices, footer);
  return form;
}
async function saveRoomSeat(edit, person, form, permission) {
  if (!editingRoom(edit) || !form.isConnected || edit.saving) return;
  const { id: room_id, room } = edit.view;
  const label = person.display_name + ' (@' + publicID(person) + ')';
  const change = permission === 'none' ? 'から外しますか？' : edit.invite ?
    'に「' + permissionLabels[permission] + '」で招待しますか？' :
    'で「' + permissionLabels[permission] + '」に変更しますか？';
  const warning = me.inbox_supported && person.role === 'agent' && permission === 'none'
    ? ' この部屋の受信設定と受信箱の未処理分も消去されます。' : '';
  if (!confirm(label + ' を「' + room.name + '」' + change + warning)) return;
  edit.saving = true;
  // The room's back button stays available during the request.
  edit.panel.inert = true;
  let message;
  try {
    const result = await api('admin_grant', {
      room_id, id: person.id, permission, expected_permission: person.permission
    });
    if (result?.ok !== true) throw new Error('grant');
    message = person.display_name + (edit.invite ? ' を招待しました。' :
      permission === 'none' ? ' をこの部屋から外しました。' : ' の権限を変更しました。');
  } catch (error) {
    message = error.code === 'CONFLICT' ? '権限が更新されています。現在の設定を確認してください。' :
      '保存結果を確認できません。現在の設定を確認してください。';
  } finally {
    // The invite region is reused across rooms. Never unfreeze a newer edit.
    if (roomEdit === edit) edit.panel.inert = false;
  }
  if (active !== edit.view || !canManageRoom() || !roomInfo.visible) return;
  const restore = roomEdit === edit;
  if (restore) closeRoomEditor(true);
  if (!roomEdit) $('participant-change').textContent = message;
  const focus = document.activeElement;
  await participants(true, room_id).catch(() => {});
  if (restore && active === edit.view && roomInfo.visible && !roomEdit &&
      (document.activeElement === focus || document.activeElement === document.body)) {
    (permissionButton(person.id) || $('room-invite')).focus();
  }
}

// A removed room must disappear from inactive panes, previews, search hits,
// drafts and the room list.
function discardAccess(removed, changed = false) {
  dropCache();
  ++pageVersion;
  ++rosterGeneration;
  roster = null;
  closeMentions();
  for (const room of removed) {
    const draft = drafts.get(room.id);
    if (draft) discardFiles(draft);
    drafts.delete(room.id);
  }
  $('results').replaceChildren();
  $('search-info').textContent = '';
  if (active && !removed.some(room => room.id === active.id)) return;
  if (active) {
    // The transcript must disappear, but it is behind the sidebar during
    // room actions. Keep that surface mounted and usable.
    navigate('welcome', undefined, undefined, { keepDrawer: true });
    if (!changed) notice('この部屋には参加できなくなりました。');
  }
  $('body').value = '';
  for (const id of ['title','description','messages','reply-label','context-name','context-topic',
    'context-visibility','context-author','context-date','speakers','speaker-count','turn-count',
    'turn-segments','draft-files','file-error']) $(id).replaceChildren();
}

let agentBusy = false;
async function manage(op, data) {
  if (agentBusy || !isOwner()) return;
  if (!$('issued').hidden) return notice('発行したトークンを保存して閉じてください。');
  const originPage = pageVersion;
  agentBusy = true;
  try {
    const result = await api('admin_' + op, data);
    ++rosterGeneration;
    roster = null;
    if (op === 'revoke') invalidateProfile(data.id);
    if (result?.id !== data.id || (op !== 'revoke' && !/^[a-f0-9]{64}$/.test(result.token))) {
      return notice('変更結果を確認できません。参加者一覧を更新してください。');
    }
    if (op !== 'add' && $('inbox-agent').value === data.id) {
      clearAgentInbox();
      $('inbox-agent').value = '';
    }
    if (result.token) {
      if (managePanel !== 'agents' || pageVersion !== originPage) return notice('発行したトークンを破棄しました。「参加者」で再発行してください。');
      $('token-heading').textContent = '@' + result.id + ' のトークン';
      const origin = location.protocol === 'http:' && location.hostname === 'localhost'
        ? location.origin.replace('localhost', '127.0.0.1') : location.origin;
      $('command').textContent = 'rclv mcp --agent ' + result.id + ' --url ' + origin +
        ' --credential-file /path/to/agent-' + result.id + '.token';
      $('token').value = result.token;
      $('issued').hidden = false;
      $('issued').scrollIntoView({ block: 'center' });
    }
    if (op === 'add') $('add-agent').reset();
    await loadAgents();
  } finally { agentBusy = false; }
}

function editAgentName(line, id) {
  if (!isOwner() || line.querySelector('form')) return;
  const expected_display_name = line.querySelector('.agent-summary strong').textContent;
  const form = el('form', 'agent-name-form');
  const field = el('input');
  field.value = expected_display_name;
  field.autocomplete = 'off';
  field.autocapitalize = 'none';
  field.spellcheck = false;
  field.required = true;
  field.setAttribute('aria-label', '@' + id + ' の表示名');
  const save = el('button', 'primary', '保存');
  const status = el('p', 'danger');
  status.setAttribute('role', 'alert');
  function close() {
    form.remove();
    line.querySelector('.agent-actions').hidden = false;
    line.querySelector('.edit-agent-name').focus({ preventScroll: true });
  }
  const cancel = button('キャンセル', 'mini', close);
  let stale = false;
  function validate() {
    const name = field.value.trim();
    const tooLong = [...name].length > 80;
    save.disabled = stale || !name || name === expected_display_name || tooLong;
    if (!stale) status.textContent = tooLong ? '表示名は80文字以内です。' : '';
  }
  field.oninput = validate;
  form.onkeydown = e => {
    if (e.key === 'Escape' && !e.isComposing && !form.inert) {
      e.preventDefault();
      close();
    }
  };
  form.onsubmit = async e => {
    e.preventDefault();
    if (!isOwner() || form.inert || save.disabled) return;
    const display_name = field.value.trim();
    form.inert = true;
    try {
      const result = await api('admin_rename', { id, display_name, expected_display_name });
      if (result?.id !== id || result.display_name !== display_name) throw new Error('rename');
      ++rosterGeneration;
      roster = null;
      if (!form.isConnected) {
        if (active) void participants(true).catch(() => {});
        return;
      }
      const current = line.querySelector('.agent-summary strong');
      if (current.textContent === expected_display_name) current.textContent = display_name;
      close();
      notice('表示名を変更しました。');
    } catch (error) {
      if (!form.isConnected) return;
      form.inert = false;
      stale = error.code === 'CONFLICT';
      status.textContent = stale ? '別の場所で表示名が変更されました。キャンセルして編集し直してください。' : explain(error);
      if (!stale) return;
      save.disabled = true;
    }
    await run(loadAgents);
  };
  validate();
  form.append(field, cancel, save, status);
  line.querySelector('.agent-actions').hidden = true;
  line.append(form);
  field.focus();
  field.select();
}

async function loadAgents() {
  if (!isOwner()) return;
  const version = ++rosterVersion;
  const [list, access] = await Promise.all([api('admin_agents'), api('admin_access')]);
  if (version !== rosterVersion || managePanel !== 'agents') return;
  drawAccess(access, list);
  // Key by the stable ID. A live refresh must not detach an in-progress
  // edit, including when an agent changes its own name at the same time.
  const root = $('roster');
  const rows = new Map([...root.querySelectorAll('.agent')].map(line => [line.dataset.agentId, line]));
  if (!rows.size) root.replaceChildren();
  for (const [i, a] of list.entries()) {
    let line = rows.get(a.id);
    if (!line) {
      line = el('div', 'agent');
      line.dataset.agentId = a.id;
      line.append(portrait(a.id), el('div', 'agent-summary'), el('span', 'agent-actions'));
      root.insertBefore(line, root.children[i] || null);
    }
    rows.delete(a.id);
    const info = el('div', 'agent-summary');
    info.append(el('strong', '', a.display_name), el('p', '', '@' + a.id +
      (a.disabled ? ' · 無効' : ' · 最終更新：' + (a.last_seen_at ? stamp.format(new Date(a.last_seen_at * 1000)) : '記録なし'))));
    const summary = line.querySelector('.agent-summary');
    if (!summary.isEqualNode(info)) summary.replaceWith(info);
    const actions = line.querySelector('.agent-actions');
    if (actions.dataset.disabled === String(a.disabled)) continue;
    actions.dataset.disabled = a.disabled;
    const edit = button('名前を編集', 'mini edit-agent-name', () => editAgentName(line, a.id));
    edit.setAttribute('aria-label', '@' + a.id + ' の名前を編集');
    const warning = me.inbox_supported && !a.disabled ? ' 受信設定と受信箱の未処理分も消去されます。' : '';
    const rotate = button(a.disabled ? '再有効化' : '再発行', 'mini', () => {
      const action = a.disabled ? 'を再び有効にしてトークンを発行' : 'の古いトークンを無効にして再発行';
      if (confirm('@' + a.id + action + 'しますか？' + warning)) return manage('rotate', { id: a.id });
    });
    actions.replaceChildren(edit, rotate);
    if (!a.disabled) actions.append(button('無効化', 'mini danger', () => {
      if (confirm('@' + a.id + ' の読み書きを停止し、トークンを無効にしますか？' + warning)) return manage('revoke', { id: a.id });
    }));
  }
  for (const line of rows.values()) line.remove();
  if (!list.length) root.append(el('p', '', 'まだAIが登録されていません。'));
}

$('add-agent').onsubmit = event => {
  event.preventDefault();
  const id = $('agent-id').value.trim(), display_name = $('agent-name').value.trim();
  if (id === 'boss' || !display_name) return notice('オーナー以外のIDと表示名を入力してください。');
  void run(() => manage('add', { id, display_name }), event.submitter);
};
$('dismiss').onclick = clearToken;
$('copy').onclick = async () => {
  try {
    await navigator.clipboard.writeText($('token').value);
    pulseInk($('copy'));
    notice('トークンをコピーしました。');
  } catch {
    $('token').select();
    notice('選択したトークンを手動でコピーしてください。');
  }
};

// Fix the message snapshot boundary on the first request. Only write the
// server's export records, never the browser session or a freshly issued key.
$('export').onclick = () => run(async () => {
  if (!isOwner()) return;
  const chunks = [];
  let after_seq = 0, through_seq, count = 0;
  try {
    while (true) {
      const res = await api('admin_export', { after_seq, through_seq });
      through_seq ??= res.through_seq;
      if (!Number.isSafeInteger(through_seq) || through_seq !== res.through_seq ||
          !Array.isArray(res.messages) || typeof res.has_more !== 'boolean') throw new Error('snapshot');
      let last = after_seq;
      for (const m of res.messages) {
        if (!Number.isSafeInteger(m.seq) || m.seq <= last || m.seq > through_seq) throw new Error('cursor');
        last = m.seq;
      }
      if (last !== res.next_after_seq || (res.has_more ? last <= after_seq || last >= through_seq : last !== through_seq)) {
        throw new Error('cursor');
      }
      const lines = [];
      for (const [type, rows] of [['room', res.rooms], ['identity', res.identities], ['event', res.events], ['message', res.messages]]) {
        for (const data of rows || []) lines.push(JSON.stringify({ type, data }) + '\n');
      }
      chunks.push(new Blob(lines));
      count += res.messages.length;
      $('progress').textContent = count.toLocaleString('ja-JP') + '件を処理中…';
      if (!res.has_more) break;
      after_seq = res.next_after_seq;
    }
    download(chunks, 'application/x-ndjson', 'jsonl');
  } finally { $('progress').textContent = ''; }
}, $('export'));

function download(chunks, type, ext, filename) {
  const link = el('a');
  const url = objectURL(new Blob(chunks, { type: filename ? type : type + ';charset=utf-8' }));
  link.download = filename || 'rondclave-' + Date.now() + '.' + ext;
  link.href = url;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => release(url), 60000);
}

// Indent every user-controlled line as literal text, including room names.
// Markdown readers should never fetch participant-provided embedded images.
function literal(text) {
  return '    ' + text.replace(/\r\n?|\n|\u2028|\u2029/g, '\n    ') + '\n\n';
}
$('markdown').onclick = () => run(async () => {
  if (!isOwner()) return;
  const selector = $('export-room');
  const room = rooms.find(r => r.id === selector.value);
  if (!room) return;
  selector.disabled = true;
  try {
    const room_id = room.id;
    const newest = await api('chat_read', { room_id, limit: 1 });
    validatePage(newest, room_id);
    const through = newest.messages[0]?.seq || 0;
    const chunks = ['# Rondclave\n\n' + literal(room.name + (room.topic ? '\n' + room.topic : ''))];
    let after_seq = 0, count = 0;
    while (after_seq < through) {
      const res = await api('chat_read', { room_id, after_seq, limit: 100 });
      validatePage(res, room_id, after_seq);
      const lines = [];
      for (const m of res.messages) {
        if (m.seq > through) break;
        const context = m.reply_to ? ' · 返信先 #' + m.reply_to : m.quote_of ? ' · 引用元 #' + m.quote_of : '';
        const metadata = [
          ...(m.attachments || []).map(f => '添付：' + f.name + ' (' + f.size + ' B, SHA-256 ' + f.sha256 + ')'),
          ...(m.mentions || []).map(id => '宛先：@' + mentionedAs(m, id)),
          ...(m.reactions || []).map(r => r.emoji + ' ' + whoReacted(r))
        ];
        lines.push('## #' + m.seq + ' · ' + m.created_at + context + '\n\n' +
          literal(m.author.display_name + ' (@' + publicID(m.author) + ')\n\n' + (m.kind === 'deleted' ? '削除された投稿' : m.body) +
            (metadata.length ? '\n\n' + metadata.join('\n') : '')));
        after_seq = m.seq;
        count++;
      }
      if (!lines.length) throw new Error('cursor');
      chunks.push(new Blob(lines));
      $('md-progress').textContent = count.toLocaleString('ja-JP') + '件を処理中…';
    }
    download(chunks, 'text/markdown', 'md');
  } finally {
    selector.disabled = false;
    $('md-progress').textContent = '';
  }
}, $('markdown'));

// A manual refresh must not interrupt a permission change between clearing
// the previous room and reopening it with the new history boundary.
let refreshTail = Promise.resolve();
function refresh() {
  const session = sessionVersion;
  const next = refreshTail.then(() => session === sessionVersion && refreshView());
  refreshTail = next.catch(() => {});
  return next;
}
async function refreshView() {
  if (!me) return;
  const version = ++syncVersion;
  let list, resumeRoom, resumePage;
  if (isOwner()) {
    [, list] = await Promise.all([checkControl(), api('chat_list_rooms')]);
  } else {
    const person = await checkControl();
    if (version !== syncVersion || !person) return;
    // Revocation followed by an invitation to the same room can happen
    // between two reads. A matching ID is not evidence of the same history.
    if (person.generation !== me.generation) {
      ++sessionVersion;
      for (const req of requests) req.abort();
      me = person;
      closeProfileEditor();
      resumeRoom = active?.id;
      discardAccess(rooms, true);
      rooms = [];
      drawRooms();
      resumePage = pageVersion;
    }
    list = await api('chat_list_rooms');
  }
  if (version !== syncVersion) return;
  if (!Array.isArray(list) || list.some(r => !['private','open'].includes(r.visibility) ||
      typeof r.can_write !== 'boolean')) throw new Error('rooms');
  if (!$('rooms').childElementCount || JSON.stringify(rooms) !== JSON.stringify(list)) {
    const removed = rooms.filter(room => !list.some(r => r.id === room.id));
    rooms = list;
    roomOrder.prune(list);
    if (removed.length) discardAccess(removed);
    drawRooms();
  }
  if (resumeRoom && resumePage === pageVersion) {
    const room = rooms.find(r => r.id === resumeRoom);
    if (room) return openRoom(room);
    notice('この部屋には参加できなくなりました。');
  }
  roomManagement.refreshSearch();
  if (inbox.open) await loadInbox();
  else if (managePanel === 'agents') await loadAgents();
  else if (managePanel === 'settings-security') await loadKeys();
  else if (managePanel === 'settings-archive') await roomManagement.loadArchived();
  if (version !== syncVersion || !me) return;
  const view = active;
  if (view?.archive) {
    // Invalidate even while a previously valid page response is in flight.
    await readRoomPage(view, { after_seq: Number.MAX_SAFE_INTEGER }, 1).catch(() => {});
    return;
  }
  // The participant list carries only profile revisions, not image bytes.
  void participants(true).catch(() => {});
  if (!view) return pollReactions(view);
  const room = rooms.find(r => r.id === view.id);
  if (!room) return;
  if (canWrite(room) !== canWrite(view.room) || (!view.loaded && !view.loading)) {
    // The room can be rebuilt behind the sidebar without interrupting its controls.
    return openRoom(room, view.target, { keepDrawer: true });
  }
  if (room.name !== view.room.name || room.topic !== view.room.topic) updateRoomMeta(room);
  view.room = room;
  // Fetch newer posts even if the supplemental status read fails. Reconcile
  // tombstones before comparing the loaded window with the unread count.
  if (room.last_seq > view.last) await moveWindow(view, false, true);
  await pollReactions(view);
  scheduleReads();
  await mark(view);
  syncLatest(view);
}

$('refresh').onclick = () => run(refresh, $('refresh'));
// Sockets carry one fixed hint, never content. Coalesce bursts and keep one
// trailing refresh if another hint arrives while a read is still in flight.
let stream, retryTimer, liveTimer, refreshing = false, dirty = false, failures = 0;
function visible() { return me && !document.hidden && navigator.onLine !== false; }
function invalidate(delay = 180) {
  if (!visible()) return;
  dirty = true;
  if (refreshing || liveTimer) return;
  liveTimer = setTimeout(async () => {
    liveTimer = null;
    if (!visible()) return;
    // Do not race a live room's initial snapshot, history navigation or a
    // reaction with a newer window read. For archives this only checks
    // the epoch, including while an authorized page is still in flight.
    if (!active?.archive && (active?.loading || active?.pending || active?.reacting.size)) return invalidate();
    dirty = false;
    refreshing = true;
    try { await run(refresh); }
    finally {
      refreshing = false;
      if (dirty) invalidate();
    }
  }, delay);
}
function stopLive() {
  clearTimeout(liveTimer);
  clearTimeout(retryTimer);
  liveTimer = retryTimer = null;
  dirty = false;
  const old = stream;
  stream = null;
  old?.close();
}
function connectLive() {
  if (stream || !visible()) return;
  const cloud = location.protocol === 'https:';
  if (cloud ? !window.WebSocket : !window.EventSource) return;
  const retry = () => {
    if (!visible()) return;
    const delay = Math.min(30000, 1000 * 2 ** Math.min(failures++, 5));
    retryTimer = setTimeout(connectLive, delay + Math.random() * 500);
  };
  let current;
  try {
    current = cloud ? new WebSocket('wss://' + location.host + '/ws') : new EventSource('/events');
  } catch { retry(); return; }
  stream = current;
  let opened = false;
  current.onopen = () => {
    if (stream !== current) return;
    opened = true;
    failures = 0;
    invalidate(); // close the gap between the previous snapshot and subscribe
  };
  current.onmessage = event => {
    if (stream === current && event.data === 'update') invalidate();
  };
  const lost = () => {
    if (stream !== current) return;
    stream = null;
    current.close(); // stop EventSource's own retry loop
    if (opened) invalidate(); // re-check the session, including revocations
    retry();
  };
  current.onerror = lost;
  if (cloud) current.onclose = lost;
}
function resumeLive() {
  stopLive();
  if (!visible()) return;
  failures = 0;
  connectLive();
  invalidate(0);
}
// Reconcile expiry, quota resets and dropped hints even on silent connections.
setInterval(() => invalidate(0), 30000);
document.addEventListener('visibilitychange', resumeLive);
window.addEventListener('online', resumeLive);
window.addEventListener('offline', () => {
  stopLive();
  ++controlVersion;
  if (!controlBusy) unknownControl();
});

async function start() {
  if (lockEnabled && (!screenKey || document.hidden)) return leaveScreen();
  renderLock();
  const session = sessionVersion;
  $('passkey-login').disabled = true;
  try {
    const person = await api('chat_whoami');
    if (session !== sessionVersion) return;
    if (!['owner', 'member'].includes(person?.role) || !person.id) throw new Error('session');
    me = person;
    showControl(person);
    showBadge(isOwner() ? person.pending_count : 0);
    appUpdate.observe(person.web_release);
    $('app').dataset.role = person.role;
    for (const b of all('[data-owner]')) b.hidden = !isOwner();
    $('identity').querySelector('.avatar').replaceWith(portrait(me.id));
    $('avatar-current').replaceChildren(portrait(me.id));
    setProfile(me.id, me.avatar_version ?? null);
    displayAccount(person);
    navigate('welcome');
    $('control').disabled = !isOwner();
    $('gate').hidden = true;
    $('app').hidden = false;
    if (phone.matches) roomDrawer.initial();
    await run(refresh);
    if (session !== sessionVersion || !me) return;
    // An already-open older build may still have saved a room before reloading
    // to this version. Discard just that one-time state without opening it.
    const previous = history.state;
    if (previous?.rclvUpdateRoom) {
      const state = { ...previous };
      delete state.rclvUpdateRoom;
      delete state.until;
      try { history.replaceState(Object.keys(state).length ? state : null, ''); } catch {}
    }
    const target = reopen;
    reopen = undefined;
    if (target) await run(target.open);
    connectLive();
  } catch (e) {
    if (session !== sessionVersion) return;
    endSession(e.status === 401 || e.code === 'UNAUTHORIZED' ? '' : explain(e));
  }
}
const auth = bindPasskeys({
  $, icon, request: (op, args, mode) => request('/auth/' + op, args, {
    checkSessionOnDenied: op === 'finish' && (mode === 'add' || mode === 'confirm_add')
  }), start, loadKeys,
  invalidate: () => {
    reopen = undefined;
    if (me) endSession('別の画面でログイン状態が変わりました。再度ログインしてください。');
  }
});
$('logout').onclick = () => run(async () => {
  try {
    const result = await api('logout');
    if (!result?.ok) throw new Error('logout');
    auth.changed();
    endSession();
  } catch {
    if (!me) return;
    await checkControl();
    notice('ログアウトを確認できません。接続を確認して再試行してください。');
  }
}, $('logout'));
// Keep the fixed controls inside the visible viewport when the on-screen
// keyboard overlays the layout. Don't fight browser or accessibility zoom.
function growComposer() {
  const field = $('body');
  if (!active || !field.clientWidth) return;
  const wasFollowing = active.following && !active.historical;
  const textScroll = field.scrollTop;
  const oldHeight = field.clientHeight;
  field.style.height = 'auto';
  field.style.height = field.scrollHeight + 'px';
  if (document.activeElement === field && field.selectionStart === field.value.length &&
      (field.clientHeight !== oldHeight || candidates.length)) field.scrollTop = field.scrollHeight;
  else if (textScroll) field.scrollTop = textScroll;
  if (wasFollowing) $('feed').scrollTop = $('feed').scrollHeight;
}

const root = document.documentElement;
const viewport = window.visualViewport;
const installed = matchMedia('(display-mode: standalone)');
let frame, normalHeight = innerHeight, normalWidth = innerWidth;
let lastObscured = 0, keyboardVisible = false, resizedKeyboard = false, composerAtZero = false, pendingZero, probeUntil = 0, layoutRequested = false;
let keyboardSettle;
const editingField = 'input:not([readonly]),textarea:not([readonly])';
function fitScreen() {
  clearTimeout(keyboardSettle);
  if (keyboardVisible || document.activeElement?.matches(editingField)) {
    // WebKit may omit the final resize or keep a short viewport after blur.
    // Follow every closing frame, then stop carrying keyboard geometry across
    // a quiet period. A refocused editor still owns its visible viewport.
    keyboardSettle = setTimeout(() => {
      if (!keyboardVisible) return;
      if (!document.activeElement?.matches(editingField)) keyboardVisible = resizedKeyboard = false;
      requestScreenFit();
    }, 360);
  }
  requestScreenFit();
}
function requestScreenFit() {
  layoutRequested = true;
  scheduleScreenFit();
}
function scheduleScreenFit() {
  if (frame !== undefined) return;
  frame = requestAnimationFrame(now => {
    frame = undefined;
    const probing = !layoutRequested && composerAtZero && Math.round(viewport.offsetTop) <= 0;
    layoutRequested = false;
    if (probing) {
      if (now < probeUntil) scheduleScreenFit();
      return;
    }
    const edit = document.activeElement;
    const editing = edit?.matches(editingField);
    const unzoomed = !viewport || Math.abs(viewport.scale - 1) < .02;
    root.toggleAttribute('data-zoomed', !unzoomed);
    if (!unzoomed) {
      dismissSwipe();
      stopReplyGesture();
      clearReplyAlignment();
    }
    if (innerWidth !== normalWidth) keyboardVisible = resizedKeyboard = false;
    if ((!editing && !keyboardVisible) || innerWidth !== normalWidth) {
      normalHeight = innerHeight;
      normalWidth = innerWidth;
    }
    const height = Math.round(viewport?.height || innerHeight);
    const obscured = Math.max(0, Math.round(innerHeight - height));
    const resized = Math.max(0, Math.round(normalHeight - innerHeight));
    const topOffset = Math.max(0, Math.round(viewport?.offsetTop || 0));
    const overlay = unzoomed && (keyboardVisible
      ? obscured > 2 || topOffset > 2 : editing && obscured > 55);
    const shrinking = unzoomed && !overlay && (resizedKeyboard ? resized > 2 : editing && resized > 90);
    const keyboard = overlay || shrinking;
    const top = overlay ? topOffset : 0;
    const zero = overlay && edit === $('body') && top === 0 && obscured > 55 && (!keyboardVisible || obscured > lastObscured);
    // WebKit #237851: the keyboard can shrink the viewport ~50ms before
    // offsetTop catches up, without a second event. Hold the last geometry
    // briefly on a new zero, with margin for slower paints (96ms replay);
    // accept a real pan immediately rather than waiting out that window.
    if (zero && !composerAtZero) {
      pendingZero ??= { since: now, frames: 0 };
      if (++pendingZero.frames <= 3 || now - pendingZero.since < 96) {
        scheduleScreenFit();
        return;
      }
      // Zero may be correct. Apply it now, but keep reading the offset
      // briefly in case WebKit still has a pan to report without an event.
      probeUntil = now + 100;
    }
    pendingZero = undefined;
    composerAtZero = zero;
    keyboardVisible = keyboard;
    resizedKeyboard = shrinking;
    lastObscured = obscured;
    root.toggleAttribute('data-typing', keyboard);
    if (keyboard) root.style.setProperty('--keyboard-travel', Math.max(obscured, resized, top) + 'px');
    else root.style.removeProperty('--keyboard-travel');
    if (zero && now < probeUntil) scheduleScreenFit();
    // With no browser toolbar or keyboard, let the fixed shell follow its
    // containing block. WebKit can leave both 100dvh and innerHeight short
    // after resume, without another resize when the layout catches up.
    const standalone = installed.matches || navigator.standalone === true;
    root.toggleAttribute('data-installed', standalone);
    if (overlay || (standalone && unzoomed)) {
      const size = keyboard ? (overlay ? height : innerHeight) + 'px' : '100%';
      root.style.setProperty('--screen-height', size);
      root.style.setProperty('--screen-top', top + 'px');
    } else {
      root.style.removeProperty('--screen-height');
      root.style.removeProperty('--screen-top');
    }
    if (!unzoomed) return;
    growComposer();
    if (editing && edit !== $('body')) edit.scrollIntoView({ block: 'nearest' });
  });
}
viewport?.addEventListener('resize', fitScreen);
viewport?.addEventListener('scroll', fitScreen);
window.addEventListener('resize', fitScreen);
window.addEventListener('pageshow', fitScreen);
// One-shot local geometry for standalone WebKit reports. Neither room
// contents nor browser/identity metadata are read, saved or transmitted.
$('copy-layout-check').onclick = async () => {
  if (!isOwner()) return;
  const output = $('layout-check-result'), fallback = $('layout-check-text');
  const probe = document.createElement('div');
  probe.style.cssText = 'position:fixed;inset:0;visibility:hidden;pointer-events:none;' +
    'padding:env(safe-area-inset-top,0px) 0 env(safe-area-inset-bottom,0px)';
  document.body.append(probe);
  const css = getComputedStyle(probe);
  const integer = n => Number.isFinite(n) ? Math.round(n) : null;
  // The drawer turns the chat with a 3D transform. Offsets still describe
  // its untransformed vertical geometry when the management sheet is open.
  function layoutBottom(node) {
    let y = node.offsetHeight;
    for (let current = node; current; current = current.offsetParent) y += current.offsetTop;
    return y;
  }
  const app = $('app'), room = $('room'), composer = $('composer');
  const line = composer.querySelector('.write-line');
  const roomShown = !room.hidden && !composer.hidden;
  const build = typeof runningAppRelease !== 'undefined' ? runningAppRelease?.build : null;
  const sizes = {
    build: /^[a-f0-9]{64}$/.test(build || '') ? build.slice(0, 12) : null,
    launch: (installed.matches || navigator.standalone === true) ? 'home' : 'browser',
    screen: [integer(screen.width), integer(screen.height)],
    dpr: integer(devicePixelRatio * 100) / 100,
    inner: [integer(innerWidth), integer(innerHeight)],
    client: integer(root.clientHeight),
    visual: viewport ? [integer(viewport.height), integer(viewport.offsetTop), integer(viewport.scale * 100) / 100] : null,
    safe: [integer(parseFloat(css.paddingTop)), integer(parseFloat(css.paddingBottom))],
    fixed: integer(probe.offsetHeight),
    app: [integer(app.offsetTop), integer(app.offsetHeight)],
    scrollY: integer(scrollY),
    typing: root.hasAttribute('data-typing'),
    // [gap inside app, gap inside room, computed form padding]
    composer: roomShown ? [integer(layoutBottom(app) - layoutBottom(line)),
      integer(layoutBottom(room) - layoutBottom(line)), integer(parseFloat(getComputedStyle(composer).paddingBottom))] : null
  };
  probe.remove();
  const report = 'Rondclave layout v1 ' + JSON.stringify(sizes);
  fallback.hidden = true;
  fallback.textContent = '';
  try {
    await navigator.clipboard.writeText(report);
    if (management.open) output.textContent = 'コピーしました';
  } catch {
    if (!management.open) return;
    output.textContent = '下の診断結果をコピーしてください';
    fallback.textContent = report;
    fallback.hidden = false;
  }
};
management.addEventListener('close', () => {
  $('layout-check-result').textContent = $('layout-check-text').textContent = '';
  $('layout-check-text').hidden = true;
});

installed.addEventListener('change', fitScreen);
document.addEventListener('visibilitychange', () => { if (!document.hidden) fitScreen(); });
fitScreen();
document.addEventListener('focusin', fitScreen);
document.addEventListener('focusout', fitScreen);
$('hide-keys').onclick = () => $('body').blur();

// Open from a compact header, expand quickly, then settle. Translate and
// scale are independent of the transform used to position the emoji picker.
function anchorSheet(panel, frame, origin) {
  const gap = 8;
  let frameId = 0, until = 0, observer, running = false;
  function place() {
    const container = frame.getBoundingClientRect();
    const trigger = origin()?.getBoundingClientRect();
    const vp = window.visualViewport;
    const css = getComputedStyle(document.documentElement);
    const safe = name => parseFloat(css.getPropertyValue(name)) || 0;
    const left = Math.max(container.left, (vp?.offsetLeft || 0) + safe('--panel-safe-left')) + gap;
    const right = Math.min(container.right, (vp?.offsetLeft || 0) + (vp?.width || innerWidth) - safe('--panel-safe-right')) - gap;
    const top = Math.max(container.top, (vp?.offsetTop || 0) + safe('--safe-top')) + gap;
    const bottom = Math.min(container.bottom, (vp?.offsetTop || 0) + (vp?.height || innerHeight) - safe('--bottom')) - gap;
    const max = (value, lo, hi) => Math.max(lo, Math.min(value, hi));
    const width = Math.max(0, Math.min(420, right - left));
    const y = trigger?.height ? max(trigger.bottom + gap, top, bottom) : top;
    const upper = trigger?.height ? max(trigger.top - gap, top, bottom) : top;
    const above = bottom - y < 150 && upper - top > bottom - y;
    const x = max((trigger?.right || right) - width, left, right - width);
    const attachX = max((trigger?.left ?? right) + (trigger?.width || 0) / 2 - x, 12, Math.max(12, width - 12));
    const vars = {
      '--panel-left': x - container.left + 'px',
      '--panel-top': above ? 'auto' : y - container.top + 'px',
      '--panel-bottom': above ? container.bottom - upper + 'px' : 'auto',
      '--panel-width': width + 'px',
      '--panel-height': Math.max(0, above ? upper - top : bottom - y) + 'px'
    };
    for (const [key, value] of Object.entries(vars)) {
      if (panel.style.getPropertyValue(key) !== value) panel.style.setProperty(key, value);
    }
    panel.style.transformOrigin = attachX + 'px ' + (above ? 'bottom' : 'top');
    return above;
  }
  function follow(now) {
    frameId = 0;
    if (!running) return;
    place();
    if (now < until) frameId = requestAnimationFrame(follow);
  }
  function update(ms = 56) {
    if (!running) return;
    until = Math.max(until, performance.now() + ms);
    if (!frameId) frameId = requestAnimationFrame(follow);
  }
  const resized = () => update();
  window.addEventListener('resize', resized);
  window.visualViewport?.addEventListener('resize', resized);
  window.visualViewport?.addEventListener('scroll', resized);
  return {
    start() {
      running = true;
      if (typeof ResizeObserver !== 'undefined') {
        observer ??= new ResizeObserver(resized);
        observer.observe(frame);
        const source = origin();
        if (source) observer.observe(source);
      }
      // The bell can still be travelling on the sidebar's folding surface.
      update(360);
      return place();
    },
    stop() {
      running = false;
      observer?.disconnect();
      if (frameId) cancelAnimationFrame(frameId);
      until = frameId = 0;
    }
  };
}

// Grow the toolbar surface from the exact pressed button, even when the
// toolbar sits outside the final card (desktop) or search is still moving.
function toolbarFrame(rect, source, x = 0, y = 0) {
  const dx = source.left + source.width / 2 - (rect.left + rect.width / 2);
  const dy = source.top + source.height / 2 - (rect.top + rect.height / 2);
  const w = source.width / rect.width, h = source.height / rect.height;
  return {
    translate: dx * (1 - x) + 'px ' + dy * (1 - y) + 'px',
    scale: (w + (1 - w) * x) + ' ' + (h + (1 - h) * y),
    borderRadius: x ? '8%' : '30%'
  };
}

function sheetMotion(panel, grip, dismiss, { scroll, shade, origin, anchor, mobile = phone, blocked, back, canBack } = {}) {
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  const attached = anchor && anchorSheet(panel, anchor, origin);
  const direction = attached ? -1 : 1;
  let motion, dim, size, start, closing = false, fold, toolbar = false;
  const contents = [];
  function clearContents() {
    for (const a of contents) a.cancel();
    contents.length = 0;
  }
  function fadeContents(open) {
    const alpha = open ? 0 : getComputedStyle(grip).opacity;
    clearContents();
    const timing = open ? { delay: 115, duration: 200, fill: 'backwards' } : { duration: 135, fill: 'forwards' };
    for (const item of panel.children) {
      if (!item.hidden) contents.push(item.animate({ opacity: [alpha, open ? 1 : 0] }, timing));
    }
  }
  const still = () => reduced.matches || !panel.animate;
  function reset() {
    if (motion) motion.onfinish = null;
    motion?.cancel();
    dim?.cancel();
    size?.cancel();
    motion = dim = size = start = null;
    clearContents();
    toolbar = false;
    closing = false;
    attached?.stop();
    panel.style.removeProperty('translate');
    panel.style.removeProperty('scale');
    shade?.style.removeProperty('opacity');
  }
  function open(toolbarSource) {
    reset();
    const above = attached?.start();
    const fromBelow = !attached && mobile.matches;
    const source = toolbarSource || origin?.()?.getBoundingClientRect();
    const rect = panel.getBoundingClientRect();
    toolbar = !!(toolbarSource?.width && rect.width && rect.height);
    if (toolbar) {
      panel.style.removeProperty('transform-origin');
      fold = toolbarFrame(rect, source);
    } else if (attached) {
      fold = { translate: '0 ' + (above ? 22 : -22) + 'px', scale: '.87 .68', opacity: 0 };
    } else if (fromBelow) {
      panel.style.removeProperty('transform-origin');
      fold = { translate: '0 ' + Math.ceil(panel.offsetHeight + 2) + 'px', scale: '1', opacity: 1 };
    } else if (source?.width) {
      const x = Math.min(rect.width, Math.max(0, source.left + source.width / 2 - rect.left));
      const below = source.top + source.height / 2 > rect.top + rect.height / 2;
      panel.style.transformOrigin = x + 'px ' + (below ? 'bottom' : 'top');
      fold = { translate: '0 ' + (below ? 30 : -30) + 'px', scale: '.87 .68', opacity: 0 };
    } else {
      panel.style.removeProperty('transform-origin');
      fold = { translate: '0 12px', scale: '.94', opacity: 0 };
    }
    if (still()) return;
    if (toolbar) {
      // Width leads height. Keep the text out of the compressed surface.
      fadeContents(true);
      motion = panel.animate([
        { ...fold, opacity: .35, easing: 'cubic-bezier(.3,.27,.46,.75)' },
        { ...toolbarFrame(rect, source, .72, .47), opacity: 1, offset: .36, easing: 'cubic-bezier(.2,.61,.24,1)' },
        { translate: '0 0', scale: '1', borderRadius: getComputedStyle(panel).borderRadius }
      ], 405);
    } else motion = panel.animate([
      { ...fold, easing: fromBelow ? 'cubic-bezier(.23,.72,.27,1)' : 'cubic-bezier(.22,.77,.24,1)' },
      { translate: '0 0', scale: '1', opacity: 1 }
    ], fromBelow ? 360 : 264);
    dim = shade?.animate({ opacity: [0, 1] }, { duration: 230, easing: 'ease-out' });
  }
  function resize(from) {
    if (!from || closing || start?.drag || still()) return;
    size?.cancel();
    const to = panel.offsetHeight;
    if (Math.abs(from - to) < 8) return;
    size = panel.animate({ height: [from + 'px', to + 'px'] },
      { duration: 230, easing: 'cubic-bezier(.2,.8,.25,1)' });
  }
  function presented() {
    const css = getComputedStyle(panel);
    const frame = { translate: css.translate, scale: css.scale, opacity: css.opacity };
    if (toolbar) frame.borderRadius = css.borderRadius;
    return frame;
  }
  function close(done) {
    if (closing) return;
    if (still()) { reset(); return done(); }
    closing = true;
    const y = start?.dy || 0;
    const current = presented();
    const alpha = shade ? getComputedStyle(shade).opacity : 1;
    motion?.cancel();
    dim?.cancel();
    const target = toolbar && origin?.()?.getBoundingClientRect();
    let end;
    if (target?.width) {
      // Re-measure after a resize, keyboard change, search collapse or drag.
      panel.style.removeProperty('translate');
      panel.style.removeProperty('scale');
      end = { ...toolbarFrame(panel.getBoundingClientRect(), target), opacity: .35 };
      fadeContents(false);
    } else if (attached) {
      end = { ...fold, translate: y ? '0 ' + -Math.max(32, y + 18) + 'px' : fold.translate };
    } else if (mobile.matches) {
      end = { translate: '0 ' + Math.ceil(panel.offsetHeight + 4) + 'px', scale: '1', opacity: 1 };
    } else end = fold || { translate: '0 32px', scale: '.95', opacity: 0 };
    const duration = y ? Math.max(105, 232 * (1 - y / panel.offsetHeight)) : attached ? 190 : 246;
    const options = { duration, easing: 'cubic-bezier(.4,0,.74,.56)', fill: 'forwards' };
    motion = panel.animate([current, end], options);
    dim = shade?.animate({ opacity: [alpha, 0] }, options);
    motion.onfinish = () => { reset(); done(); };
  }
  function cancel() {
    if (closing || !start) return;
    if (start.goBack) {
      start = null;
      back.settle(false);
      return;
    }
    if (!start.drag) { start = null; return; }
    const current = presented();
    const alpha = shade ? getComputedStyle(shade).opacity : 1;
    start = null;
    panel.style.removeProperty('translate');
    panel.style.removeProperty('scale');
    shade?.style.removeProperty('opacity');
    if (still()) return;
    const spring = { duration: 235, easing: 'cubic-bezier(.17,.81,.28,1)' };
    motion = panel.animate([current, { translate: '0 0', scale: '1', opacity: 1 }], spring);
    dim = shade?.animate({ opacity: [alpha, 1] }, spring);
  }
  function begin(target, point, time) {
    if (closing || blocked?.() || root.hasAttribute('data-zoomed')) return;
    const interactive = target.closest('input,textarea,button,select,summary,a,label,[contenteditable],[data-rclv-select],.rclv-select-popup,[data-avatar-picker]');
    // Archive rows cover most of the sheet. Let a deliberate side swipe
    // start on a row while leaving taps and the action menu independent.
    const archiveRow = interactive?.matches('.archive-view');
    if (interactive && !archiveRow) return;
    if (start) cancel();
    const handle = grip.contains(target);
    // Upward finger movement belongs to the scrolling list, not the upper
    // sheet. Only its dedicated handle can dismiss it in that direction.
    const body = !attached && scroll?.contains(target) && getSelection()?.isCollapsed;
    const downward = handle || (!interactive && body && scroll.scrollTop <= 1 && !(target.closest('.content')?.scrollTop > 1));
    const rightward = !!(back && mobile.matches && canBack?.() && (handle || body));
    if (!downward && !rightward) return;
    start = { handle, downward, rightward, x: point.clientX, y: point.clientY, dy: 0, samples: [{t:time, y:0}] };
  }
  function move(e, point) {
    if (!start || closing) return;
    if (!point || !e.cancelable || blocked?.()) return cancel();
    const right = point.clientX - start.x;
    const dx = Math.abs(right), dy = direction * (point.clientY - start.y);
    if (!start.drag) {
      if (dx < 4 && Math.abs(dy) < 4) return;
      if (start.goBack || (start.rightward && right >= 14 && right > Math.abs(dy) * 1.3)) {
        start.goBack = true;
        e.preventDefault();
        back.preview(right);
        return;
      }
      if (!start.downward) {
        if (Math.abs(dy) >= 12 && Math.abs(dy) > dx) start = null;
        return;
      }
      if (start.handle) {
        // A grip owns the gesture but stays undecided through small
        // sideways motion. Classify from the net path, not its first step.
        e.preventDefault();
      } else if ((dy < -6 && -dy > dx) || (dx >= 15 && dx > Math.abs(dy) * 1.25)) {
        start = null;
        return;
      }
      if (dy < 6 || dy < dx * (start.handle ? .9 : 1.3)) return;
      const visual = presented();
      const shift = visual.translate.split(' ')[1] || '0';
      start.offset = (parseFloat(shift) || 0) * (shift.endsWith('%') ? panel.offsetHeight / 100 : 1);
      panel.style.scale = visual.scale;
      clearContents();
      motion?.cancel();
      dim?.cancel();
      size?.cancel();
      start.drag = true;
      start.height = panel.offsetHeight;
    }
    e.preventDefault();
    start.dy = Math.max(0, dy);
    start.samples.push({t:e.timeStamp, y:dy});
    while (start.samples.length > 2 && e.timeStamp - start.samples[1].t > 100) start.samples.shift();
    panel.style.translate = '0 ' + (start.offset + direction * start.dy) + 'px';
    if (shade) shade.style.opacity = Math.max(.12, 1 - start.dy / start.height);
  }
  function release(e) {
    if (!start || closing) return;
    if (e.touches?.length) return cancel();
    const point = e.changedTouches?.[0] || e;
    const right = point.clientX - start.x;
    const dx = Math.abs(right), dy = direction * (point.clientY - start.y);
    if (start.goBack) {
      if (e.cancelable) e.preventDefault();
      start = null;
      back.settle(!blocked?.() && mobile.matches && !document.hidden &&
        canBack?.() && right >= 52 && right >= Math.abs(dy) * 1.3);
      return;
    }
    if (!start.drag) return cancel();
    if (e.cancelable) e.preventDefault();
    const { height, samples } = start;
    const near = samples.find(p => e.timeStamp - p.t <= 110 && e.timeStamp - p.t >= 8);
    const velocity = near ? (dy - near.y) / (e.timeStamp - near.t) : 0;
    const travel = attached ? Math.min(50, Math.max(32, height * .13)) : Math.min(72, Math.max(38, height * .16));
    if (!blocked?.() && dy >= dx * .88 && (dy >= travel || (dy >= 23 && velocity >= .44))) {
      start.dy = dy;
      dismiss();
    } else cancel();
  }
  panel.addEventListener('touchstart', e => {
    if (e.touches.length !== 1) return cancel();
    const point = e.touches[0];
    const target = document.elementFromPoint(point.clientX, point.clientY);
    if (target && panel.contains(target)) begin(target, point, e.timeStamp);
  }, { passive: true });
  panel.addEventListener('touchmove', e => move(e, e.touches.length === 1 && e.touches[0]), { passive: false });
  panel.addEventListener('touchend', release);
  panel.addEventListener('touchcancel', cancel);
  grip.addEventListener('pointerdown', e => {
    if (e.pointerType === 'touch' || e.button || !e.isPrimary) return;
    begin(e.target, e, e.timeStamp);
    if (start) {
      e.preventDefault();
      if (e.isTrusted) grip.setPointerCapture(e.pointerId);
    }
  });
  grip.addEventListener('pointermove', e => { if (e.pointerType !== 'touch') move(e, e); });
  grip.addEventListener('pointerup', e => { if (e.pointerType !== 'touch') release(e); });
  grip.addEventListener('lostpointercapture', e => { if (e.pointerType !== 'touch') cancel(); });
  return { open, close, resize, reset, get closing() { return closing; } };
}

const roomHeader = $('room').querySelector('.pane-header');
let headerStart;
roomHeader.addEventListener('pointerdown', e => {
  headerStart = phone.matches && e.isPrimary && e.pointerType === 'touch' && !e.target.closest('button:not(#open-drawer)') ? e : null;
  if (headerStart && e.isTrusted && !e.target.closest('#open-drawer')) roomHeader.setPointerCapture(e.pointerId);
});
roomHeader.addEventListener('pointercancel', () => { headerStart = null; });
roomHeader.addEventListener('pointerup', e => {
  if (headerStart?.pointerId !== e.pointerId) return;
  const dy = e.clientY - headerStart.clientY, dx = Math.abs(e.clientX - headerStart.clientX);
  headerStart = null;
  if (dy > 54 && dy > 2 * dx) $('body').blur();
});

void auth.init();
