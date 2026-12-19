import { createSignal, flush, For, createEffect } from "solid-js";
import { render } from "@solidjs/web";
import { setupSteps } from "./instructions";
import { chatId, codeOf, ExpiryOptions, lifecycle, lockEnabled, loginErrors,
  ownerRequest, passkey, readErrors, revision } from "./shared";
import { locale, msg } from "./copy";

type Scope = {agent_id: string; room_id: string};
type ScopeRow = Scope & {agent_name: string; room_name: string; permission: "read" | "write"};
type Link = {version: string; expires?: number | null; active: boolean; bound: boolean};
type Readiness = keyof typeof readinessHelp | "ready";

const base = "/connectors/muse/v1/owner/";
const retryDelay = [500, 1_100, 2_000];
const readinessHelp = {
  agent_unavailable: () => msg("legacyAgentMissing"),
  room_unavailable: () => msg("legacyRoomMissing"),
  grant_missing: () => msg("legacyGrantMissing"),
  poll_missing: () => msg("legacyPollMissing"),
};

function Setup() {
  const [rooms, setRooms] = createSignal<ScopeRow[]>([]);
  const [selected, setSelected] = createSignal<ScopeRow>();
  const [link, setLink] = createSignal<Link>();
  const [chat, setChat] = createSignal("");
  const [ttl, setTtl] = createSignal("86400");
  const [reply, setReply] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [hasHandoff, setHasHandoff] = createSignal(false);
  const [handedOff, setHandedOff] = createSignal(false);
  const [reauth, setReauth] = createSignal(false);
  const [retry, setRetry] = createSignal(false);
  const [notice, note] = createSignal("");
  let chatField!: HTMLInputElement;

  // Retain transient keys only in the component closure, never in the DOM.
  let selection = 0, key = "", screen = "";
  let draft: (Scope & {chat: string}) | undefined;
  const request = ownerRequest(() => screen, 1);
  const send = <T,>(op: string, args: Record<string, unknown>, timeout?: number) =>
    request<T>(base + op, args, timeout);
  const current = (run: number) => selection === run && !document.hidden;
  const scope = ({agent_id, room_id}: ScopeRow): Scope => ({agent_id, room_id});
  const checking = () => msg("checkingConnection");
  const clipboardError = () => msg("copyNotAllowed");

  function clearKey() {
    key = "";
    setHasHandoff(false);
    setHandedOff(false);
  }

  // A copied key must still belong to the chat and permission the owner sees.
  function changedInput() {
    if (!key) return;
    clearKey();
    note(msg("draftChanged"));
  }

  function clearOnExit() {
    ++selection;
    screen = "";
    // Lock-related DOM updates must commit before a page can enter bfcache.
    flush(() => {
      clearKey();
      if (!lockEnabled()) return;
      const active = selected();
      if (active) draft = {...scope(active), chat: chat()};
      setRooms([]);
      setSelected(undefined);
      setLink(undefined);
      setChat("");
      setReply(false);
      setReauth(true);
      setRetry(false);
      note(msg("screenLocked"));
    });
  }
  lifecycle(clearOnExit, () => { if (!busy()) void start(); });

  async function readOwner<T>(op: string, args: Record<string, unknown>, run: number) {
    // A deadline and retry only for read-only readiness checks.
    for (let i = 0; current(run); ++i) {
      try { return await send<T>(op, args, 2_000); }
      catch (error) {
        if (!current(run)) return null;
        const code = codeOf(error);
        if (!readErrors.has(code) || i === retryDelay.length) throw error;
        note(code === "MUSE_ROLLOUT_PENDING"
          ? msg("checkingDeployment")
          : msg("rechecking"));
        await new Promise(resolve => setTimeout(resolve, retryDelay[i]));
      }
    }
    return null;
  }

  function failure(error: unknown) {
    const code = codeOf(error);
    const verify = loginErrors.has(code);
    setReauth(verify);
    setRetry(!verify);
    const messages: Record<string, () => string> = {
      SCREEN_LOCKED: () => msg("ownerLocked"),
      REAUTH_REQUIRED: () => msg("beforeIssueVerify"),
      UNAUTHORIZED: () => msg("ownerUnverified"),
      FORBIDDEN: () => msg("checkAgentRoom"),
      NOT_FOUND: () => msg("noConnection"),
      CONFLICT: () => msg("legacyConflict"),
      MUSE_ROLLOUT_PENDING: () => msg("legacyDeployPending"),
      INVALID_RESPONSE: () => msg("invalidDeployment"),
      PAUSED: () => msg("pausedIssue"),
    };
    note(Object.hasOwn(messages, code) ? messages[code]() :
      msg("legacyUnverified"));
  }

  async function refreshStatus(active: ScopeRow | undefined, quiet = false) {
    const run = ++selection;
    setLink(undefined);
    if (!active) return;
    const prior = notice();
    try {
      const next = await readOwner<Link>("status", scope(active), run);
      if (!current(run)) return;
      if (!next || !revision.test(next.version)) throw new Error("INVALID_RESPONSE");
      setLink(next);
      if (quiet) note(prior);
      else {
        const until = new Intl.DateTimeFormat(locale(), {dateStyle: "short", timeStyle: "short"})
          .format(new Date((next.expires || 0) * 1_000));
        if (!next.active && next.bound) {
          note(msg("legacyInactive"));
        } else if (next.active && next.expires === null) {
          note(msg("expires") + ": " + msg("noExpiryValue"));
        } else {
          note(next.active ? msg("expiresAt", {date: until}) : msg("verified"));
        }
      }
    } catch (error) {
      if (current(run)) { clearKey(); failure(error); }
    }
  }

  async function start() {
    const run = ++selection;
    const active = selected();
    const prior = draft || (active && {...scope(active), chat: chat()});
    setRooms([]);
    setSelected(undefined);
    setLink(undefined);
    setChat("");
    setRetry(false);
    setReauth(false);
    note(checking());
    try {
      const result = await readOwner<{rows: ScopeRow[]; readiness: Readiness}>("list", {}, run);
      if (!current(run)) return;
      if (!Array.isArray(result?.rows)) throw new Error("INVALID_RESPONSE");
      if (!result.rows.length) {
        if (result.readiness === "ready" || !Object.hasOwn(readinessHelp, result.readiness)) throw new Error("INVALID_RESPONSE");
        draft = undefined;
        clearKey();
        setReply(false);
        note(readinessHelp[result.readiness]());
        setRetry(true);
        return;
      }
      if (result.readiness !== "ready") throw new Error("INVALID_RESPONSE");
      setRooms(result.rows);
      const retain = result.rows.findIndex(r => r.agent_id === prior?.agent_id && r.room_id === prior?.room_id);
      const next = result.rows[Math.max(0, retain)];
      setSelected(next);
      // Never silently carry an opt-in to reply across a scope change.
      if (retain < 0 || draft || next.permission !== "write") {
        clearKey();
        setReply(false);
      }
      setChat(retain < 0 ? "" : prior!.chat);
      draft = undefined;
      await refreshStatus(next);
    } catch (error) {
      if (!current(run)) return;
      setRooms([]);
      setSelected(undefined);
      setLink(undefined);
      draft = undefined;
      setReply(false);
      clearKey();
      failure(error);
    }
  }

  function selectRoom(index: number) {
    const active = rooms()[index];
    setSelected(active);
    setLink(undefined);
    clearKey();
    setChat("");
    setReply(false);
    setRetry(false);
    setReauth(false);
    note(checking());
    void refreshStatus(active);
  }

  async function issue(event: SubmitEvent) {
    event.preventDefault();
    const active = selected(), existing = link();
    if (busy() || !active || !existing) return;
    const id = chatId(chat().trim(), true);
    if (!id) {
      note(msg("legacyCopyUrl"));
      chatField.focus();
      return;
    }
    const same = selection;
    const ttl_s = ttl() === "none" ? null : Number(ttl());
    const args = {...scope(active), chat_id: id, ttl_s,
      expected_version: existing.version, allow_reply: active.permission === "write" && reply()};
    if (existing.active && !window.confirm(msg("legacyReplaceConfirm"))) return;
    clearKey();
    setBusy(true);
    try {
      const result = await send<{key: string}>("issue", args);
      if (!current(same)) return;
      if (!/^rm1_[a-f0-9]{64}$/.test(result.key)) throw new Error("UNAVAILABLE");
      key = result.key;
      setHasHandoff(true);
      setReauth(false);
      note(msg("legacyIssued"));
    } catch (error) {
      if (current(same)) failure(error);
    } finally {
      setBusy(false);
      if (!document.hidden) void refreshStatus(selected(), true);
    }
  }

  async function revoke() {
    const active = selected(), existing = link();
    if (busy() || !active || !existing?.active ||
        !window.confirm(msg("legacyRevokeConfirm"))) return;
    const stamp = selection;
    clearKey();
    setBusy(true);
    try {
      await send("revoke", {...scope(active), expected_version: existing.version});
      if (current(stamp)) note(msg("revoked"));
    } catch (error) { if (current(stamp)) failure(error); }
    finally { setBusy(false); if (!document.hidden) void refreshStatus(selected(), true); }
  }

  async function copyInstructions() {
    const id = chatId(chat().trim(), true);
    if (!id) {
      note(msg("needChatUrl"));
      chatField.focus();
      return;
    }
    const stamp = selection;
    try {
      await navigator.clipboard.writeText(setupSteps(id));
      if (current(stamp)) note(msg("legacyInstructionsCopied"));
    } catch { if (current(stamp)) note(clipboardError()); }
  }

  async function copyKey() {
    if (!key) return;
    const stamp = selection, copying = key;
    try {
      await navigator.clipboard.writeText(copying);
      if (!current(stamp) || key !== copying) return;
      key = "";
      setHandedOff(true);
      note(msg("legacyKeyCopied"));
    } catch { if (current(stamp)) note(clipboardError()); }
  }

  async function verify() {
    if (busy()) return;
    setBusy(true);
    const stamp = selection;
    try {
      const checked = await passkey(request, () => current(stamp), lockEnabled);
      if (checked === undefined) return;
      screen = checked;
      setReauth(false);
      await start();
    } catch { if (current(stamp)) note(msg("passkeyFailed")); }
    finally { setBusy(false); }
  }

  const title = () => msg("setupTitle");
  createEffect(locale, language => {
    document.documentElement.lang = language;
    document.title = title() + " · Rondclave";
  });
  createEffect(() => undefined, () => {
    void start();
  });

  return <>
    <header><a class="back" href="/">Rondclave</a><h1>{title()}</h1></header>
    <form id="bind" autocomplete="off" onSubmit={issue}>
      <label for="room">{msg("agentAndRoom")}</label>
      <select id="room" required disabled={!rooms().length || busy()} onChange={event => selectRoom(Number(event.currentTarget.value))}>
        <For each={rooms()}>{(row, i) => <option value={String(i())} selected={selected() === row}>
          {row.agent_name + " (@" + row.agent_id + ") / " + row.room_name + " · " + row.room_id.slice(-6)}
        </option>}</For>
      </select>
      <label for="chat">{msg("chatUrl")}</label>
      <input ref={chatField} id="chat" required disabled={busy() || !selected()} type="text"
        spellcheck={false} autocapitalize="none" maxlength={160} placeholder="https://muse.ai/thread/…"
        value={chat()} onInput={event => { setChat(event.currentTarget.value); changedInput(); }}/>
      <label for="expiry">{msg("keyValidity")}</label>
      <select id="expiry" disabled={busy() || !selected()} onInput={event => { setTtl(event.currentTarget.value); changedInput(); }}>
        <ExpiryOptions hour={msg("hour")} day={msg("day")} week={msg("week")}
          month={msg("month")} halfYear={msg("halfYear")} noExpiry={msg("noExpiry")} selected={ttl()}/>
      </select>
      <label class="check"><input type="checkbox" id="reply" disabled={busy() || selected()?.permission !== "write"}
        checked={reply()} onInput={event => { setReply(event.currentTarget.checked); changedInput(); }}/>
        {msg("allowReplies")}
      </label>
      <div class="buttons">
        <button type="button" id="instructions" disabled={busy() || !link()} onClick={copyInstructions}>{msg("legacyCopyInstructions")}</button>
        <button id="issue" disabled={busy() || !selected() || !link()}>{link()?.active ? msg("legacyReplaceKey") : msg("issueKey")}</button>
        <button type="button" id="revoke" hidden={!link()?.active} disabled={busy()} onClick={revoke}>{msg("revokeKey")}</button>
        <button type="button" id="reauth" hidden={!reauth()} disabled={busy()} onClick={verify}>{msg("verify")}</button>
        <button type="button" id="retry" hidden={!retry()} disabled={busy()} onClick={() => { if (!busy()) void start(); }}>{msg("reload")}</button>
      </div>
    </form>
    <p id="notice" role="status" aria-live="polite">{notice()}</p>
    <section id="handoff" hidden={!hasHandoff()} aria-label={msg("copyToMuse")}>
      <p>{msg("legacyProtectedForm")}</p>
      <div class="buttons">
        <button type="button" id="key" disabled={handedOff()} onClick={copyKey}>{msg("copyKey")}</button>
      </div>
    </section>
  </>;
}

const host = document.querySelector("main");
if (host) {
  const fallback = [...host.childNodes];
  host.replaceChildren();
  try { render(() => <Setup/>, host); } catch (error) { host.replaceChildren(...fallback); throw error; }
}
