import { createSignal, flush } from "solid-js";
import { render } from "@solidjs/web";
import { t, type MessageKey } from "./i18n";

export function mountAuth(host: HTMLElement) {
  const [back, setBack] = createSignal<MessageKey>("auth.backToSignIn");
  const [copy, setCopy] = createSignal<MessageKey>("auth.copyRecoveryCode");
  const [message, setMessage] = createSignal<() => string>();
  const [methodStatus, setMethodStatus] = createSignal<MessageKey>();
  const [joinHint, setJoinHint] = createSignal<MessageKey>();
  const [pendingHint, setPendingHint] = createSignal<MessageKey>();
  const read = (key?: MessageKey) => key ? t(key) : "";
  const dispose = render(() => (
    <div id="login" class="card">
      <div class="brand"><img src="/logo.svg" width={38} height={38} alt="" /><svg class="wordmark" aria-hidden="true"><use href="#wordmark"/></svg><span class="sr-only">Rondclave</span></div>
      <section id="entry-login" hidden>
        <h1 class="sr-only">{t("auth.signIn")}</h1>
        <button id="passkey-login" class="primary"><svg class="icon" aria-hidden="true"><use href="#passkey-icon"/></svg>{t("auth.signInWithPasskey")}</button>
        <button id="use-recovery" class="quiet">{t("auth.useRecovery")}</button>
      </section>
      <form id="entry-setup" autocomplete="off" hidden>
        <h1>{t("auth.ownerSetup")}</h1>
        <p>{t("auth.setupHint")}</p>
        <label>{t("common.displayName")}<input id="setup-name" maxlength={80} autocomplete="off" required /></label>
        <button id="passkey-setup" class="primary"><svg class="icon" aria-hidden="true"><use href="#passkey-icon"/></svg>{t("auth.createPasskey")}</button>
      </form>
      <section id="entry-method" hidden>
        <h1>{t("auth.verificationMethod")}</h1>
        <div class="join-choice">
          <button id="choose-code" aria-describedby="code-hint"><svg class="icon" aria-hidden="true"><use href="#number-icon"/></svg>{t("auth.useCode")}</button>
          <p id="code-hint">{t("auth.codeHint")}</p>
        </div>
        <div id="sso-choice" class="join-choice" hidden>
          <button id="choose-connected" aria-controls="entry-providers" aria-describedby="connected-hint"><svg class="icon" aria-hidden="true"><use href="#link-icon"/></svg>{t("auth.useConnectedAccount")}</button>
          <p id="connected-hint" class="sr-only">{t("auth.connectedHint")}</p>
        </div>
        <p id="method-status" role="status">{read(methodStatus())}</p>
        <button id="retry-methods" class="quiet" hidden>{t("auth.reloadMethods")}</button>
      </section>
      <section id="entry-providers" hidden>
        <h1 tabindex={-1}>{t("auth.chooseProvider")}</h1>
        <div id="sso-providers" class="join-choice"></div>
        <p id="sso-hint">{t("auth.providerPrivacy")}</p>
      </section>
      <form id="entry-invite" hidden>
        <h1>{t("auth.acceptInvite")}</h1>
        <label>{t("common.displayName")}<input id="join-name" autocapitalize="none" spellcheck="false" maxlength={80} autocomplete="off" required /></label>
        <p id="join-hint">{read(joinHint())}</p>
        <button id="passkey-join" class="primary"><svg class="icon" aria-hidden="true"><use href="#passkey-icon"/></svg>{t("auth.join")}</button>
      </form>
      <section id="entry-pending" hidden>
        <h1>{t("auth.awaitingApproval")}</h1>
        <p id="pending-hint">{read(pendingHint())}</p>
        <output id="verification-number" aria-label={t("auth.verificationCode")}></output>
        <button id="pending-login" class="primary">{t("auth.signInAfterApproval")}</button>
      </section>
      <form id="entry-recover" autocomplete="off" hidden>
        <h1>{t("auth.recoverOwner")}</h1>
        <label>{t("auth.recoveryCode")}<input type="password" id="recovery-input" autocomplete="off" autocapitalize="none" spellcheck="false" maxlength={128} required /></label>
        <p>{t("auth.recoveryInvalidation")}</p>
        <button id="passkey-recover" class="primary"><svg class="icon" aria-hidden="true"><use href="#passkey-icon"/></svg>{t("auth.recoverWithNewPasskey")}</button>
      </form>
      <section id="entry-saved" hidden>
        <h1>{t("auth.saveRecoveryCode")}</h1>
        <p>{t("auth.recoveryHint")}</p>
        <textarea id="recovery-code" aria-label={t("auth.newRecoveryCode")} readonly rows={3} spellcheck="false" autocomplete="off"></textarea>
        <button id="copy-recovery">{t(copy())}</button>
        <button id="recovery-saved" class="primary">{t("auth.recoverySaved")}</button>
      </section>
      <button id="back-login" class="quiet" hidden>{t(back())}</button>
      <p id="login-message" role="alert">{message()?.()}</p>
    </div>
  ), host);
  return {
    back(key: MessageKey) { flush(() => setBack(key)); },
    copy(key: MessageKey) { flush(() => setCopy(key)); },
    message(read?: () => string) { flush(() => setMessage(() => read)); },
    methodStatus(key?: MessageKey) { flush(() => setMethodStatus(key)); },
    joinHint(key?: MessageKey) { flush(() => setJoinHint(key)); },
    pendingHint(key?: MessageKey) { flush(() => setPendingHint(key)); },
    dispose,
  };
}
