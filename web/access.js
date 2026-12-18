'use strict';

// Retain an opaque device-notification ticket in memory during sign-in.
// The normal boot scrub below still erases every URL fragment immediately.
const takePushLaunch = (() => {
  let ticket = location.pathname === '/ui' ? /^#push=([a-f0-9]{64})$/.exec(location.hash)?.[1] : undefined;
  return () => { const value = ticket; ticket = undefined; return value; };
})();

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

  function failure(error, mode, finishing, linked) {
    if (error.name === 'NotAllowedError' || (error.name === 'AbortError' && !finishing))
      return t("auth.notAllowed");
    if (error.name === 'InvalidStateError')
      return t("auth.passkeyRegistered");
    if (error.name === 'SecurityError' || error.name === 'NotSupportedError')
      return t("auth.passkeyUnsupportedOrigin");
    if (error.code === 'REAUTH_REQUIRED' || error.code === 'RATE_LIMITED') return explain(error);
    if (finishing && !error.status)
      return t("auth.resultUnconfirmed");
    if (error.status && error.status < 500) {
      switch (mode) {
        case 'setup': return t(error.code === 'INVALID_INPUT' ? "profile.invalid" : "auth.setupInvalid");
        case 'invite': return linked
          ? t("auth.joinFailedLinked")
          : t("auth.inviteInvalidName");
        case 'recover': return t("auth.recoveryFailed");
        case 'confirm_add': return t("auth.verifyExisting");
        case 'add': return t("auth.addFailed");
        case 'login': return t("auth.signInFailed");
      }
    }
    return t("auth.prepareFailed");
  }

  function providerOrigin(value) {
    const origin = new URL(value);
    const local = location.hostname === 'localhost' && origin.protocol === 'http:' &&
      !!origin.port && ['localhost', '127.0.0.1', '[::1]'].includes(origin.hostname);
    return value === origin.origin && (origin.protocol === 'https:' || local);
  }

  return function bind({ $, request, start, invalidate, loadKeys, icon, explain, labels, locale }) {
    let action, codeOnly = false, addPrepared, confirmAddition = false;
    const add = $('passkey-add');
    function resetAddition() {
      addPrepared = undefined;
      confirmAddition = false;
      labels.passkey("security.addPasskey");
    }
    function requestConfirmation() {
      addPrepared = undefined;
      confirmAddition = true;
      labels.passkey("security.confirmIdentity");
      labels.passkeyStatus(() => t("security.confirmBeforeAdd"));
    }
    function prepareAddition(result, verified) {
      if (!result?.options || typeof result.ticket !== 'string' || !result.ticket) throw new Error('begin');
      addPrepared = {
        ticket: result.ticket, publicKey: optionsFromJSON(result.options, false),
        until: performance.now() + 120000, verified
      };
      labels.passkey("security.continueEnrollment");
      labels.passkeyStatus(() => t(verified ? "security.readyVerified" : "security.ready"));
    }
    const channel = typeof BroadcastChannel === 'function' ? new BroadcastChannel('rondclave-session') : null;
    if (channel) channel.onmessage = invalidate;
    function changed() { channel?.postMessage('changed'); }

    function show(screen, message) {
      for (const pane of $('login').querySelectorAll('[id^="entry-"]')) pane.hidden = pane.id !== 'entry-' + screen;
      $('back-login').hidden = screen === 'login' || screen === 'saved';
      labels.back(screen === 'providers' ? "auth.backToMethod" :
        screen === 'invite' && canReselect() ? "auth.chooseMethodAgain" : "auth.backToSignIn");
      labels.message(message);
      $('gate').scrollTop = 0;
    }
    function busy(state) {
      for (const b of $('login').querySelectorAll('button, input')) b.disabled = state;
      add.disabled = state;
      add.setAttribute('aria-busy', String(state));
      $('login').setAttribute('aria-busy', String(state));
    }
    function clear(message) {
      action?.abort();
      action = null;
      resetAddition();
      entry = null;
      method = token = '';
      ssoFailed = false;
      $('sso-providers').replaceChildren();
      $('sso-choice').hidden = $('retry-methods').hidden = true;
      labels.methodStatus();
      labels.joinHint();
      labels.pendingHint();
      $('verification-number').textContent = '';
      labels.passkeyStatus();
      $('recovery-code').value = $('recovery-input').value = $('join-name').value = $('setup-name').value = '';
      labels.copy("auth.copyRecoveryCode");
      $('key-list').replaceChildren();
      busy(false);
      show('login', message);
    }

    function canReselect() {
      return method === 'code' && !codeOnly;
    }
    function join(selected) {
      method = selected;
      labels.joinHint(method === 'sso' ? "auth.joinPasskeyHint" : "auth.joinCodeHint");
      show('invite');
    }

    // The hub checks the invitation before disclosing configured providers.
    // Discovery sends no account hints and never starts an external redirect.
    async function methods() {
      show('method');
      $('retry-methods').hidden = true;
      labels.methodStatus("auth.loadingMethods");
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
        labels.methodStatus();
        $('sso-providers').replaceChildren(...buttons);
        codeOnly = $('sso-choice').hidden = !buttons.length;
        if (codeOnly && !method) join('code');
      } catch (error) {
        if (entry !== 'invite' || !token) return;
        if (error.status === 401) return clear(() => t("auth.inviteUnavailable"));
        if (error.status === 403) return clear(() => t("auth.joinForbidden"));
        labels.methodStatus("auth.providerLoadFailed");
        $('retry-methods').hidden = false;
      }
      if (method === 'code' && !canReselect()) labels.back("auth.backToSignIn");
    }

    async function beginSSO(provider) {
      if (action || entry !== 'invite' || method || !token || $('entry-providers').hidden) return;
      const current = action = new AbortController();
      busy(true);
      labels.message();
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
        labels.message(() => error.code === 'RATE_LIMITED' ? explain(error) : t("auth.providerStartFailed"));
      }
    }

    async function authenticate(mode) {
      if (action) return;
      const inSettings = mode === 'add' || mode === 'confirm_add';
      const status = read => {
        if (inSettings) labels.passkeyStatus(read);
        else labels.message(read);
      };
      if (!isSecureContext || !window.PublicKeyCredential || !navigator.credentials) {
        status(() => t("auth.passkeyRequirements"));
        return;
      }
      const args = { mode };
      if (mode === 'invite' || mode === 'setup') args.token = token;
      if (mode === 'setup') {
        if (entry !== 'setup' || !token) return;
        const field = $('setup-name'), name = field.value.trim();
        let error;
        if (!name || /^[\s\u200b-\u200f\u2060\ufeff]+$/u.test(name)) error = "auth.displayNameRequired";
        else if ([...field.value].length > 80) error = "profile.displayNameTooLong";
        else if (/[\p{Cc}\u2028-\u202e\u2066-\u2069]/u.test(field.value)) error = "profile.invalid";
        if (error) {
          status(() => t(error));
          field.focus();
          return;
        }
        args.display_name = name;
        args.locale = locale();
      }
      if (mode === 'invite') {
        if (entry !== 'invite' || !token || !method) return;
        args.method = method;
        args.display_name = $('join-name').value.trim();
        if (!args.display_name) { status(() => t("auth.displayNameRequired")); return; }
      }
      if (mode === 'recover') args.token = $('recovery-input').value.trim();
      const login = mode === 'login' || mode === 'confirm_add';
      const prepared = mode === 'add' ? addPrepared : undefined;
      if (prepared && prepared.until <= performance.now()) {
        if (prepared.verified) requestConfirmation();
        else {
          resetAddition();
          status(() => t("security.enrollmentExpired"));
        }
        return;
      }
      const current = action = new AbortController();
      const signal = current.signal;
      let finishing = false;
      busy(true);
      status(() => inSettings ? t("security.preparing") : '');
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
        if (inSettings) status(() => mode === 'confirm_add'
          ? t("security.continueVerification") : t("security.continuePasskeySetup"));
        const key = await (login ? navigator.credentials.get({ publicKey, signal }) :
          navigator.credentials.create({ publicKey, signal }));
        if (signal.aborted) return;
        if (!key || key.type !== 'public-key') throw new Error('credential');
        const response = credentialJSON(key, login);
        finishing = true;
        if (mode === 'add') resetAddition();
        if (inSettings) status(() => mode === 'confirm_add' ? t("security.verifying") : t("security.savingPasskey"));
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
          labels.pendingHint(code ? "auth.shareCodeOnly" : "auth.requestSent");
          $('verification-number').textContent = code ? result.confirmation : '';
          $('verification-number').hidden = !code;
          show('pending');
          return;
        }
        if (result?.status !== 'signed_in') throw new Error('unconfirmed');
        if (mode === 'add') {
          status(() => t("security.passkeyAdded"));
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
        else {
          const linked = method === 'sso';
          status(() => failure(error, mode, finishing, linked));
        }
      } finally {
        if (action === current) {
          action = null;
          busy(false);
        }
      }
    }

    $('passkey-login').onclick = $('pending-login').onclick = () => authenticate('login');
    add.onclick = () => authenticate(addPrepared || !confirmAddition ? 'add' : 'confirm_add');
    $('entry-setup').onsubmit = event => { event.preventDefault(); void authenticate('setup'); };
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
        labels.copy("common.copied");
      } catch {
        $('recovery-code').select();
        labels.message(() => t("auth.manualCopy"));
      }
    };
    $('recovery-saved').onclick = () => { clear(); void start(); };
    function init() {
      if (!entry) return start();
      if (ssoFailed) return clear(() => t("auth.verificationIncomplete"));
      if (!token) return clear(() => t("auth.incompleteLink"));
      if (entry === 'invite') return method === 'sso' ? join(method) : methods();
      show(entry);
    }
    return { init, clear, changed };
  };
})();
