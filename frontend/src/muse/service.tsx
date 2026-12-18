import { createMemo, createSignal, flush, For, createEffect, onCleanup } from "solid-js";
import { render } from "@solidjs/web";
import { connectionSteps, roomSteps, type RoomHandoff } from "./instructions";
import { chatId, codeOf, ExpiryOptions, lifecycle, lockEnabled, loginErrors,
  ownerRequest, passkey, readErrors, revision } from "./shared";
import { locale, msg } from "./copy";

const regular = document.documentElement.dataset.museConnector === "regular";
const wakeMode = regular ? document.documentElement.dataset.museWake : undefined;
const autoWake = wakeMode === "normal" || wakeMode === "lazy";
const base = regular ? "/connectors/muse/regular/v2/owner/" : "/connectors/muse/v2/owner/";
const keyFormat = /^rms1_[a-f0-9]{64}$/;
const delay = [450, 900, 1_600];
const readiness = {
  ready: () => "",
  grant_missing: () => msg("grantInSettings"),
  agent_unavailable: () => msg("agentMissing"),
  notify_mode: () => msg("pollMode"),
  legacy_active: () => msg("legacyActive"),
  scope_changed: () => msg("scopeChanged"),
};

type Room = {
  room_id: string; room_name: string; permission: "read" | "write";
  subscribed: boolean; bound: boolean; allow_reply: boolean; allow_actions: boolean;
};
type State = {
  readiness: keyof typeof readiness; active: boolean; version: string; registered: boolean;
  expires: number | null; has_more: boolean; rows: Room[]; agent_name?: string;
};
type Feedback = {message: string; error?: boolean};
type Draft = {id: string; chat: string};

const issueAllowed = (state: State | undefined) =>
  state?.readiness === "ready" || state?.readiness === "grant_missing";

function validate(data: State) {
  if (!Object.hasOwn(readiness, data.readiness) || typeof data.version !== "string" || !revision.test(data.version) ||
      [data.active, data.registered, data.has_more].some(flag => typeof flag !== "boolean") ||
      !Array.isArray(data.rows) || data.rows.length > 128 ||
      (data.expires !== null && (!Number.isSafeInteger(data.expires) || data.expires <= 0 || data.expires > 8e12)) ||
      (data.active && (!data.expires || !data.registered)) ||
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

function Service() {
  const [view, setView] = createSignal<State>();
  const [pending, setPending] = createSignal(false);
  const [copying, setCopying] = createSignal(false);
  const [fault, setFault] = createSignal("");
  const [notice, setNotice] = createSignal<Feedback>({message: ""});
  const [keyFeedback, setKeyFeedback] = createSignal<Feedback>({message: ""});
  const [roomFeedback, setRoomFeedback] = createSignal<Feedback>({message: ""});
  const [showKey, setShowKey] = createSignal(false);
  const [roomId, setRoomId] = createSignal("");
  const [chat, setChat] = createSignal("");
  const [ttl, setTtl] = createSignal("604800");
  const [reply, setReply] = createSignal(false);
  const [actions, setActions] = createSignal(false);
  const [canCopyRoom, setCanCopyRoom] = createSignal(false);
  const [confirmation, setConfirmation] = createSignal({title: "", message: "", label: ""});

  let dialog!: HTMLDialogElement;
  let chatField!: HTMLInputElement;
  // The screen credential, raw key, and handoff identifiers are not reactive
  // markup or browser storage. Only their availability is represented there.
  let screen = "", needScreen = false, generation = 0, refreshWhenIdle = false;
  let credentialRequest: AbortController | undefined;
  let freshKey = "";
  let roomHandoff: RoomHandoff | undefined;
  type Target = "notice" | "key" | "room";
  const offer = (target: Target, message: string, error = false) =>
    (target === "notice" ? setNotice : target === "key" ? setKeyFeedback : setRoomFeedback)({message, error});
  const current = (stamp: number) => stamp === generation && !document.hidden;
  const locked = () => pending() || copying();
  const row = () => view()?.rows.find(item => item.room_id === roomId());
  const request = ownerRequest(() => screen, 2);
  const send = <T,>(op: string, args: Record<string, unknown>, timeout?: number) =>
    request<T>(base + op, args, timeout);

  const theme = matchMedia("(prefers-color-scheme: dark)");
  const applyTheme = () => {
    let choice;
    try { choice = localStorage.getItem("rondclave.theme"); } catch { /* use the OS preference */ }
    document.documentElement.dataset.theme =
      choice === "dark" || choice === "light" ? choice : theme.matches ? "dark" : "light";
  };
  const storage = (event: StorageEvent) => {
    if (event.key === null || event.key === "rondclave.theme") applyTheme();
  };
  theme.addEventListener("change", applyTheme);
  addEventListener("storage", storage);
  onCleanup(() => {
    theme.removeEventListener("change", applyTheme);
    removeEventListener("storage", storage);
    credentialRequest?.abort();
  });
  applyTheme();

  const rows = createMemo(() => {
    const items = view()?.rows ?? [];
    const counts = new Map<string, number>();
    for (const item of items) counts.set(item.room_name, (counts.get(item.room_name) || 0) + 1);
    return items.map(item => ({item, label: (counts.get(item.room_name) ?? 0) > 1
      ? item.room_name + " · " + item.room_id.slice(-8) : item.room_name}));
  });
  const links = createMemo(() => rows().filter(({item}) => item.bound));
  const date = createMemo(() => view()?.expires ? new Date(view()!.expires! * 1_000) : undefined);

  // Retry only status. A lost mutation response is not proof of no change.
  async function load(stamp: number) {
    for (let i = 0; current(stamp); ++i) {
      try { return validate(await send<State>("status", {}, 2_000)); }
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

  function showState(next?: State, draft?: Draft) {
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
    if (code === "SCREEN_LOCKED") needScreen = true;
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
    const fallback = mutation ? msg("unverifiedMutation") :
      msg("loadFailed");
    offer("notice", Object.hasOwn(messages, code) ? messages[code]() : fallback, true);
  }

  function settle() {
    flush(() => setPending(false));
    if (refreshWhenIdle && !copying() && !document.hidden) {
      refreshWhenIdle = false;
      if (!loginErrors.has(fault())) void refresh();
    }
  }

  async function refresh() {
    if (document.hidden) return;
    if (locked()) { refreshWhenIdle = true; return; }
    const stamp = generation;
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

  async function mutate<T>(
    op: string, args: Record<string, unknown>, then: (result: T, next: State) => void, draft?: Draft,
  ) {
    const existing = view();
    if (locked() || !existing || document.hidden) return;
    const stamp = generation;
    setPending(true);
    setFault("");
    forget();
    try {
      const result = await send<T>(op, {...args, expected_version: existing.version});
      if (!current(stamp)) return;
      const next = await load(stamp);
      if (!next || !current(stamp)) return;
      showState(next, draft);
      then(result, next);
      offer("notice", "");
    } catch (error) {
      if (current(stamp)) fail(error, true);
    } finally { settle(); }
  }

  function invalidatePage() {
    ++generation;
    credentialRequest?.abort();
    screen = "";
    // Clear the underlying reactive DOM, not just hide it on BFCache entry.
    flush(() => {
      forget();
      showState();
      if (dialog.open) dialog.close("cancel");
      if (lockEnabled() || needScreen) {
        setFault("SCREEN_LOCKED");
        offer("notice", msg("screenLocked"));
      } else {
        setFault("");
        offer("notice", "");
      }
    });
  }

  lifecycle(invalidatePage, () => { if (!loginErrors.has(fault())) void refresh(); });

  async function confirmChange(title: string, message: string, label: string) {
    if (typeof dialog.showModal !== "function") return window.confirm(title + "\n" + message);
    if (dialog.open) return false;
    dialog.returnValue = "cancel";
    flush(() => setConfirmation({title, message, label}));
    const closed = new Promise(resolve => dialog.addEventListener("close", () =>
      resolve(dialog.returnValue === "confirm"), {once: true}));
    dialog.showModal();
    return closed;
  }

  async function issue(event: SubmitEvent) {
    event.preventDefault();
    const combined = autoWake && (event.submitter?.id !== "rotate-key");
    const existing = view();
    if (locked() || !existing || !issueAllowed(existing)) return;
    const ttl_s = Number(ttl());
    if (!combined && existing.registered && !await confirmChange(
      msg("replaceConfirm"),
      msg("replaceImpact"),
      msg("replace"))) return;
    if (view() !== existing) return;
    void mutate<{key?: string; expires: number; version?: string; wake_registered?: boolean; reused?: boolean}>(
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

  async function removeRoom(item: Room, label: string) {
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
    if (!text || locked() || document.hidden) return;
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
    if (locked() || document.hidden) return;
    const stamp = generation;
    setPending(true);
    offer("notice", msg("verifying"));
    const controller = new AbortController();
    credentialRequest = controller;
    try {
      const checked = await passkey(request, () => current(stamp), () => lockEnabled() || needScreen, controller.signal);
      if (checked === undefined) return;
      screen = checked;
      setFault("");
      const next = await load(stamp);
      if (next && current(stamp)) { showState(next); offer("notice", ""); }
    } catch (error) {
      if (!current(stamp)) return;
      if (fault() === "" || loginErrors.has(codeOf(error))) fail(error);
      else offer("notice", msg("passkeyFailed"), true);
    } finally {
      credentialRequest = undefined;
      settle();
    }
  }

  const title = () => msg("serviceTitle");
  const keyState = () => view()?.active ? msg("keyActive") : !view()?.registered ? msg("noKey") :
    issueAllowed(view()) && view()?.expires ? msg("expired") : msg("inactive");
  const roomHelp = () => {
    const state = view();
    return !state ? "" : readiness[state.readiness]() || (!state.active
      ? msg("keyRequired")
      : !state.rows.length ? msg("roomsAccessible") : "");
  };
  const bindLabel = () => row()?.bound ? msg("save") : actions()
    ? msg("linkWrite")
    : reply() ? msg("linkReply") : msg("linkRead");
  const countLabel = () => {
    const count = new Intl.NumberFormat(locale()).format(links().length);
    return (view()?.has_more ? msg("countShown", {count})
      : links().length === 1 ? msg("oneRoom", {count}) : msg("manyRooms", {count}));
  };

  createEffect(locale, language => {
    document.documentElement.lang = language;
    document.title = title() + " · Rondclave";
  });
  createEffect(() => undefined, () => {
    void refresh();
  });

  return <>
    <header>
      <a class="back" href="/"><svg viewBox="0 0 24 24" aria-hidden="true"><use href="/ink-icons.svg#back-icon"/></svg>Rondclave</a>
      <h1>{title()}</h1>
    </header>
    <div class="actions problems">
      <button type="button" id="reauth" class="primary" hidden={!loginErrors.has(fault())}
        disabled={locked()} onClick={verify}>{msg("verify")}</button>
      <button type="button" id="retry" hidden={!fault() || loginErrors.has(fault())}
        disabled={locked()} onClick={refresh}>{msg("reload")}</button>
    </div>
    <Status id="notice" class="notice" value={notice()}/>
    <div id="settings" hidden={!view()}>
      <section aria-labelledby="connection-title">
        <div class="heading">
          <h2 id="connection-title">{msg("connector")}</h2>
          <span id="key-state" class="chip" data-active={String(!!view()?.active)}>{keyState()}</span>
        </div>
        <p id="agent-name" class="hint">{typeof view()?.agent_name === "string" ? view()?.agent_name : ""}</p>
        <p class="hint">{msg(autoWake ? "museRegistrationHint" : "sharedKey")}</p>
        <a id="legacy-setup" href="/connectors/muse/setup" class="text-link" hidden={view()?.readiness !== "legacy_active"}>
          {msg("openLegacy")}
        </a>
        <p id="key-expiry" class="expiry" hidden={!date()}>
          <span>{msg("expires")}</span>{" "}
          <time datetime={date()?.toISOString()}>{date() && new Intl.DateTimeFormat(locale(), {dateStyle: "medium", timeStyle: "short"}).format(date())}</time>
        </p>
        <div class="actions">
          <button type="button" id="setup-steps" class="text-button" aria-describedby="setup-hint"
            disabled={!issueAllowed(view()) || locked()} onClick={() => {
            if (issueAllowed(view())) void copy(connectionSteps(wakeMode, regular), "key", msg("setupInstructionsCopied"));
          }}>{msg("setupInstructions")}</button>
        </div>
        <p id="setup-hint" class="sr-only">{msg("instructionsNoKey")}</p>
        <form id="key-form" autocomplete="off" onSubmit={issue}>
          <label for="key-ttl">{msg("validity")}</label>
          <div class="actions">
            <select id="key-ttl" disabled={!issueAllowed(view()) || locked()} onChange={event => setTtl(event.currentTarget.value)}>
              <ExpiryOptions hour={msg("hour")} day={msg("day")} week={msg("week")} selected={ttl()}/>
            </select>
            <button id="issue-key" class="primary" disabled={!issueAllowed(view()) || locked()}>
              {autoWake ? (view()?.active ? msg("registerMuse") : view()?.registered ? msg("renewMuse") : msg("registerMuse"))
                : view()?.registered ? msg("replaceKey") : msg("issueKey")}
            </button>
            {autoWake && <button id="rotate-key" class="text-button" hidden={!view()?.active || !issueAllowed(view())}
              disabled={!view()?.active || !issueAllowed(view()) || locked()}>{msg("replaceKey")}</button>}
            <button type="button" id="revoke-key" class="danger text-button" hidden={!view()?.registered}
              disabled={!view()?.registered || locked()} onClick={revoke}>{msg("revokeKey")}</button>
          </div>
        </form>
        <div id="handoff" class="callout" hidden={!showKey()}>
          <button type="button" id="copy-key" class="primary" disabled={locked() || !showKey()}
            onClick={() => void copy(freshKey, "key", msg("serviceKeyCopied"), true)}>
            {msg("copyKey")}
          </button>
          <p>{msg("protectedFormOnly")}</p>
        </div>
        <Status id="key-feedback" class="feedback" value={keyFeedback()}/>
      </section>
      <section aria-labelledby="rooms-title">
        <div class="heading">
          <h2 id="rooms-title">{msg("linkedRooms")}</h2>
          <span id="room-count" class="chip">{countLabel()}</span>
        </div>
        <p id="room-empty" class="hint" hidden={links().length !== 0}>{msg("noLinkedRooms")}</p>
        <ul id="room-links" class="rooms" aria-label={msg("linkedRooms")} hidden={links().length === 0}>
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
        <p id="room-help" class="hint">{roomHelp()}</p>
        <button type="button" id="refresh-rooms" class="text-button" hidden={view()?.readiness !== "grant_missing"}
          disabled={locked() || showKey()} onClick={() => { if (!freshKey) void refresh(); }}>{msg("reloadPermissions")}</button>
        <p id="room-limit" class="hint" hidden={!view()?.has_more}>{msg("roomLimit")}</p>
        <form id="room-form" autocomplete="off" hidden={!view()?.active || !issueAllowed(view()) || !rows().length} onSubmit={bind}>
          <label for="room">{msg("room")}</label>
          <select id="room" required disabled={locked()} onChange={event => selectRoom(event.currentTarget.value)}>
            <option value="" selected={!roomId()}>{msg("chooseRoom")}</option>
            <For each={rows()}>{({item, label}) => <option value={item.room_id} selected={roomId() === item.room_id}>{label}</option>}</For>
          </select>
          <label for="chat">{msg("chatUrl")}</label>
          <input ref={chatField} id="chat" type="text" inputmode="url" dir="ltr" spellcheck={false} autocapitalize="off"
            autocorrect="off" autocomplete="off" maxlength={160} required
            placeholder="https://muse.ai/thread/…" aria-describedby="binding-hint" disabled={locked() || !row()}
            value={chat()} onInput={event => { setChat(event.currentTarget.value); changedRoomDraft(); }}/>
          <p id="binding-hint" class="hint" hidden={!row()}>{row()?.bound
            ? msg("useLinkedChat")
            : row() ? msg("afterBinding") : ""}</p>
          <label for="allow-reply" class="choice">
            <input id="allow-reply" type="checkbox" disabled={locked() || row()?.permission !== "write"} checked={reply()}
              onInput={event => { const next = event.currentTarget.checked; setReply(next); if (!next) setActions(false); changedRoomDraft(); }}/>
            <span>{msg("allowReplies")}</span>
          </label>
          <label for="allow-actions" class="choice">
            <input id="allow-actions" type="checkbox" disabled={locked() || !reply()} checked={actions()}
              onInput={event => { setActions(event.currentTarget.checked); changedRoomDraft(); }}/>
            <span>{msg("allowActions")}</span>
          </label>
          <div class="actions">
            <button id="bind-room" class="primary" disabled={locked() || !view()?.active || !issueAllowed(view()) || !row() || !chat().trim()}>{bindLabel()}</button>
          </div>
        </form>
        <div id="room-handoff" class="callout" hidden={!canCopyRoom()}>
          <button type="button" id="room-steps" class="text-button" disabled={locked() || !canCopyRoom()} onClick={() => {
            if (roomHandoff) void copy(roomSteps(roomHandoff, regular), "room",
              msg("roomInstructionsCopied"));
          }}>{msg("copyRoomInstructions")}</button>
          <p>{msg("pasteLinkedChat")}</p>
        </div>
        <Status id="room-feedback" class="feedback" value={roomFeedback()}/>
      </section>
    </div>
    <dialog ref={dialog} id="confirm" aria-labelledby="confirm-title" aria-describedby="confirm-message">
      <h2 id="confirm-title">{confirmation().title}</h2>
      <p id="confirm-message">{confirmation().message}</p>
      <form method="dialog" class="actions">
        <button value="cancel" autofocus>{msg("cancel")}</button>
        <button id="confirm-action" value="confirm" class="danger">{confirmation().label}</button>
      </form>
    </dialog>
  </>;
}

const host = document.querySelector("main");
if (host) {
  const fallback = [...host.childNodes];
  host.replaceChildren();
  try { render(() => <Service/>, host); } catch (error) { host.replaceChildren(...fallback); throw error; }
}
