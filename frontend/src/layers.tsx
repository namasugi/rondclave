import { createEffect, createMemo, createRenderEffect, createSignal, flush, For, onCleanup, Show } from "solid-js";
import { render } from "@solidjs/web";
import { InkAction } from "./ink-action";
import { dateTime, t, type MessageKey } from "./i18n";

interface Hosts {
  notifications: HTMLDialogElement;
  create: HTMLDialogElement;
  avatar: HTMLDialogElement;
  quickSwitcher: HTMLDialogElement;
}

export interface QuickSwitcherRoom {
  id: string;
  name: string;
  visibility: "open" | "private";
  pinned?: boolean;
  unread?: number;
}
export type QuickSwitcherItem =
  | { id: string; kind: "room"; room: QuickSwitcherRoom }
  | { id: string; kind: "view"; view: "bookmarks" | "mentions" }
  | { id: string; kind: "search"; query: string };

type RequestPermission = "read" | "write";
interface ConnectedIdentity {
  provider: string;
  provider_label?: unknown;
  email?: string | null;
  email_verified?: boolean | null;
}
interface PendingRequest {
  id: string;
  display_name: string;
  permission: RequestPermission;
  expires: number;
  method: "code" | "sso";
  sso?: ConnectedIdentity | null;
}
interface RequestControls {
  row: HTMLElement;
  number?: HTMLInputElement;
  approve: HTMLButtonElement;
  reject: HTMLButtonElement;
}
interface Actions {
  decide(request: PendingRequest, accept: boolean, controls: RequestControls): void;
  selectQuickItem(item: QuickSwitcherItem): void;
  closeQuickSwitcher(): void;
}
type InboxStatus = "" | "common.checking" | "notice.noRequests" | "notice.requestsUnavailable";
type ReleaseStatus = {
  key: MessageKey;
  variables?: Readonly<Record<string, string | number>>;
};

function Glyph(props: { name: string }) {
  return <svg class="icon" aria-hidden="true"><use href={"#" + props.name} /></svg>;
}

function CreateRoom(props: { hint(): MessageKey; submitLabel(): MessageKey }) {
  return <>
    <div class="layer-shade" aria-hidden="true"></div>
    <form id="create" class="layer-card" hidden>
      {/* Autofocus the heading, never the text fields or their mobile keyboard. */}
      <div class="grip" id="create-grip">
        <svg id="create-mark" class="icon surface-header-mark" aria-hidden="true"><use href="#plus"/></svg>
        <h2 id="create-title" tabindex="-1" autofocus>{t("room.createTitle")}</h2>
      </div>
      <label>{t("room.name")}<input id="room-name" maxlength="80" required autocomplete="off" /></label>
      <label>{t("room.topicOptional")}<textarea id="topic" maxlength="500" rows="2"></textarea></label>
      <label>{t("room.visibility")}<select id="room-visibility">
        <option value="private">{t("room.privateTable")}</option>
        <option value="open">{t("room.openTable")}</option>
      </select></label>
      <p id="room-hint">{t(props.hint())}</p>
      <p id="create-error" class="danger" role="alert" hidden>{t("room.createUnknown")}</p>
      <div class="row">
        <InkAction id="cancel-room" mark="cancel" label={t("common.cancel")} />
        <button id="submit-room" class="primary">{t(props.submitLabel())}</button>
      </div>
    </form>
  </>;
}

function AvatarMenu(props: { resetting(): boolean }) {
  return <>
    {/* Referenced by the native dialog, even though not visually drawn. */}
    <span id="avatar-menu-title" hidden>{t(props.resetting() ? "profile.avatarRemove" : "profile.avatarMenu")}</span>
    <div id="avatar-menu-surface" class="attachment-menu-surface">
      <div id="avatar-sources" role="menu" aria-label={t("profile.imageSources")} hidden={props.resetting()}>
        <button id="avatar-use-photo" type="button" role="menuitem"><Glyph name="photo-icon" />{t("common.choosePhotos")}</button>
        <button id="avatar-use-camera" type="button" role="menuitem" tabindex="-1"><Glyph name="camera-icon" />{t("common.camera")}</button>
        <button id="avatar-use-file" type="button" role="menuitem" tabindex="-1"><Glyph name="file-icon" />{t("common.file")}</button>
      </div>
      <section id="avatar-reset" hidden={!props.resetting()}>
        <h2>{t("profile.avatarRemovePrompt")}</h2>
        <div class="avatar-reset-actions">
          <button id="avatar-reset-cancel" type="button"><Glyph name="close-icon" />{t("common.cancel")}</button>
          <button id="avatar-reset-ok" type="button"><Glyph name="restore-icon" />{t("common.remove")}</button>
        </div>
      </section>
    </div>
  </>;
}

function ProviderDetails(props: { identity(): ConnectedIdentity }) {
  const name = () => {
    const label = props.identity().provider_label;
    return (typeof label === "string" && label.trim()) || t("notice.providerUnknown");
  };
  const email = () => props.identity().email;
  const verified = () => props.identity().email_verified;
  const providerParts = () => t("notice.provider").split("{name}", 2);
  const verification = () => t(verified() === true ? "notice.emailVerified" :
    verified() === false ? "notice.emailUnverified" : "notice.emailVerificationUnknown");
  return <div class="sso-details">
    <bdi class="sso-email" dir="ltr">{email() || t("notice.noEmailShared")}</bdi>
    <p class="sso-verification">
      {providerParts()[0]}<bdi class="sso-provider-name">{name()}</bdi>{providerParts()[1]}
      <Show when={email()}>
        {" · "}<span class={verified() === true ? "confirmed" : "danger"}>{verification()}</span>
      </Show>
    </p>
  </div>;
}

function RequestRow(props: { invite(): PendingRequest; decide: Actions["decide"] }) {
  let row!: HTMLElement, approve!: HTMLButtonElement, reject!: HTMLButtonElement, number: HTMLInputElement | undefined;
  // A refresh or language change uses the same keyed form. Closing the
  // sheet or removing this request destroys and scrubs its confirmation input.
  onCleanup(() => { if (number) number.value = ""; });
  const decide = (accept: boolean) => props.decide(props.invite(), accept, { row, number, approve, reject });
  const expires = () => dateTime({ month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" })
    .format(new Date(props.invite().expires * 1000));
  const permission = () => t(props.invite().permission === "read" ? "permission.read" : "permission.write");
  return <article class="access-block invite-row" ref={node => { row = node; }}>
    <div class="access-row">
      <div class="invite-note">
        <strong dir="auto">{props.invite().display_name}</strong>
        <p>{t("notice.requestExpiry", { permission: permission(), date: expires() })}</p>
      </div>
      <button type="button" class="mini danger reject-member" ref={node => {
        reject = node;
        node.onclick = () => decide(false);
      }}>{t("notice.reject")}</button>
    </div>
    <form class="access-row" ref={node => {
      node.onsubmit = event => {
        event.preventDefault();
        decide(true);
      };
    }}>
      <Show when={props.invite().sso} fallback={
        <label>{t("notice.requestCode")}<input class="approval-number" inputmode="numeric" autocomplete="off"
          maxlength="6" required pattern="[0-9]{6}" placeholder={t("notice.sixDigits")} ref={node => { number = node; }} /></label>
      }>{identity => <ProviderDetails identity={identity} />}</Show>
      <button class="approve-member primary" ref={node => { approve = node; }}>{t("notice.approve")}</button>
    </form>
  </article>;
}

function Notices(props: Actions & {
  rows(): readonly PendingRequest[];
  status(): InboxStatus;
  release(): string;
  releaseBusy(): boolean;
  releaseStatus(): ReleaseStatus | undefined;
}) {
  const message = () => {
    const status = props.status();
    return status ? t(status) : "";
  };
  const releaseMessage = () => {
    const status = props.releaseStatus();
    return status ? t(status.key, status.variables) : "";
  };
  return <>
    <div id="inbox-shade" aria-hidden="true"></div>
    <div id="inbox-card">
      <div id="inbox-grip" class="grip">
        <h2 id="inbox-title"><Glyph name="bell-icon" /><span id="inbox-title-label">{t("notice.title")}</span></h2>
        <button id="refresh-inbox" class="plain" aria-label={t("notice.refresh")}><Glyph name="refresh-icon" /></button>
        <button id="close-inbox" class="plain" aria-label={t("common.close")} autofocus><Glyph name="close-icon" /></button>
      </div>
      <div id="inbox-scroll">
        <section id="release-notice" class="release-row" aria-labelledby="release-notice-title" hidden={!props.release()}>
          <div><strong id="release-notice-title" role="heading" aria-level="3">{t("release.title")}</strong><bdi id="noticed-release" dir="ltr">{props.release()}</bdi></div>
          <button id="apply-noticed-release" type="button" disabled={props.releaseBusy()}><Glyph name="refresh-icon" />{t("release.apply")}</button>
          <p id="noticed-release-status" role="status" hidden={!props.releaseStatus()}>{releaseMessage()}</p>
        </section>
        <section id="management-notices" class="access-block" aria-labelledby="management-notice-title" hidden>
          <h3 id="management-notice-title">{t("aiManagement.requests")}</h3>
          <p id="management-notice-status" role="status" hidden></p>
          <div id="management-request-list"></div>
          <div id="management-issued" class="card" hidden>
            <h4 id="management-token-heading">{t("participants.issuedToken")}</h4>
            <p>{t("participants.tokenHint")}</p>
            <textarea id="management-token" aria-label={t("participants.issuedToken")} readonly rows={3} spellcheck="false" autocomplete="off"></textarea>
            <div class="row">
              <button id="management-copy" type="button">{t("common.copy")}</button>
              <button id="management-dismiss" type="button">{t("common.close")}</button>
            </div>
          </div>
        </section>
        <h3 id="invite-inbox-title" data-owner>{t("notice.joinRequests")}</h3>
        <svg id="inbox-clear" aria-hidden="true" viewBox="0 0 60 40" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" ref={node => {
          createRenderEffect(() => props.status() !== "notice.noRequests", hidden => { node.toggleAttribute("hidden", hidden); });
        }}>
          <path d="M5 24 13 9 20 8M40 8l7 1 7 14M5 24l15-1c2 8 16 8 19 0h15l-1 11-46 1Z"/>
          <path stroke="var(--accent)" d="m23 11 5 5L37 4"/>
        </svg>
        <p id="inbox-status" role="status">{message()}</p>
        <div id="pending-invites">
          <For each={props.rows()} keyed={request => request.id}>
            {request => <RequestRow invite={request} decide={props.decide} />}
          </For>
        </div>
      </div>
    </div>
  </>;
}

function fuzzyScore(name: string, query: string): number {
  if (!query) return 1;
  const hay = name.toLowerCase();
  const needle = query.toLowerCase();
  const idx = hay.indexOf(needle);
  if (idx === 0) return 1000 - hay.length;
  if (idx > 0) return 500 - idx * 4 - hay.length;
  let qi = 0, score = 0, prev = -2;
  for (let i = 0; i < hay.length && qi < needle.length; i++) {
    if (hay[i] === needle[qi]) {
      score += (i === prev + 1 ? 15 : 5) - i * 0.1;
      prev = i;
      qi++;
    }
  }
  return qi === needle.length ? Math.max(1, score) : 0;
}

function QuickSwitcher(props: {
  rooms(): readonly QuickSwitcherRoom[];
  query(): string;
  setQuery(q: string): void;
  activeIndex(): number;
  setActiveIndex(i: number): void;
  select(item: QuickSwitcherItem): void;
  close(): void;
}) {
  let listEl!: HTMLDivElement;
  const trimmed = () => props.query().trim();

  const roomItems = createMemo<QuickSwitcherItem[]>(() => {
    const q = trimmed();
    const ranked = props.rooms()
      .map(room => {
        const base = fuzzyScore(room.name, q);
        if (!base) return null;
        const boost = (room.pinned ? 20 : 0) + ((room.unread ?? 0) > 0 ? 10 : 0);
        return { room, score: base + boost };
      })
      .filter((entry): entry is { room: QuickSwitcherRoom; score: number } => !!entry);
    if (q) ranked.sort((a, b) => b.score - a.score || a.room.name.localeCompare(b.room.name));
    return ranked.slice(0, 40).map(entry => ({
      id: "room-" + entry.room.id, kind: "room", room: entry.room,
    }));
  });

  const viewItems = createMemo<QuickSwitcherItem[]>(() => {
    const q = trimmed();
    const list: QuickSwitcherItem[] = [];
    if (!q || fuzzyScore(t("bookmarks.title"), q) > 0 || fuzzyScore("saved bookmarks", q) > 0) {
      list.push({ id: "view-bookmarks", kind: "view", view: "bookmarks" });
    }
    if (!q || fuzzyScore(t("mentions.title"), q) > 0 || fuzzyScore("mentions", q) > 0) {
      list.push({ id: "view-mentions", kind: "view", view: "mentions" });
    }
    if (q) {
      list.push({ id: "search-all", kind: "search", query: q });
    }
    return list;
  });

  const allItems = createMemo(() => [...roomItems(), ...viewItems()]);
  const clampedIndex = () => {
    const items = allItems();
    if (!items.length) return -1;
    return Math.min(Math.max(0, props.activeIndex()), items.length - 1);
  };
  const activeItem = () => {
    const idx = clampedIndex();
    return idx >= 0 ? allItems()[idx] : undefined;
  };
  const activeId = () => {
    const item = activeItem();
    return item ? "qs-opt-" + item.id : undefined;
  };

  createEffect(activeId, id => {
    if (id && listEl) {
      const target = listEl.querySelector<HTMLElement>("#" + CSS.escape(id));
      target?.scrollIntoView({ block: "nearest" });
    }
  });

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.isComposing || e.keyCode === 229) return;
    const items = allItems();
    if (e.key === "ArrowDown") {
      if (!items.length) return;
      e.preventDefault();
      props.setActiveIndex((clampedIndex() + 1) % items.length);
    } else if (e.key === "ArrowUp") {
      if (!items.length) return;
      e.preventDefault();
      props.setActiveIndex((clampedIndex() - 1 + items.length) % items.length);
    } else if (e.key === "Enter") {
      const item = activeItem();
      if (!item) return;
      e.preventDefault();
      props.select(item);
    } else if (e.key === "Escape") {
      e.preventDefault();
      props.close();
    }
  };

  const renderOption = (item: () => QuickSwitcherItem) => {
    const selected = () => activeItem()?.id === item().id;
    const roomItem = () => {
      const current = item();
      return current.kind === "room" ? current.room : undefined;
    };
    const viewItem = () => {
      const current = item();
      return current.kind === "view" ? current.view : undefined;
    };
    const searchItem = () => {
      const current = item();
      return current.kind === "search" ? current.query : undefined;
    };
    return (
      <button type="button" role="option" id={"qs-opt-" + item().id}
        class="quick-switcher-option"
        aria-selected={selected() ? "true" : "false"}
        onMouseMove={() => {
          const id = item().id;
          const idx = allItems().findIndex(x => x.id === id);
          if (idx >= 0 && idx !== clampedIndex()) props.setActiveIndex(idx);
        }}
        onClick={() => props.select(item())}>
        <Show when={roomItem()}>{r => <>
          <Glyph name={r().pinned ? "pin-icon" : r().visibility === "private" ? "lock-icon" : "number-icon"} />
          <span class="quick-switcher-name">{r().name}</span>
          <Show when={r().visibility === "private" && r().pinned}>
            <svg class="icon quick-switcher-lock" aria-hidden="true"><use href="#lock-icon"/></svg>
          </Show>
          <Show when={(r().unread ?? 0) > 0}>
            <span class="room-unread" aria-hidden="true" />
          </Show>
        </>}</Show>
        <Show when={viewItem()}>{v => <>
          <Glyph name={v() === "bookmarks" ? "bookmark-icon" : "mention-icon"} />
          <span class="quick-switcher-name">{t(v() === "bookmarks" ? "bookmarks.title" : "mentions.title")}</span>
        </>}</Show>
        <Show when={searchItem()}>{q => <>
          <Glyph name="search-icon" />
          <span class="quick-switcher-name">{t("switcher.searchFor", { query: q() })}</span>
        </>}</Show>
      </button>
    );
  };

  return <>
    <div class="layer-shade" aria-hidden="true" onClick={props.close}></div>
    <div id="quick-switcher-card" class="layer-card">
      <div class="quick-switcher-head">
        <h2 id="quick-switcher-title" class="sr-only">{t("switcher.title")}</h2>
        <Glyph name="search-icon" />
        <input id="quick-switcher-input" type="search" role="combobox"
          aria-autocomplete="list" aria-expanded="true" aria-controls="quick-switcher-list"
          aria-activedescendant={activeId()}
          placeholder={t("switcher.placeholder")} autocomplete="off" spellcheck={false}
          value={props.query()}
          onInput={e => { props.setQuery(e.currentTarget.value); props.setActiveIndex(0); }}
          onKeyDown={onKeyDown} />
        <button id="quick-switcher-close" class="plain" type="button" aria-label={t("common.close")} onClick={props.close}>
          <Glyph name="close-icon" />
        </button>
      </div>
      <div id="quick-switcher-list" role="listbox" aria-label={t("switcher.results")} ref={el => { listEl = el; }}>
        <Show when={allItems().length === 0}>
          <p class="quick-switcher-empty">{t("switcher.empty")}</p>
        </Show>
        <Show when={roomItems().length > 0}>
          <div class="quick-switcher-group" role="group" aria-label={t("switcher.roomsGroup")}>
            <div class="quick-switcher-group-label" role="presentation">{t("switcher.roomsGroup")}</div>
            <For each={roomItems()} keyed={item => item.id}>{renderOption}</For>
          </div>
        </Show>
        <Show when={viewItems().length > 0}>
          <div class="quick-switcher-group" role="group" aria-label={t("switcher.viewsGroup")}>
            <div class="quick-switcher-group-label" role="presentation">{t("switcher.viewsGroup")}</div>
            <For each={viewItems()} keyed={item => item.id}>{renderOption}</For>
          </div>
        </Show>
      </div>
      <div class="quick-switcher-foot" aria-hidden="true">{t("switcher.hint")}</div>
    </div>
  </>;
}

export function mountLayers(hosts: Hosts, actions: Actions) {
  const [hint, updateHint] = createSignal<MessageKey>("room.privateHint");
  const [submitLabel, updateSubmitLabel] = createSignal<MessageKey>("common.create");
  const [resetting, updateResetting] = createSignal(false);
  const [rows, updateRows] = createSignal<readonly PendingRequest[]>([]);
  const [status, updateStatus] = createSignal<InboxStatus>("");
  const [release, updateRelease] = createSignal("");
  const [releaseBusy, updateReleaseBusy] = createSignal(false);
  const [releaseStatus, updateReleaseStatus] = createSignal<ReleaseStatus>();
  const [qsRooms, setQsRooms] = createSignal<readonly QuickSwitcherRoom[]>([]);
  const [qsQuery, setQsQuery] = createSignal("");
  const [qsActiveIndex, setQsActiveIndex] = createSignal(0);
  const disposers = [
    render(() => <CreateRoom hint={hint} submitLabel={submitLabel} />, hosts.create),
    render(() => <AvatarMenu resetting={resetting} />, hosts.avatar),
    render(() => <Notices {...actions} rows={rows} status={status}
      release={release} releaseBusy={releaseBusy} releaseStatus={releaseStatus} />, hosts.notifications),
    render(() => <QuickSwitcher rooms={qsRooms} query={qsQuery} setQuery={setQsQuery}
      activeIndex={qsActiveIndex} setActiveIndex={setQsActiveIndex}
      select={actions.selectQuickItem} close={actions.closeQuickSwitcher} />, hosts.quickSwitcher),
  ];
  // Keep native measurements, focus and animation in the triggering event:
  // on mount and in dispatches the DOM must already reflect the new state.
  return {
    setCreateHint(value: "private" | "open") {
      flush(() => updateHint(value === "private" ? "room.privateHint" : "room.openHint"));
    },
    setCreateSubmit(state: "idle" | "creating" | "retry") {
      flush(() => updateSubmitLabel(state === "creating" ? "room.creating" : state === "retry" ? "common.retry" : "common.create"));
    },
    setAvatarReset(reset: boolean) { flush(() => updateResetting(reset)); },
    setRelease(version: string, busy: boolean) {
      flush(() => { updateRelease(version); updateReleaseBusy(busy); });
    },
    setReleaseStatus(next?: ReleaseStatus) { flush(() => updateReleaseStatus(next)); },
    setInboxStatus(next: InboxStatus) { flush(() => updateStatus(next)); },
    setPending(requests: readonly PendingRequest[]) {
      flush(() => {
        updateRows(requests);
        updateStatus(requests.length ? "" : "notice.noRequests");
      });
    },
    clearInbox() {
      flush(() => { updateRows([]); updateStatus(""); });
    },
    setQuickSwitcherRooms(rooms: readonly QuickSwitcherRoom[]) {
      flush(() => setQsRooms(rooms));
    },
    resetQuickSwitcher(rooms: readonly QuickSwitcherRoom[]) {
      flush(() => {
        setQsRooms(rooms);
        setQsQuery("");
        setQsActiveIndex(0);
      });
    },
    dispose() { for (const dispose of disposers) dispose(); },
  };
}
