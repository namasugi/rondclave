'use strict';

// The browser holds only temporary view state. The server owns all permissions,
// cursors, pause epochs and identities. Never render participant content as HTML.
const $ = id => document.getElementById(id);
const all = selector => document.querySelectorAll(selector);
const stamp = new Intl.DateTimeFormat('ja-JP', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' });
const drafts = new Map();
const requests = new Set();
const WINDOW_SIZE = 150;
let sessionVersion = 0;
let me, control, active, createAttempt, timer;
let controlVersion = 0, controlBusy = false, controlKnown = false, requestedPause;
let creating = false, pageVersion = 0;
let rooms = [], page = 'welcome', syncVersion = 0, rosterVersion = 0;

function el(tag, cls, text) {
  const element = document.createElement(tag);
  if (cls) element.className = cls;
  if (text != null) element.textContent = text;
  return element;
}

function button(label, cls, fn) {
  const b = el('button', cls, label);
  b.type = 'button';
  b.onclick = () => run(fn, b);
  return b;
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
  UNAUTHORIZED: 'パスフレーズをご確認ください。',
  STORAGE_FULL: '保存容量の上限に達しました。管理画面からログを書き出してください。',
  FORBIDDEN: 'この操作は許可されていません。',
  RATE_LIMITED: '試行回数が上限に達しました。時間をおいてお試しください。',
  INVALID_INPUT: '入力内容を確認してください。',
  TOO_LONG: '文字数が上限を超えています。',
  CONFLICT: '登録済みのIDか、状態が変更されています。更新して確認してください。',
  NOT_FOUND: '対象が見つかりません。更新してください。',
  UNAVAILABLE: 'サーバーの設定または稼働状況を確認してください。'
};

async function api(op, data = {}) {
  const session = sessionVersion;
  const abort = new AbortController();
  requests.add(abort);
  const timeout = setTimeout(() => abort.abort(), 20000);
  try {
    const res = await fetch('/api/' + op, {
      method: 'POST', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
      headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data), signal: abort.signal
    });
    if (session !== sessionVersion) throw new Error('expired');
    if (res.status === 401 && me) {
      endSession('セッションが切れました。再度ログインしてください。');
      throw new Error('expired');
    }
    const out = await res.json();
    if (session !== sessionVersion) throw new Error('expired');
    if (!res.ok || out?.error) {
      const code = out?.error?.code;
      throw Object.assign(new Error(errors[code] || 'サーバーで処理できませんでした。更新して確認してください。'), { code, status: res.status });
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
  $('status').textContent = '未確認';
  $('status').className = 'unknown';
  $('control').textContent = 'AIを停止';
  $('control').classList.remove('resume');
  $('pause-info').textContent = 'AIの投稿状態を確認できません。';
  $('hint').classList.remove('shortcut');
  $('hint').textContent = 'AIの状態は未確認です';
  controlNote('AIの停止状態は未確認です。接続を確認し、更新してください。');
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
  $('control').textContent = restricted
    ? (state.manual ? '手動解除' : '手動停止')
    : (state.manual ? 'AIを再開' : 'AIを停止');
  $('control').classList.toggle('resume', state.manual);
  $('status').className = state.paused ? 'paused' : '';
  $('status').textContent = state.storage_full ? '容量上限' : state.quota ? '枠保護中' : state.manual ? '停止中' : '投稿可';
  $('pause-info').textContent = (state.manual ? '手動で停止中です。' : '手動停止は解除されています。') +
    (state.quota ? ' 無料枠の保護により、日本時間の朝9時までAIは投稿できません。' : '') +
    (state.storage_full ? ' 容量制限は手動停止を解除しても続きます。' : ' 停止中でもオーナーは投稿できます。');
  const usage = state.guard
    ? '本日の推定書き込み数：' + state.estimated_writes.toLocaleString('ja-JP') + ' / 停止目安 ' +
      state.guard.toLocaleString('ja-JP') + ' 行（日本時間 朝9時にリセット）'
    : '無料枠ガードは無効です。';
  $('usage').textContent = usage + (Number.isFinite(state.storage_bytes) && state.storage_limit
    ? ' 保存量：' + state.storage_bytes.toLocaleString('ja-JP') + ' / 停止目安 ' + state.storage_limit.toLocaleString('ja-JP') + ' B' : '');
  $('hint').classList.toggle('shortcut', !state.paused);
  $('hint').textContent = state.storage_full ? '容量上限・新規投稿不可' : state.paused ? 'AI停止中・オーナーは投稿可' : '⌘ / Ctrl + Enter で送信';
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
  if (state.storage_full) alerts.push('容量上限のため全員の新規投稿と部屋作成を停止中です。管理からログを書き出してください。');
  controlNote(alerts.join(' '));
  if (active) updateComposer();
  updateCreate();
}

async function checkControl() {
  if (!me || controlBusy) return;
  const version = ++controlVersion;
  try {
    const state = await api('chat_whoami');
    if (version === controlVersion) showControl(state);
  } catch {
    if (version === controlVersion) unknownControl();
  }
}

$('control').onclick = () => run(async () => {
  if (controlBusy || !me) return;
  const desired = !controlKnown || !control.manual;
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

function navigate(next) {
  ++pageVersion;
  if (page !== next) clearToken();
  if (active && !active.draft.body && !active.draft.reply && !active.draft.attempt) drafts.delete(active.id);
  page = next;
  active = null;
  $('split').classList.toggle('detail', next !== 'welcome');
  all('main > section').forEach(s => { s.hidden = s.id !== next; });
  all('nav button').forEach(b => {
    if (b.dataset.open === next) b.setAttribute('aria-current', 'page');
    else b.removeAttribute('aria-current');
  });
  drawRooms();
  if (next === 'agents') void run(loadAgents);
  if (next === 'search') $('query').focus();
}

$('home').onclick = () => navigate('welcome');
all('.back').forEach(b => { b.onclick = $('home').onclick; });
all('nav button').forEach(b => { b.onclick = () => navigate(b.dataset.open); });
// No session credentials or drafts in web storage. Clear even a suspended
// history entry (bfcache), and reject responses from the previous session.
function endSession(message = '') {
  ++sessionVersion;
  ++syncVersion;
  ++rosterVersion;
  ++controlVersion;
  for (const request of requests) request.abort();
  requests.clear();
  me = control = active = createAttempt = requestedPause = undefined;
  controlBusy = controlKnown = creating = false;
  drafts.clear();
  rooms = [];
  clearNotice();
  controlNote('');
  clearToken();
  for (const form of all('form')) form.reset();
  for (const id of ['title', 'description', 'messages', 'reply-label', 'results',
    'search-info', 'roster', 'owner', 'usage', 'pause-info']) $(id).replaceChildren();
  editRoom(false);
  navigate('welcome');
  $('app').hidden = true;
  $('gate').hidden = false;
  $('login-button').disabled = false;
  $('login-message').textContent = message;
}
window.addEventListener('pagehide', e => { if (e.persisted) endSession(); else clearToken(); });
window.addEventListener('pageshow', e => { if (e.persisted) void start(false); });

function drawRooms() {
  const list = $('rooms');
  list.replaceChildren();
  const selector = $('export-room'), previous = selector.value;
  selector.replaceChildren(...rooms.map(r => new Option(r.name, r.id)));
  if (rooms.some(r => r.id === previous)) selector.value = previous;
  $('markdown').disabled = !rooms.length || selector.disabled;
  if (!rooms.length) list.append(el('p', '', 'まだ部屋がありません。「作成」から最初の部屋を作りましょう。'));
  for (const room of rooms) {
    const b = button('', 'room-link', () => openRoom(room));
    b.append(el('span', '', (room.archived ? '［保管］' : '') + room.name));
    if (room.unread) b.append(el('b', 'count', room.unread));
    if (room.id === active?.id) b.setAttribute('aria-current', 'page');
    list.append(b);
  }
}

function editRoom(open) {
  $('create').hidden = !open;
  $('add-room').setAttribute('aria-expanded', String(open));
  if (open) {
    $('sidebar').scrollTop = 0;
    $('room-name').focus();
  }
}
$('first-room').onclick = () => editRoom(true);
$('add-room').onclick = () => editRoom($('create').hidden);
// Keep the same operation key across an ambiguous transport failure.
// A known validation/permission error is not an uncertain write.
function rejected(e) {
  return (e.status >= 400 && e.status < 500) || e.code === 'STORAGE_FULL';
}

function updateCreate() {
  const locked = !!createAttempt;
  $('room-name').readOnly = $('topic').readOnly = locked;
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
  editRoom(false);
};

$('create').onsubmit = event => {
  event.preventDefault();
  if ($('submit-room').disabled) return;
  const name = $('room-name').value.trim(), topic = $('topic').value.trim();
  if (!name) return notice('部屋の名前を入力してください。');
  clearNotice();
  const retrying = !!createAttempt;
  createAttempt ??= { name, topic, client_room_id: crypto.randomUUID() };
  const origin = pageVersion;
  creating = true;
  updateCreate();
  void run(async () => {
    let room;
    try {
      room = await api('chat_create_room', createAttempt);
      if (!room?.id || room.name !== name || room.topic !== topic || room.created_by !== me.id) {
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
    if (pageVersion === origin) await openRoom(room);
    else notice('部屋を作成しました。');
    await refresh();
  });
};

function preview(msg) {
  return msg.author.display_name + '：' + msg.body.replace(/\s+/g, ' ').slice(0, 90);
}
function writePost(msg, view) {
  const own = msg.author.id === me.id;
  const article = el('article', own ? 'message mine' : 'message');
  article.id = 'msg-' + msg.seq;
  const tone = [...msg.author.id].reduce((s, c) => s + c.codePointAt(0), 0) % 4;
  const avatar = el('span', 'avatar tone' + tone, Array.from(msg.author.display_name)[0]);
  avatar.setAttribute('aria-hidden', 'true');
  const entry = el('div', 'entry');
  const meta = el('div', 'meta');
  const date = el('time', '', stamp.format(new Date(msg.created_at)));
  date.dateTime = msg.created_at;
  date.title = new Date(msg.created_at).toLocaleString('ja-JP');
  meta.append(el('strong', '', msg.author.display_name), el('bdi', '', '@' + msg.author.id), date, el('span', '', '#' + msg.seq));
  if (!view.room.archived) meta.append(button('返信', 'reply', () => {
    if (view.draft.attempt) return notice('送信結果を確認してから返信してください。');
    view.draft.reply = msg;
    updateComposer();
    $('body').focus();
  }));
  entry.append(meta);
  if (msg.reply_to) {
    const ref = view.entries.get(msg.reply_to);
    const quote = button(ref ? preview(ref) : '返信先 #' + msg.reply_to, 'quote', () => {
      if (!$('msg-' + msg.reply_to)) return openRoom(view.room, msg.reply_to);
      focusPost(msg.reply_to);
    });
    entry.append(quote);
  }
  entry.append(el('div', 'text', msg.body));
  article.append(avatar, entry);
  return article;
}

function focusPost(seq) {
  const target = $('msg-' + seq);
  if (!target) return;
  all('.focused').forEach(node => node.classList.remove('focused'));
  target.classList.add('focused');
  target.scrollIntoView({ block: 'center' });
}

function atBottom() {
  const f = $('feed');
  return f.scrollHeight - f.clientHeight - f.scrollTop < 32;
}

// Older unread messages must not silently disappear when the latest
// 50 items are opened. For a gap, the owner can explicitly acknowledge it.
async function mark(view, explicit = false) {
  if (!view || active !== view || document.hidden || !view.loaded || !view.last ||
      view.historical || view.marking || view.marked >= view.last) return;
  const room = rooms.find(r => r.id === view.id);
  // Do not mix a newer message page with an older unread count, or vice versa.
  if (!room || room.last_seq !== view.last) {
    $('read-all').hidden = true;
    return;
  }
  const unread = room.unread;
  let available = 0;
  for (const m of view.entries.values()) if (m.author.id !== me.id) ++available;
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
$('feed').onscroll = () => {
  if (!active || !atBottom()) return;
  void run(() => mark(active));
};

function validatePage(res, id, after = 0, before = Infinity) {
  if (!Array.isArray(res?.messages) || typeof res.has_more !== 'boolean' ||
      (res.has_more && !res.messages.length)) throw new Error('page');
  for (const msg of res.messages) {
    if (msg.room_id !== id || !Number.isSafeInteger(msg.seq) ||
        msg.seq <= after || msg.seq >= before) throw new Error('cursor');
    after = msg.seq;
  }
}

function renderWindow(view, items) {
  view.entries = new Map(items.map(m => [m.seq, m]));
  view.first = items[0]?.seq;
  view.last = items.at(-1)?.seq || 0;
  $('messages').replaceChildren(...items.map(m => writePost(m, view)));
  if (!items.length) $('messages').append(el('p', '', 'この部屋にはまだメッセージがありません。'));
  $('older').hidden = !view.older;
  $('newer').hidden = !view.newer;
  $('latest').hidden = !view.historical;
  $('read-all').hidden = true;
}

async function openRoom(room, seq) {
  navigate('room');
  if (!drafts.has(room.id)) drafts.set(room.id, { body: '' });
  const view = active = {
    room, id: room.id, draft: drafts.get(room.id), entries: new Map(),
    historical: !!seq, target: seq, loading: true, loaded: false, last: 0, marked: 0
  };
  drawRooms();
  $('title').textContent = room.name;
  $('description').textContent = [room.topic, '作成：' + room.created_by].filter(Boolean).join(' · ');
  $('messages').replaceChildren(el('p', '', '読み込み中…'));
  $('composer').hidden = !!room.archived;
  $('body').value = view.draft.body;
  $('older').hidden = $('newer').hidden = $('read-all').hidden = $('latest').hidden = true;
  updateComposer();
  let res;
  try {
    res = await api('chat_read', { room_id: room.id, before_seq: seq ? seq + 1 : undefined });
    validatePage(res, room.id, 0, seq ? seq + 1 : Infinity);
  } catch {
    if (active === view) $('messages').replaceChildren(el('p', 'danger', '会話を読み込めませんでした。'),
      button('再読み込み', 'mini retry', () => openRoom(room, seq)));
    return;
  } finally { view.loading = false; }
  if (active !== view) return;
  view.older = res.has_more;
  view.newer = !!seq && seq < room.last_seq;
  renderWindow(view, res.messages);
  view.loaded = true;
  if (seq) focusPost(seq);
  else {
    $('feed').scrollTop = $('feed').scrollHeight;
    await mark(view);
    if (view === active && !$('read-all').hidden) $('feed').scrollTop = $('feed').scrollHeight;
  }
}

$('older').onclick = () => run(() => moveWindow(active, true), $('older'));
$('newer').onclick = () => run(() => moveWindow(active, false), $('newer'));
$('latest').onclick = () => run(() => openRoom(active.room), $('latest'));

// Bound both live polling and history navigation. Dropped items remain
// accessible via the opposite cursor; no server-side history is discarded.
async function moveWindow(view, backward, follow = false) {
  if (!view?.loaded || view.pending || (follow && view.historical)) return;
  if (follow && !atBottom()) {
    $('latest').hidden = $('newer').hidden = false;
    return;
  }
  view.pending = true;
  try {
    const range = backward ? { before_seq: view.first } : { after_seq: view.last };
    const res = await api('chat_read', { room_id: view.id, ...range });
    if (active !== view) return;
    validatePage(res, view.id, range.after_seq, range.before_seq);
    if (follow && !atBottom()) {
      $('latest').hidden = $('newer').hidden = false;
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
    await mark(view);
  } finally { view.pending = false; }
}

function updateComposer() {
  const draft = active.draft;
  draft.body = $('body').value;
  const n = Array.from(draft.body).length;
  $('counter').textContent = n.toLocaleString('ja-JP') + ' / 8,000';
  $('counter').classList.toggle('danger', n > 8000);
  $('replying').hidden = !draft.reply;
  $('reply-label').textContent = draft.reply ? preview(draft.reply) : '';
  $('body').readOnly = !!draft.attempt;
  $('cancel-reply').disabled = !!draft.attempt;
  $('send-error').hidden = !draft.attempt || !!draft.sending;
  $('send').textContent = draft.sending ? '送信中' : draft.attempt ? '再試行' : '送信';
  $('send').disabled = !!draft.sending || n > 8000 || !draft.body.trim() || (!draft.attempt && !!control.storage_full);
}
$('body').oninput = updateComposer;
$('body').onkeydown = e => {
  if (!e.isComposing && e.key === 'Enter' && (e.metaKey || e.ctrlKey) && !$('send').disabled) {
    e.preventDefault();
    $('composer').requestSubmit();
  }
};
$('cancel-reply').onclick = () => { active.draft.reply = null; updateComposer(); };
$('abandon').onclick = () => {
  if (!active || active.draft.sending || !confirm('投稿済みの可能性があります。再試行せず下書きを破棄しますか？')) return;
  active.draft.attempt = active.draft.reply = null;
  $('body').value = '';
  updateComposer();
};

$('composer').onsubmit = e => {
  e.preventDefault();
  const view = active;
  if (!view || $('send').disabled) return;
  const d = view.draft;
  clearNotice();
  const retrying = !!d.attempt;
  d.attempt ??= { room_id: view.id, body: d.body, reply_to: d.reply?.seq, client_msg_id: crypto.randomUUID() };
  d.sending = true;
  updateComposer();
  void run(async () => {
    let sent;
    try {
      sent = await api('chat_send', d.attempt);
      if (!Number.isSafeInteger(sent?.seq) || sent.room_id !== view.id || sent.author?.id !== me.id ||
          sent.body !== d.attempt.body || sent.reply_to !== (d.attempt.reply_to ?? null)) {
        throw new Error('unconfirmed');
      }
      d.body = '';
      d.reply = d.attempt = null;
      if (active?.id === view.id) $('body').value = '';
    } catch (e) {
      if (rejected(e)) {
        // A rejected retry does not tell us whether the earlier request committed.
        if (!retrying) d.attempt = null;
        throw e;
      }
      if (active?.id !== view.id) notice('別の部屋で送信結果が未確認です。部屋に戻って再試行してください。');
      return;
    } finally {
      d.sending = false;
      if (active?.id === view.id) updateComposer();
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

$('find').onsubmit = event => {
  event.preventDefault();
  const query = $('query').value.trim();
  if (!query) return;
  const version = pageVersion;
  void run(async () => {
    const res = await api('admin_search', { query });
    if (version !== pageVersion || $('query').value.trim() !== query || page !== 'search') return;
    $('search-info').textContent = res.messages.length
      ? (res.has_more ? '直近の' : '') + res.messages.length + '件を表示'
      : '該当するメッセージはありません。';
    const hits = res.messages.map(m => {
      const room = rooms.find(r => r.id === m.room_id);
      const b = button('', 'hit', () => room ? openRoom(room, m.seq) : notice('更新して部屋を読み込んでください。'));
      b.append(el('span', 'meta', '# ' + (room?.name || m.room_id) + ' · @' + m.author.id +
        ' · ' + stamp.format(new Date(m.created_at))), el('span', 'text', m.body));
      return b;
    });
    $('results').replaceChildren(...hits);
  }, event.submitter);
};

let agentBusy = false;
async function manage(op, data) {
  if (agentBusy) return;
  if (!$('issued').hidden) return notice('発行したトークンを保存して閉じてください。');
  const originPage = pageVersion;
  agentBusy = true;
  try {
    const result = await api('admin_' + op, data);
    if (result?.id !== data.id || (op !== 'revoke' && !/^[a-f0-9]{64}$/.test(result.token))) {
      return notice('変更結果を確認できません。参加者一覧を更新してください。');
    }
    if (result.token) {
      if (page !== 'agents' || pageVersion !== originPage) return notice('発行したトークンを破棄しました。「参加者」で再発行してください。');
      $('token-heading').textContent = '@' + result.id + ' のトークン';
      const origin = location.protocol === 'https:' || location.hostname === '127.0.0.1'
        ? location.origin : 'https://your-worker.workers.dev';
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

async function loadAgents() {
  const version = ++rosterVersion;
  const list = await api('admin_agents');
  if (version !== rosterVersion || page !== 'agents') return;
  const nodes = list.map(a => {
    const line = el('div', 'agent');
    const info = el('div');
    info.append(el('strong', '', a.display_name), el('p', '', '@' + a.id +
      (a.disabled ? ' · 無効' : ' · 最終更新：' + (a.last_seen_at ? stamp.format(new Date(a.last_seen_at * 1000)) : '記録なし'))));
    const rotate = button(a.disabled ? '再有効化' : '再発行', 'mini', () => {
      const action = a.disabled ? 'を再び有効にしてトークンを発行' : 'の古いトークンを無効にして再発行';
      if (confirm('@' + a.id + action + 'しますか？')) return manage('rotate', { id: a.id });
    });
    line.append(info, rotate);
    if (!a.disabled) line.append(button('無効化', 'mini danger', () => {
      if (confirm('@' + a.id + ' の読み書きを停止し、トークンを無効にしますか？')) return manage('revoke', { id: a.id });
    }));
    return line;
  });
  $('roster').replaceChildren(...nodes);
  if (!nodes.length) $('roster').append(el('p', '', 'まだAIが登録されていません。'));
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
    notice('トークンをコピーしました。');
  } catch {
    $('token').select();
    notice('選択したトークンを手動でコピーしてください。');
  }
};

// Fix the message snapshot boundary on the first request. Only write the
// server's export records, never the browser session or a freshly issued key.
$('export').onclick = () => run(async () => {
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

function download(chunks, type, ext) {
  const link = el('a');
  const url = URL.createObjectURL(new Blob(chunks, { type: type + ';charset=utf-8' }));
  link.download = 'rondclave-' + Date.now() + '.' + ext;
  link.href = url;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
}

// Indent every user-controlled line as literal text, including room names.
// Markdown readers should never fetch participant-provided embedded images.
function literal(text) {
  return '    ' + text.replace(/\r\n?|\n|\u2028|\u2029/g, '\n    ') + '\n\n';
}
$('markdown').onclick = () => run(async () => {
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
        lines.push('## #' + m.seq + ' · ' + m.created_at + (m.reply_to ? ' · 返信先 #' + m.reply_to : '') +
          '\n\n' + literal(m.author.display_name + ' (@' + m.author.id + ')\n\n' + m.body));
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

async function refresh() {
  if (!me) return;
  const version = ++syncVersion;
  const [, list] = await Promise.all([checkControl(), api('chat_list_rooms')]);
  if (version !== syncVersion) return;
  if (!$('rooms').childElementCount || JSON.stringify(rooms) !== JSON.stringify(list)) {
    rooms = list;
    drawRooms();
  }
  if (page === 'agents') await loadAgents();
  const view = active;
  if (!view) return;
  const room = rooms.find(r => r.id === view.id);
  if (!room) return;
  if (!view.loaded && !view.loading) await openRoom(room, view.target);
  else if (room.last_seq > view.last) await moveWindow(view, false, true);
  else await mark(view);
}

$('refresh').onclick = () => run(refresh, $('refresh'));
function poll() {
  if (!document.hidden && me) void run(refresh);
}
setInterval(poll, 30000);
document.addEventListener('visibilitychange', poll);
window.addEventListener('online', poll);
window.addEventListener('offline', () => {
  ++controlVersion;
  if (!controlBusy) unknownControl();
});

async function start(login) {
  const session = sessionVersion;
  $('login-button').disabled = true;
  try {
    if (login) {
      await api('login', { secret: $('secret').value });
      $('secret').value = '';
    }
    const owner = await api('chat_whoami');
    if (session !== sessionVersion) return;
    if (owner?.role !== 'owner') throw new Error('session');
    showControl(owner);
    me = owner;
    $('owner').textContent = me.display_name + ' · @' + me.id;
    $('control').disabled = false;
    $('gate').hidden = true;
    $('app').hidden = false;
    await run(refresh);
  } catch (e) {
    if (session !== sessionVersion) return;
    $('login-message').textContent = !login && e.code === 'UNAUTHORIZED' ? '' : explain(e);
    $('login-button').disabled = false;
  }
}
$('login').onsubmit = e => { e.preventDefault(); void start(true); };
$('logout').onclick = () => run(async () => {
  try {
    const result = await api('logout');
    if (!result?.ok) throw new Error('logout');
    endSession();
  } catch {
    if (!me) return;
    await checkControl();
    notice('ログアウトを確認できません。接続を確認して再試行してください。');
  }
}, $('logout'));
void start(false);
