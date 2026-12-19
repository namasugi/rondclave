import { createEffect, createMemo, createSignal, flush, For, onCleanup } from "solid-js";
import { connectionSteps, roomSteps, type RoomHandoff } from "./instructions";
import { chatId, codeOf, ExpiryOptions, loginErrors, readErrors, revision } from "./shared";
import { locale as defaultLocale, msgFor } from "./copy";
import type { Locale } from "../i18n/preferences";
import type { messages } from "./messages";

const keyFormat = /^rms1_[a-f0-9]{64}$/;
const delay = [450, 900, 1_600];

export type MuseRoom = {
  room_id: string; room_name: string; permission: "read" | "write";
  subscribed: boolean; bound: boolean; allow_reply: boolean; allow_actions: boolean;
};
type Readiness = "ready" | "grant_missing" | "agent_unavailable" | "notify_mode" | "legacy_active" | "scope_changed";
export type MuseState = {
  readiness: Readiness; active: boolean; version: string; registered: boolean;
  expires: number | null; has_more: boolean; rows: MuseRoom[]; agent_name?: string;
};
type Feedback = {message: string; error?: boolean};
type Draft = {id: string; chat: string};

export interface MusePanelHandle {
  refresh(): void;
  clear(): void;
  lockNotice(messageKey?: keyof typeof messages): void;
}

export interface MuseServicePanelProps {
  mode: "standalone" | "embedded";
  idPrefix?: string;
  base: string;
  regular: boolean;
  wakeMode?: string;
  request: <T>(path: string, args: Record<string, unknown>, timeout?: number) => Promise<T>;
  onReauth: () => Promise<boolean | undefined>;
  confirm?: (title: string, message: string, label: string) => Promise<boolean>;
  isHidden?: () => boolean;
  locale?: () => Locale;
  autoRefresh?: boolean;
  onHandle?: (handle: MusePanelHandle) => void;
  onFault?: (code: string) => void;
  onKeyDiscarded?: () => void;
}

const readinessKeys: Record<Readiness, keyof typeof messages | ""> = {
  ready: "",
  grant_missing: "grantInSettings",
  agent_unavailable: "agentMissing",
  notify_mode: "pollMode",
  legacy_active: "legacyActive",
  scope_changed: "scopeChanged",
};

const issueAllowed = (state: MuseState | undefined) =>
  state?.readiness === "ready" || state?.readiness === "grant_missing";

function validate(data: MuseState) {
  if (!Object.hasOwn(readinessKeys, data.readiness) || typeof data.version !== "string" || !revision.test(data.version) ||
      [data.active, data.registered, data.has_more].some(flag => typeof flag !== "boolean") ||
      !Array.isArray(data.rows) || data.rows.length > 128 ||
      (data.expires !== null && (!Number.isSafeInteger(data.expires) || data.expires <= 0 || data.expires > 8e12)) ||
      (data.active && !data.registered) ||
      data.rows.some(item => !item || typeof item.room_id !== "string" || !/^[a-f0-9]{32}$/.test(item.room_id) ||
        typeof item.room_name !== "string" || !["read", "write"].includes(item.permission) ||
        [item.subscribed, item.bound, item.allow_reply, item.allow_actions].some(flag => typeof flag !== "boolean") ||
        (item.allow_actions && !item.allow_reply)) ||
      new Set(data.rows.map(item => item.room_id)).size !== data.rows.length) throw new Error("INVALID_RESPONSE");
  return data;
}

function Status(props: {id: string; class: string; value: Feedback}) {
  return <p id={props.id} class={props.class} role="status" aria-atomic="true"
    data-error={String(!!props.value.error)}>{props.value.message}</p>;
}

export function MuseServicePanel(props: MuseServicePanelProps) {
  const prefix = props.idPrefix ?? "";
  const p = (id: string) => prefix + id;
  const lang = props.locale ?? defaultLocale;
  const msg = (key: keyof typeof messages, values?: Readonly<Record<string, string>>) => msgFor(lang(), key, values);
  const autoWake = props.regular && (props.wakeMode === "normal" || props.wakeMode === "lazy");

  const [view, setView] = createSignal<MuseState>();
  const [pending, setPending] = createSignal(false);
  const [copying, setCopying] = createSignal(false);
  const [fault, setFault] = createSignal("");
  const [notice, setNotice] = createSignal<Feedback>({message: ""});
  const [keyFeedback, setKeyFeedback] = createSignal<Feedback>({message: ""});
  const [roomFeedback, setRoomFeedback] = createSignal<Feedback>({message: ""});
  const [showKey, setShowKey] = createSignal(false);
  const [roomId, setRoomId] = createSignal("");
  const [chat, setChat] = createSignal("");
  const [ttl, setTtl] = createSignal("none");
  const [reply, setReply] = createSignal(false);
  const [actions, setActions] = createSignal(false);
  const [canCopyRoom, setCanCopyRoom] = createSignal(false);
  const [confirmation, setConfirmation] = createSignal({title: "", message: "", label: ""});

  let dialog: HTMLDialogElement | undefined;
  let chatField!: HTMLInputElement;
  let generation = 0, refreshWhenIdle = false;
  let freshKey = "";
  let roomHandoff: RoomHandoff | undefined;
  type Target = "notice" | "key" | "room";
  const offer = (target: Target, message: string, error = false) =>
    (target === "notice" ? setNotice : target === "key" ? setKeyFeedback : setRoomFeedback)({message, error});
  const hidden = () => document.hidden || !!props.isHidden?.();
  const current = (stamp: number) => stamp === generation && !hidden();
  const locked = () => pending() || copying();
  const row = () => view()?.rows.find(item => item.room_id === roomId());
  const send = <T,>(op: string, args: Record<string, unknown>, timeout?: number) =>
    props.request<T>(props.base + op, args, timeout);

  const rows = createMemo(() => {
    const items = view()?.rows ?? [];
    const counts = new Map<string, number>();
    for (const item of items) counts.set(item.room_name, (counts.get(item.room_name) || 0) + 1);
    return items.map(item => ({item, label: (counts.get(item.room_name) ?? 0) > 1
      ? item.room_name + " · " + item.room_id.slice(-8) : item.room_name}));
  });
  const links = createMemo(() => rows().filter(({item}) => item.bound));
  const date = createMemo(() => view()?.expires ? new Date(view()!.expires! * 1_000) : undefined);
  const noExpiryActive = createMemo(() => !!view()?.active && view()?.expires === null);

  async function load(stamp: number) {
    for (let i = 0; current(stamp); ++i) {
      try { return validate(await send<MuseState>("status", {}, 2_000)); }
      catch (error) {
        if (!current(stamp)) return;
        if (!readErrors.has(codeOf(error)) || i === delay.length) throw error;
        await new Promise(resolve => setTimeout(resolve, delay[i]));
      }
    }
  }

  function clearRoomHandoff() {
    roomHandoff = undefined;
    setCanCopyRoom(false);
  }

  function forget() {
    freshKey = "";
    setShowKey(false);
    clearRoomHandoff();
    offer("key", "");
    offer("room", "");
  }

  function showState(next?: MuseState, draft?: Draft) {
    setView(next);
    const retain = draft && next?.rows.find(item => item.room_id === draft.id);
    setRoomId(retain?.room_id ?? "");
    setChat(retain && draft ? draft.chat : "");
    setReply(retain?.permission === "write" && !!retain.allow_reply);
    setActions(retain?.permission === "write" && retain.allow_reply && retain.allow_actions || false);
    clearRoomHandoff();
  }

  function selectRoom(id: string) {
    const chosen = view()?.rows.find(item => item.room_id === id);
    setRoomId(id);
    setChat("");
    setReply(chosen?.permission === "write" && chosen.bound && chosen.allow_reply || false);
    setActions(chosen?.permission === "write" && chosen.bound && chosen.allow_reply && chosen.allow_actions || false);
    clearRoomHandoff();
    offer("room", "");
  }

  function fail(error: unknown, mutation = false) {
    const code = codeOf(error);
    setFault(code);
    props.onFault?.(code);
    if (loginErrors.has(code) || code === "CONFLICT" || mutation) {
      forget();
      showState();
    }
    const messages: Record<string, () => string> = {
      SCREEN_LOCKED: () => msg("ownerLocked"),
      REAUTH_REQUIRED: () => msg("beforeIssueVerify"),
      UNAUTHORIZED: () => msg("ownerVerify"),
      FORBIDDEN: () => msg("checkOwnerRoom"),
      NOT_FOUND: () => msg("connectionUnverified"),
      CONFLICT: () => msg("conflict"),
      MUSE_ROLLOUT_PENDING: () => msg("deploymentPending"),
      PAUSED: () => msg("paused"),
      INVALID_INPUT: () => msg("verifyInput"),
    };
    const fallback = mutation ? msg("unverifiedMutation") : msg("loadFailed");
    offer("notice", Object.hasOwn(messages, code) ? messages[code]() : fallback, true);
  }

  function settle() {
    flush(() => setPending(false));
    if (refreshWhenIdle && !copying() && !hidden() && !freshKey) {
      refreshWhenIdle = false;
      if (!loginErrors.has(fault())) void refresh();
    }
  }

  async function refresh() {
    if (hidden()) return;
    if (locked()) { refreshWhenIdle = true; offer("notice", msg("checkingSettings")); return; }
    const stamp = ++generation;
    setPending(true);
    setFault("");
    forget();
    showState();
    offer("notice", msg("checkingSettings"));
    try {
      const next = await load(stamp);
      if (next && current(stamp)) { showState(next); offer("notice", ""); }
    } catch (error) { if (current(stamp)) fail(error); }
    finally { settle(); }
  }

  function clear() {
    ++generation;
    refreshWhenIdle = false;
    flush(() => {
      forget();
      showState();
      if (dialog?.open) dialog.close("cancel");
      setFault("");
      offer("notice", "");
    });
  }

  function lockNotice(messageKey?: keyof typeof messages) {
    ++generation;
    refreshWhenIdle = false;
    flush(() => {
      forget();
      showState();
      if (dialog?.open) dialog.close("cancel");
      if (messageKey) {
        setFault("SCREEN_LOCKED");
        offer("notice", msg(messageKey));
      } else {
        setFault("");
        offer("notice", "");
      }
    });
  }

  async function mutate<T>(
    op: string, args: Record<string, unknown>, then: (result: T, next: MuseState) => void, draft?: Draft,
  ) {
    const existing = view();
    if (locked() || !existing || hidden()) return;
    const stamp = generation;
    setPending(true);
    setFault("");
    forget();
    try {
      const result = await send<T>(op, {...args, expected_version: existing.version});
      const maybeKey = (result as { key?: unknown } | null)?.key;
      const discardKey = () => {
        if (typeof maybeKey === "string" && keyFormat.test(maybeKey)) props.onKeyDiscarded?.();
      };
      if (!current(stamp)) { discardKey(); return; }
      const next = await load(stamp);
      if (!next || !current(stamp)) { discardKey(); return; }
      showState(next, draft);
      then(result, next);
      offer("notice", "");
    } catch (error) {
      if (current(stamp)) fail(error, true);
    } finally { settle(); }
  }

  async function confirmChange(title: string, message: string, label: string) {
    if (props.confirm) return props.confirm(title, message, label);
    if (!dialog || typeof dialog.showModal !== "function") return window.confirm(title + "\n" + message);
    if (dialog.open) return false;
    dialog.returnValue = "cancel";
    flush(() => setConfirmation({title, message, label}));
    const closed = new Promise<boolean>(resolve => dialog!.addEventListener("close", () =>
      resolve(dialog!.returnValue === "confirm"), {once: true}));
    dialog.showModal();
    return closed;
  }

  async function issue(event: SubmitEvent) {
    event.preventDefault();
    const existing = view();
    const combined = autoWake && (event.submitter?.id !== p("rotate-key"));
    if (locked() || !existing || !issueAllowed(existing)) return;
    const ttl_s = ttl() === "none" ? null : Number(ttl());
    if (!combined && existing.registered && !await confirmChange(
      msg("replaceConfirm"),
      msg("replaceImpact"),
      msg("replace"))) return;
    if (view() !== existing) return;
    void mutate<{key?: string; expires: number | null; version?: string; wake_registered?: boolean; reused?: boolean}>(
      combined ? "register-connection" : "issue", {ttl_s}, (result, next) => {
      if (!next.active || result.expires !== next.expires ||
          (combined && (result.wake_registered !== true || typeof result.reused !== "boolean")))
        throw new Error("INVALID_RESPONSE");
      if (combined && result.reused) {
        if (Object.hasOwn(result, "key") || Object.hasOwn(result, "version"))
          throw new Error("INVALID_RESPONSE");
        offer("key", msg("museRegisteredReused"));
        return;
      }
      if (typeof result.key !== "string" || !keyFormat.test(result.key) || result.version !== next.version)
        throw new Error("INVALID_RESPONSE");
      freshKey = result.key;
      setShowKey(true);
      offer("key", msg("keyIssued"));
    });
  }

  async function revoke() {
    const existing = view();
    if (locked() || !existing?.registered) return;
    if (!await confirmChange(
      msg("revokeConfirm"),
      msg("revokeImpact"),
      msg("revoke"))) return;
    if (view() !== existing) return;
    void mutate<{active: boolean}>("revoke", {}, (result, next) => {
      if (result.active !== false || next.active || next.rows.some(item => item.bound)) throw new Error("INVALID_RESPONSE");
      offer("key", msg("revoked"));
    });
  }

  async function removeRoom(item: MuseRoom, label: string) {
    const existing = view();
    if (locked() || !existing?.rows.includes(item)) return;
    if (!await confirmChange(
      msg("unlinkConfirm"),
      msg("unlinkImpact", {room: label}),
      msg("unlink"))) return;
    if (view() !== existing) return;
    void mutate<{bound: boolean}>("unbind", {room_id: item.room_id}, (result, next) => {
      if (result.bound !== false || next.rows.some(r => r.room_id === item.room_id && r.bound))
        throw new Error("INVALID_RESPONSE");
      offer("room", msg("unlinked"));
    });
  }

  function bind(event: SubmitEvent) {
    event.preventDefault();
    const existing = view(), chosen = row();
    if (locked() || !existing?.active || !issueAllowed(existing) || !chosen) return;
    const input = chat().trim(), chat_id = chatId(input);
    if (!chat_id) {
      offer("room", msg("copyChatUrl"), true);
      chatField.focus();
      return;
    }
    const room_id = chosen.room_id;
    const allow_reply = chosen.permission === "write" && reply();
    const allow_actions = allow_reply && actions();
    void mutate<{bound: boolean}>("bind", {room_id, chat_id, allow_reply, allow_actions, subscribe: true}, (result, next) => {
      if (result.bound !== true || !next.rows.some(r => r.room_id === room_id && r.bound &&
          r.allow_reply === allow_reply && r.allow_actions === allow_actions)) throw new Error("INVALID_RESPONSE");
      roomHandoff = {chat_id, allow_reply, allow_actions};
      setCanCopyRoom(true);
      offer("room", chosen.bound ? msg("saved") : msg("linked"));
    }, {id: room_id, chat: input});
  }

  function changedRoomDraft() {
    clearRoomHandoff();
    offer("room", "");
  }

  async function copy(text: string, target: "key" | "room", success: string, consume = false) {
    if (!text || locked() || hidden()) return;
    const stamp = generation;
    setCopying(true);
    offer(target, msg("copying"));
    try {
      await navigator.clipboard.writeText(text);
      if (!current(stamp)) return;
      if (consume) { freshKey = ""; setShowKey(false); }
      offer(target, success);
    } catch {
      if (current(stamp)) offer(target, msg("copyFailed"), true);
    } finally { setCopying(false); settle(); }
  }

  async function verify() {
    if (locked() || hidden()) return;
    const stamp = generation;
    setPending(true);
    offer("notice", msg("verifying"));
    try {
      const ok = await props.onReauth();
      if (!current(stamp)) return;
      if (!ok) {
        offer("notice", msg("passkeyFailed"), true);
        return;
      }
      setFault("");
      const next = await load(stamp);
      if (next && current(stamp)) { showState(next); offer("notice", ""); }
    } catch (error) {
      if (!current(stamp)) return;
      if (fault() === "" || loginErrors.has(codeOf(error))) fail(error);
      else offer("notice", msg("passkeyFailed"), true);
    } finally { settle(); }
  }

  const keyState = () => view()?.active ? msg("keyActive") : !view()?.registered ? msg("noKey") :
    issueAllowed(view()) && view()?.expires ? msg("expired") : msg("inactive");
  const roomHelp = () => {
    const state = view();
    const rk = state ? readinessKeys[state.readiness] : "";
    return !state ? "" : (rk ? msg(rk) : "") || (!state.active
      ? msg("keyRequired")
      : !state.rows.length ? msg("roomsAccessible") : "");
  };
  const bindLabel = () => row()?.bound ? msg("save") : actions()
    ? msg("linkWrite")
    : reply() ? msg("linkReply") : msg("linkRead");
  const countLabel = () => {
    const count = new Intl.NumberFormat(lang()).format(links().length);
    return (view()?.has_more ? msg("countShown", {count})
      : links().length === 1 ? msg("oneRoom", {count}) : msg("manyRooms", {count}));
  };

  props.onHandle?.({ refresh: () => { void refresh(); }, clear, lockNotice });
  onCleanup(() => { ++generation; freshKey = ""; roomHandoff = undefined; });
  createEffect(() => undefined, () => {
    if (props.autoRefresh !== false) void refresh();
  });

  return <div class={props.mode === "embedded" ? "muse-embedded" : undefined}>
    <div class="actions problems">
      <button type="button" id={p("reauth")} class="primary" hidden={!loginErrors.has(fault())}
        disabled={locked()} onClick={verify}>{msg("verify")}</button>
      <button type="button" id={p("retry")} hidden={!fault() || loginErrors.has(fault())}
        disabled={locked()} onClick={refresh}>{msg("reload")}</button>
    </div>
    <Status id={p("notice")} class="notice" value={notice()}/>
    <div id={p("settings")} hidden={!view()}>
      <section aria-labelledby={p("connection-title")}>
        <div class="heading">
          <h2 id={p("connection-title")}>{msg("connector")}</h2>
          <span id={p("key-state")} class="chip" data-active={String(!!view()?.active)}>{keyState()}</span>
        </div>
        <p id={p("agent-name")} class="hint">{typeof view()?.agent_name === "string" ? view()?.agent_name : ""}</p>
        <p class="hint">{msg(autoWake ? "museRegistrationHint" : "sharedKey")}</p>
        <a id={p("legacy-setup")} href="/connectors/muse/setup" class="text-link" hidden={view()?.readiness !== "legacy_active"}>
          {msg("openLegacy")}
        </a>
        {props.mode === "embedded" && autoWake && (
          <a id={p("wake-settings")} href="/connectors/muse/wake/v2/settings" class="text-link">
            {msg("autoWakeSettings")}
          </a>
        )}
        <p id={p("key-expiry")} class="expiry" hidden={!date() && !noExpiryActive()}>
          <span>{msg("expires")}</span>{" "}
          {noExpiryActive()
            ? <span>{msg("noExpiryValue")}</span>
            : <time datetime={date()?.toISOString()}>{date() && new Intl.DateTimeFormat(lang(), {dateStyle: "medium", timeStyle: "short"}).format(date())}</time>}
        </p>
        <div class="actions">
          <button type="button" id={p("setup-steps")} class="text-button" aria-describedby={p("setup-hint")}
            disabled={!issueAllowed(view()) || locked()} onClick={() => {
            if (issueAllowed(view())) void copy(connectionSteps(props.wakeMode, props.regular), "key", msg("setupInstructionsCopied"));
          }}>{msg("setupInstructions")}</button>
        </div>
        <p id={p("setup-hint")} class="sr-only">{msg("instructionsNoKey")}</p>
        <form id={p("key-form")} autocomplete="off" onSubmit={issue}>
          <label for={p("key-ttl")}>{msg("validity")}</label>
          <div class="actions">
            <select id={p("key-ttl")} disabled={!issueAllowed(view()) || locked()} onChange={event => setTtl(event.currentTarget.value)}>
              <ExpiryOptions hour={msg("hour")} day={msg("day")} week={msg("week")}
                month={msg("month")} halfYear={msg("halfYear")} noExpiry={msg("noExpiry")} selected={ttl()}/>
            </select>
            <button id={p("issue-key")} class="primary" disabled={!issueAllowed(view()) || locked()}>
              {autoWake ? (view()?.active ? msg("registerMuse") : view()?.registered ? msg("renewMuse") : msg("registerMuse"))
                : view()?.registered ? msg("replaceKey") : msg("issueKey")}
            </button>
            {autoWake && <button id={p("rotate-key")} class="text-button" hidden={!view()?.active || !issueAllowed(view())}
              disabled={!view()?.active || !issueAllowed(view()) || locked()}>{msg("replaceKey")}</button>}
            <button type="button" id={p("revoke-key")} class="danger text-button" hidden={!view()?.registered}
              disabled={!view()?.registered || locked()} onClick={revoke}>{msg("revokeKey")}</button>
          </div>
        </form>
        <div id={p("handoff")} class="callout" hidden={!showKey()}>
          <button type="button" id={p("copy-key")} class="primary" disabled={locked() || !showKey()}
            onClick={() => void copy(freshKey, "key", msg("serviceKeyCopied"), true)}>
            {msg("copyKey")}
          </button>
          <p>{msg("protectedFormOnly")}</p>
        </div>
        <Status id={p("key-feedback")} class="feedback" value={keyFeedback()}/>
      </section>
      <section aria-labelledby={p("rooms-title")}>
        <div class="heading">
          <h2 id={p("rooms-title")}>{msg("linkedRooms")}</h2>
          <span id={p("room-count")} class="chip">{countLabel()}</span>
        </div>
        <p id={p("room-empty")} class="hint" hidden={links().length !== 0}>{msg("noLinkedRooms")}</p>
        <ul id={p("room-links")} class="rooms" aria-label={msg("linkedRooms")} hidden={links().length === 0}>
          <For each={links()}>{({item, label}) => <li>
            <bdi class="room-title">{label}</bdi>
            <span class="room-permission">{item.allow_actions ? msg("readWrite") :
              item.allow_reply ? msg("readReply") : msg("readOnly")}</span>
            <div class="actions">
              <button type="button" class="text-button" aria-label={msg("reviewRoom", {room: label})}
                hidden={!view()?.active || !issueAllowed(view())} disabled={locked()} onClick={() => {
                  flush(() => selectRoom(item.room_id));
                  chatField.focus();
                }}>{msg("review")}</button>
              <button type="button" class="text-button danger" aria-label={msg("unlinkRoom", {room: label})}
                hidden={view()?.readiness === "scope_changed"} disabled={locked()} onClick={() => void removeRoom(item, label)}>
                {msg("unlink")}
              </button>
            </div>
          </li>}</For>
        </ul>
        <p id={p("room-help")} class="hint">{roomHelp()}</p>
        <button type="button" id={p("refresh-rooms")} class="text-button" hidden={view()?.readiness !== "grant_missing"}
          disabled={locked() || showKey()} onClick={() => { if (!freshKey) void refresh(); }}>{msg("reloadPermissions")}</button>
        <p id={p("room-limit")} class="hint" hidden={!view()?.has_more}>{msg("roomLimit")}</p>
        <form id={p("room-form")} autocomplete="off" hidden={!view()?.active || !issueAllowed(view()) || !rows().length} onSubmit={bind}>
          <label for={p("room")}>{msg("room")}</label>
          <select id={p("room")} required disabled={locked()} onChange={event => selectRoom(event.currentTarget.value)}>
            <option value="" selected={!roomId()}>{msg("chooseRoom")}</option>
            <For each={rows()}>{({item, label}) => <option value={item.room_id} selected={roomId() === item.room_id}>{label}</option>}</For>
          </select>
          <label for={p("chat")}>{msg("chatUrl")}</label>
          <input ref={chatField} id={p("chat")} type="text" inputmode="url" dir="ltr" spellcheck={false} autocapitalize="off"
            autocorrect="off" autocomplete="off" maxlength={160} required
            placeholder="https://muse.ai/thread/…" aria-describedby={p("binding-hint")} disabled={locked() || !row()}
            value={chat()} onInput={event => { setChat(event.currentTarget.value); changedRoomDraft(); }}/>
          <p id={p("binding-hint")} class="hint" hidden={!row()}>{row()?.bound
            ? msg("useLinkedChat")
            : row() ? msg("afterBinding") : ""}</p>
          <label for={p("allow-reply")} class="choice">
            <input id={p("allow-reply")} type="checkbox" disabled={locked() || row()?.permission !== "write"} checked={reply()}
              onInput={event => { const next = event.currentTarget.checked; setReply(next); if (!next) setActions(false); changedRoomDraft(); }}/>
            <span>{msg("allowReplies")}</span>
          </label>
          <label for={p("allow-actions")} class="choice">
            <input id={p("allow-actions")} type="checkbox" disabled={locked() || !reply()} checked={actions()}
              onInput={event => { setActions(event.currentTarget.checked); changedRoomDraft(); }}/>
            <span>{msg("allowActions")}</span>
          </label>
          <div class="actions">
            <button id={p("bind-room")} class="primary" disabled={locked() || !view()?.active || !issueAllowed(view()) || !row() || !chat().trim()}>{bindLabel()}</button>
          </div>
        </form>
        <div id={p("room-handoff")} class="callout" hidden={!canCopyRoom()}>
          <button type="button" id={p("room-steps")} class="text-button" disabled={locked() || !canCopyRoom()} onClick={() => {
            if (roomHandoff) void copy(roomSteps(roomHandoff, props.regular), "room",
              msg("roomInstructionsCopied"));
          }}>{msg("copyRoomInstructions")}</button>
          <p>{msg("pasteLinkedChat")}</p>
        </div>
        <Status id={p("room-feedback")} class="feedback" value={roomFeedback()}/>
      </section>
    </div>
    {props.mode === "standalone" && (
      <dialog ref={dialog} id="confirm" aria-labelledby="confirm-title" aria-describedby="confirm-message">
        <h2 id="confirm-title">{confirmation().title}</h2>
        <p id="confirm-message">{confirmation().message}</p>
        <form method="dialog" class="actions">
          <button value="cancel" autofocus>{msg("cancel")}</button>
          <button id="confirm-action" value="confirm" class="danger">{confirmation().label}</button>
        </form>
      </dialog>
    )}
  </div>;
}
