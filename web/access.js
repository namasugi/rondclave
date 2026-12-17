'use strict';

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

  // Older WebKit versions lack the WebAuthn JSON helpers. Convert only
  // the binary fields in the RP's creation/request options and response.
  function encode(buffer) {
    const bytes = new Uint8Array(buffer);
    let binary = '';
    for (let i = 0; i < bytes.length; i += 8192) {
      binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
    }
    return btoa(binary).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '');
  }
  function decode(value) {
    if (typeof value !== 'string' || !/^[A-Za-z0-9_-]+$/.test(value) || value.length > 8192) throw new Error('encoding');
    const bytes = Uint8Array.from(atob(value.replaceAll('-', '+').replaceAll('_', '/')), c => c.charCodeAt(0));
    if (encode(bytes) !== value) throw new Error('encoding');
    return bytes;
  }

  function optionsFromJSON(options, login) {
    if (login && PublicKeyCredential.parseRequestOptionsFromJSON)
      return PublicKeyCredential.parseRequestOptionsFromJSON(options);
    if (!login && PublicKeyCredential.parseCreationOptionsFromJSON)
      return PublicKeyCredential.parseCreationOptionsFromJSON(options);
    const result = { ...options, challenge: decode(options.challenge) };
    if (!login) result.user = { ...options.user, id: decode(options.user.id) };
    for (const key of ['allowCredentials', 'excludeCredentials']) {
      if (options[key]) result[key] = options[key].map(c => ({ ...c, id: decode(c.id) }));
    }
    return result;
  }
  function credentialJSON(key, login) {
    if (key.toJSON) return key.toJSON();
    const r = key.response;
    const response = { clientDataJSON: encode(r.clientDataJSON) };
    if (login) {
      response.authenticatorData = encode(r.authenticatorData);
      response.signature = encode(r.signature);
      response.userHandle = r.userHandle ? encode(r.userHandle) : null;
    } else {
      response.attestationObject = encode(r.attestationObject);
      if (r.getTransports) response.transports = r.getTransports();
    }
    return {
      id: key.id, rawId: encode(key.rawId), type: key.type, response,
      clientExtensionResults: key.getClientExtensionResults(),
      authenticatorAttachment: key.authenticatorAttachment
    };
  }

  function failure(error, mode, finishing) {
    if (error.name === 'NotAllowedError' || (error.name === 'AbortError' && !finishing))
      return 'パスキーの確認が完了しませんでした。もう一度お試しください。';
    if (error.name === 'InvalidStateError')
      return 'このパスキーは登録済みです。別の保存先を選んでください。';
    if (error.name === 'SecurityError' || error.name === 'NotSupportedError')
      return 'このアドレスまたは端末ではパスキーを利用できません。設定したURLで開いてください。';
    if (error.code === 'REAUTH_REQUIRED' || error.code === 'RATE_LIMITED') return error.message;
    if (finishing && !error.status)
      return '登録・認証の結果を確認できません。接続を確認し、ログインし直してください。';
    if (error.status && error.status < 500) {
      switch (mode) {
        case 'setup': return '登録リンクを確認できません。期限切れの場合は再発行してください。';
        case 'invite': return method === 'sso'
          ? '参加申請を確認できません。表示名を確認し、期限切れの場合は招待リンクからやり直してください。'
          : '招待を確認できません。表示名やリンクの期限を確認してください。';
        case 'recover': return '復旧できませんでした。最新の復旧コードを確認してください。';
        case 'confirm_add': return 'このアカウントのパスキーで本人確認してください。';
        case 'add': return '追加できませんでした。もう一度お試しください。';
        case 'login': return 'ログインできませんでした。パスキーと参加の承認状況を確認してください。';
      }
    }
    return '認証の準備ができません。接続を確認してからもう一度お試しください。';
  }

  function providerOrigin(value) {
    const origin = new URL(value);
    const local = location.hostname === 'localhost' && origin.protocol === 'http:' &&
      !!origin.port && ['localhost', '127.0.0.1', '[::1]'].includes(origin.hostname);
    return value === origin.origin && (origin.protocol === 'https:' || local);
  }

  return function bind({ $, request, start, invalidate, loadKeys, icon }) {
    let action, codeOnly = false, addPrepared, confirmAddition = false;
    const add = $('passkey-add'), addLabel = add.querySelector('span'), addStatus = $('key-status');
    function resetAddition() {
      addPrepared = undefined;
      confirmAddition = false;
      addLabel.textContent = 'パスキーを追加';
    }
    function requestConfirmation() {
      addPrepared = undefined;
      confirmAddition = true;
      addLabel.textContent = 'パスキーで本人確認';
      addStatus.textContent = '追加する前に、登録済みのパスキーで本人確認が必要です。';
    }
    function prepareAddition(result, verified) {
      if (!result?.options || typeof result.ticket !== 'string' || !result.ticket) throw new Error('begin');
      addPrepared = {
        ticket: result.ticket, publicKey: optionsFromJSON(result.options, false),
        until: performance.now() + 120000, verified
      };
      addLabel.textContent = '登録を続ける';
      addStatus.textContent = verified ? '本人確認ができました。新しいパスキーの保存先を選んでください。' :
        '準備ができました。「登録を続ける」から保存先を選んでください。';
    }
    const channel = typeof BroadcastChannel === 'function' ? new BroadcastChannel('rondclave-session') : null;
    if (channel) channel.onmessage = invalidate;
    function changed() { channel?.postMessage('changed'); }

    function show(screen, message = '') {
      for (const pane of $('login').querySelectorAll('[id^="entry-"]')) pane.hidden = pane.id !== 'entry-' + screen;
      $('back-login').hidden = screen === 'login' || screen === 'saved';
      $('back-login').textContent = screen === 'providers' ? '本人確認の方法に戻る' :
        screen === 'invite' && canReselect() ? '本人確認の方法を選び直す' : 'ログインに戻る';
      $('login-message').textContent = message;
      $('gate').scrollTop = 0;
    }
    function busy(state) {
      for (const b of $('login').querySelectorAll('button, input')) b.disabled = state;
      add.disabled = state;
      add.setAttribute('aria-busy', String(state));
      $('login').setAttribute('aria-busy', String(state));
    }
    function clear(message = '') {
      action?.abort();
      action = null;
      resetAddition();
      entry = null;
      method = token = '';
      ssoFailed = false;
      $('sso-providers').replaceChildren();
      $('sso-choice').hidden = $('retry-methods').hidden = true;
      $('method-status').textContent = '';
      $('verification-number').textContent = $('key-status').textContent = '';
      $('recovery-code').value = $('recovery-input').value = $('join-name').value = '';
      $('copy-recovery').textContent = 'コードをコピー';
      $('key-list').replaceChildren();
      busy(false);
      show('login', message);
    }

    function canReselect() {
      return method === 'code' && !codeOnly;
    }
    function join(selected) {
      method = selected;
      $('join-hint').textContent = method === 'sso'
        ? '参加後のログインには、このパスキーを使います。'
        : 'パスキーを登録すると、本人確認用の番号が表示されます。';
      show('invite');
    }

    // The hub checks the invitation before disclosing configured providers.
    // Discovery sends no account hints and never starts an external redirect.
    async function methods() {
      show('method');
      $('retry-methods').hidden = true;
      $('method-status').textContent = '確認方法を読み込み中…';
      try {
        const { providers } = await request('sso/providers', { token });
        if (entry !== 'invite' || !token) return;
        if (!Array.isArray(providers) || providers.length > 8) throw new Error('providers');
        const buttons = providers.map(provider => {
          if (typeof provider.id !== 'string' || !/^[a-z][a-z0-9_-]{0,31}$/.test(provider.id) ||
              typeof provider.label !== 'string' || !provider.label.trim() || !providerOrigin(provider.authorization_origin))
            throw new Error('provider');
          const label = provider.label.trim();
          const duplicate = providers.some(p => p !== provider && p.label.trim() === label);
          const button = document.createElement('button');
          button.type = 'button';
          button.className = 'sso-provider';
          button.dataset.provider = provider.id;
          button.setAttribute('aria-describedby', 'sso-hint');
          button.append(label + (duplicate ? ' (' + provider.id + ')' : ''), icon('visit-icon'));
          button.onclick = () => beginSSO(provider);
          return button;
        });
        $('method-status').textContent = '';
        $('sso-providers').replaceChildren(...buttons);
        codeOnly = $('sso-choice').hidden = !buttons.length;
        if (codeOnly && !method) join('code');
      } catch (error) {
        if (entry !== 'invite' || !token) return;
        if (error.status === 401) return clear('この招待リンクは使えません。申請状況や有効期限を確認してください。');
        if (error.status === 403) return clear('この画面からは参加申請できません。ログイン中の場合は、ログアウト後に招待リンクを開いてください。');
        $('method-status').textContent = '連携先を読み込めませんでした。';
        $('retry-methods').hidden = false;
      }
      if (method === 'code' && !canReselect()) $('back-login').textContent = 'ログインに戻る';
    }

    async function beginSSO(provider) {
      if (action || entry !== 'invite' || method || !token || $('entry-providers').hidden) return;
      const current = action = new AbortController();
      busy(true);
      $('login-message').textContent = '';
      try {
        const result = await request('sso/start', { token, provider: provider.id });
        if (current.signal.aborted) return;
        const url = new URL(result.url);
        if (url.origin !== provider.authorization_origin || !['https:', 'http:'].includes(url.protocol) ||
            url.username || url.password || url.hash)
          throw new Error('redirect');
        location.replace(url.href);
      } catch (error) {
        if (action !== current) return;
        action = null;
        busy(false);
        $('login-message').textContent = error.code === 'RATE_LIMITED' ? error.message :
          '連携先での本人確認を開始できません。招待リンクの期限と接続を確認してください。';
      }
    }

    async function authenticate(mode) {
      if (action) return;
      const inSettings = mode === 'add' || mode === 'confirm_add';
      const status = inSettings ? addStatus : $('login-message');
      if (!isSecureContext || !window.PublicKeyCredential || !navigator.credentials) {
        status.textContent = 'パスキーに対応したブラウザで、HTTPS または localhost のURLを開いてください。';
        return;
      }
      const args = { mode };
      if (mode === 'invite' || mode === 'setup') args.token = token;
      if (mode === 'invite') {
        if (entry !== 'invite' || !token || !method) return;
        args.method = method;
        args.display_name = $('join-name').value.trim();
        if (!args.display_name) { status.textContent = '表示名を入力してください。'; return; }
      }
      if (mode === 'recover') args.token = $('recovery-input').value.trim();
      const login = mode === 'login' || mode === 'confirm_add';
      const prepared = mode === 'add' ? addPrepared : undefined;
      if (prepared && prepared.until <= performance.now()) {
        if (prepared.verified) requestConfirmation();
        else {
          resetAddition();
          status.textContent = '登録の準備が期限切れです。もう一度お試しください。';
        }
        return;
      }
      const current = action = new AbortController();
      const signal = current.signal;
      let finishing = false;
      busy(true);
      status.textContent = inSettings ? '準備中…' : '';
      try {
        let ticket, publicKey;
        if (prepared) {
          // Invoke create synchronously in the trusted click. A native prompt
          // may need a fresh gesture after asynchronous account verification.
          ({ ticket, publicKey } = prepared);
        } else {
          const begin = await request('begin', args, mode);
          if (signal.aborted) return;
          if (!begin?.options || typeof begin.ticket !== 'string' || !begin.ticket) throw new Error('begin');
          if (mode === 'add' && navigator.userActivation?.isActive === false) {
            prepareAddition(begin, false);
            return;
          }
          ticket = begin.ticket;
          publicKey = optionsFromJSON(begin.options, login);
        }
        if (inSettings) status.textContent = mode === 'confirm_add'
          ? '端末で本人確認を続けてください。' : '端末でパスキーの登録を続けてください。';
        const key = await (login ? navigator.credentials.get({ publicKey, signal }) :
          navigator.credentials.create({ publicKey, signal }));
        if (signal.aborted) return;
        if (!key || key.type !== 'public-key') throw new Error('credential');
        const response = credentialJSON(key, login);
        finishing = true;
        if (mode === 'add') resetAddition();
        if (inSettings) status.textContent = mode === 'confirm_add' ? '本人確認中…' : 'パスキーを保存中…';
        const result = await request('finish', { ticket, response }, mode);
        if (signal.aborted) return;
        if (mode === 'confirm_add') {
          if (result?.status !== 'add_ready') throw new Error('unconfirmed');
          prepareAddition(result, true);
          return;
        }
        if (mode === 'invite') {
          const code = method === 'code';
          if (result?.status !== 'pending' || result.method !== method || (code &&
              (typeof result.confirmation !== 'string' || !/^\d{6}$/.test(result.confirmation))))
            throw new Error('pending');
          token = method = $('join-name').value = '';
          $('pending-hint').textContent = code ? 'この番号をオーナーだけに伝えてください。' :
            '参加申請を送りました。承認されたら、作成したパスキーでログインしてください。';
          $('verification-number').textContent = code ? result.confirmation : '';
          $('verification-number').hidden = !code;
          show('pending');
          return;
        }
        if (result?.status !== 'signed_in') throw new Error('unconfirmed');
        if (mode === 'add') {
          status.textContent = 'パスキーを追加しました。';
          await loadKeys();
          return;
        }
        changed();
        if (mode === 'setup' || mode === 'recover') {
          token = $('recovery-input').value = '';
          if (typeof result.recovery_code !== 'string' || !/^[a-f0-9]{64}$/.test(result.recovery_code)) throw new Error('missing recovery');
          $('recovery-code').value = result.recovery_code;
          show('saved');
          return;
        }
        clear();
        await start();
      } catch (error) {
        if (signal.aborted) return;
        if (mode === 'add' && error.code === 'REAUTH_REQUIRED') requestConfirmation();
        else if (mode === 'add' && prepared?.verified && finishing && error.status === 401) requestConfirmation();
        else status.textContent = failure(error, mode, finishing);
      } finally {
        if (action === current) {
          action = null;
          busy(false);
        }
      }
    }

    $('passkey-login').onclick = $('pending-login').onclick = () => authenticate('login');
    add.onclick = () => authenticate(addPrepared || !confirmAddition ? 'add' : 'confirm_add');
    $('passkey-setup').onclick = () => authenticate('setup');
    $('entry-invite').onsubmit = event => { event.preventDefault(); void authenticate('invite'); };
    $('entry-recover').onsubmit = event => { event.preventDefault(); void authenticate('recover'); };
    $('use-recovery').onclick = () => { show('recover'); $('recovery-input').focus(); };
    $('choose-code').onclick = () => { join('code'); $('join-name').focus(); };
    $('choose-connected').onclick = () => {
      show('providers');
      $('entry-providers').querySelector('h1').focus();
    };
    $('retry-methods').onclick = methods;
    $('back-login').onclick = () => {
      if (!$('entry-providers').hidden) {
        show('method');
        $('choose-connected').focus();
        return;
      }
      if (!$('entry-invite').hidden && canReselect()) {
        method = '';
        $('join-name').value = '';
        show('method');
        $('choose-code').focus();
        return;
      }
      clear();
      $('passkey-login').focus();
    };
    $('copy-recovery').onclick = async () => {
      try {
        await navigator.clipboard.writeText($('recovery-code').value);
        $('copy-recovery').textContent = 'コピーしました';
      } catch {
        $('recovery-code').select();
        $('login-message').textContent = '選択したコードを手動でコピーしてください。';
      }
    };
    $('recovery-saved').onclick = () => { clear(); void start(); };
    function init() {
      if (!entry) return start();
      if (ssoFailed) return clear('本人確認が完了しませんでした。招待リンクをもう一度開くと、確認方法を選び直せます。');
      if (!token) return clear('リンクが不完全です。届いたURLをそのまま開いてください。');
      if (entry === 'invite') return method === 'sso' ? join(method) : methods();
      show(entry);
    }
    return { init, clear, changed };
  };
})();
