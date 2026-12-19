import { createRenderEffect, createSignal, flush, For, Show } from "solid-js";
import { render } from "@solidjs/web";
import { locale, number, quantity, t, type MessageKey } from "./i18n";

import { noticeSummary, type NoticeBadge } from "./chat-shell";

export interface PostingControl {
  owner: boolean;
  known: boolean;
  resume: boolean;
  paused: boolean;
  action: MessageKey;
  status: MessageKey;
}

interface Room {
  id: string;
  name: string;
  visibility: "open" | "private";
  pinned?: boolean;
  unread?: number;
}

interface RoomRow {
  room: Room;
  readOnly: boolean;
  ink?: string;
  hasNeighbor: boolean;
  hasMenu: boolean;
}

interface SidebarActions {
  openRoom(label: HTMLElement, id: string): void;
  openMenu(button: HTMLButtonElement, id: string): void;
  openBookmarks(): void;
  openMentions(): void;
}

function RoomTile(props: SidebarActions & { row: () => RoomRow; index: () => number }) {
  const room = () => props.row().room;
  const title = () => t(props.row().readOnly ? "sidebar.roomReadOnlyLabel" : "sidebar.roomLabel", {
    scope: t(room().visibility === "private" ? "room.private" : "room.open"), name: room().name,
  });
  const labelText = () => [title(), room().pinned && t("sidebar.pinned"),
    room().unread && quantity("sidebar.unread", room().unread!)].filter(Boolean)
    .join(locale() === "ja" ? "・" : " · ");

  let label!: HTMLSpanElement;
  return (
    <div class="room-tile" data-room-id={room().id}>
      <button class="room-link" type="button" title={title()} aria-label={labelText()}
        data-visibility={room().visibility} data-pinned={room().pinned === true ? "" : undefined}
        aria-current={props.row().ink ? "page" : undefined}
        aria-keyshortcuts={props.row().hasNeighbor ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
        ref={button => { button.onclick = () => props.openRoom(label, room().id); }}>
        <span class="folio" aria-hidden="true">
          <Show when={room().pinned === true} fallback={String(props.index() + 1).padStart(2, "0")}>
            <svg class="icon" aria-hidden="true"><use href="#pin-icon" /></svg>
          </Show>
        </span>
        <span class="room-name" ref={label}>
          {room().name}
          <Show when={props.row().ink}>
            <svg class="selected-stroke" aria-hidden="true"><use href={"#" + props.row().ink} /></svg>
          </Show>
        </span>
        <Show when={room().visibility === "private"}>
          <svg class="icon" aria-hidden="true"><use href="#lock-icon" /></svg>
        </Show>
        <Show when={(room().unread ?? 0) > 0}>
          <span class="room-unread" aria-hidden="true" />
        </Show>
      </button>
      <Show when={props.row().hasMenu}>
        <button class="plain room-more room-action-access" type="button" data-room-action={room().id}
          aria-label={t("room.namedActions", { name: room().name })} aria-haspopup="dialog" aria-controls="room-actions"
          ref={button => { button.onclick = () => props.openMenu(button, room().id); }}>{t("room.actions")}</button>
      </Show>
    </div>
  );
}

function Sidebar(props: { rows(): readonly RoomRow[]; actions: SidebarActions;
  badge(): NoticeBadge; control(): PostingControl | undefined; searchOpen(): boolean; activePage(): string }) {
  return (
    <>
        <header class="sidebar-head" tabindex={-1}>
          <div class="sidebar-top floating-header">
            <button class="brand" id="home" aria-label={t("sidebar.home")}><img src="/logo.svg" width={36} height={36} alt="" /><svg class="wordmark" aria-hidden="true"><use href="#wordmark"/></svg></button>
            <div class="floating-header-tools">
              <button id="bell" class="plain float-control" type="button" hidden={!props.badge().owner && !props.badge().update} aria-haspopup="dialog" aria-controls="notifications"
                aria-label={noticeSummary("notice.title", props.badge())} title={noticeSummary("notice.title", props.badge())}>
                <svg class="icon" aria-hidden="true"><use href="#bell-icon"/></svg>
                <span id="pending-count" hidden={!props.badge().pending} aria-hidden="true">{props.badge().pending ? number(props.badge().pending) : ""}</span>
                <span id="update-dot" hidden={!props.badge().update || !!props.badge().pending} aria-hidden="true"></span>
              </button>
              <button id="refresh" class="plain float-control" type="button" aria-label={t("common.refresh")} title={t("common.refresh")}><svg class="icon" aria-hidden="true"><use href="#refresh-icon"/></svg></button>
              <button id="drawer-fold" class="plain float-control" type="button" aria-label={t("sidebar.close")} title={t("sidebar.close")}><svg class="icon" aria-hidden="true"><use href="#fold-icon"/></svg></button>
            </div>
          </div>
          <div class="sidebar-status">
            <span id="status" role="status" class={!props.control()?.known ? "unknown" : props.control()?.paused ? "paused" : undefined}>
              {props.control() ? props.control()!.known && !props.control()!.owner
                ? t("control.aiState", { state: t(props.control()!.status) }) : t(props.control()!.status) : ""}
            </span>
            <button id="control" data-owner disabled class={props.control()?.resume ? "resume" : undefined}>
              <svg class="icon" aria-hidden="true"><use href={props.control()?.resume ? "#play-icon" : "#pause-icon"} /></svg>
              {t(props.control()?.action ?? "control.pause")}
            </button>
          </div>
        </header>
        <div class="sidebar-body">
          <nav id="sidebar-views" aria-label={t("sidebar.views")}>
            <button id="open-bookmarks" class="sidebar-view-btn" type="button"
              aria-current={props.activePage() === "bookmarks" ? "page" : undefined}
              onClick={() => props.actions.openBookmarks()}>
              <svg class="icon" aria-hidden="true"><use href="#bookmark-icon"/></svg>
              <span>{t("bookmarks.short")}</span>
            </button>
            <button id="open-mentions" class="sidebar-view-btn" type="button"
              aria-current={props.activePage() === "mentions" ? "page" : undefined}
              onClick={() => props.actions.openMentions()}>
              <svg class="icon" aria-hidden="true"><use href="#mention-icon"/></svg>
              <span>{t("mentions.short")}</span>
            </button>
          </nav>
          <div class="row room-label">
            <h2>{t("common.room")} <span id="room-count">{number(props.rows().length)}</span></h2>
          </div>
          <div id="rooms" aria-label={t("sidebar.rooms")}>
            <Show when={props.rows().length === 0}>
              <p>{t("sidebar.empty")}</p>
            </Show>
            <For each={props.rows()} keyed={row => row.room.id}>
              {(row, index) => <RoomTile row={row} index={index} {...props.actions} />}
            </For>
          </div>
          <div id="sidebar-results" aria-label={t("sidebar.resultsLabel")} hidden></div>
        </div>
        <footer class="sidebar-footer">
          <div id="sidebar-tools" role="group" aria-label={t("sidebar.controls")}>
            <button id="sidebar-search-toggle" class="plain" type="button" aria-label={t(props.searchOpen() ? "sidebar.closeSearch" : "common.search")} title={t(props.searchOpen() ? "sidebar.closeSearch" : "sidebar.searchShortcut")} aria-keyshortcuts="Meta+K Control+K" aria-controls="sidebar-search" aria-expanded={props.searchOpen() ? "true" : "false"}><svg class="icon" aria-hidden="true"><use href="#search-icon"/></svg></button>
            <div id="sidebar-search" inert={!props.searchOpen()}>
              <form id="filter-form" role="search">
                <input id="filter" type="search" aria-label={t("sidebar.searchLabel")} placeholder={t("common.search")} maxlength={100} autocomplete="off" spellcheck="false" enterkeyhint="search" />
              </form>
            </div>
            <button id="sidebar-manage" class="plain" type="button" aria-controls="management" aria-haspopup="dialog" data-open="settings" aria-label={t("settings.title")} title={t("settings.title")}><svg class="icon" aria-hidden="true"><use href="#options"/></svg></button>
            <button id="add-room" class="plain" type="button" aria-label={t("room.create")} title={t("room.create")} aria-controls="create-dialog" aria-haspopup="dialog" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#plus"/></svg></button>
          </div>
        </footer>
    </>
  );
}

export function mountSidebar(host: HTMLElement, drawer: HTMLDialogElement, actions: SidebarActions) {
  const [rows, setRows] = createSignal<readonly RoomRow[]>([]);
  const [badge, setBadge] = createSignal<NoticeBadge>({ pending: 0, update: false, owner: false });
  const [control, setControl] = createSignal<PostingControl>();
  const [searchOpen, setSearchOpen] = createSignal(false);
  const [activePage, setActivePage] = createSignal("welcome");
  const dispose = render(() => {
    createRenderEffect(() => t("sidebar.label"), label => {
      host.setAttribute("aria-label", label);
      drawer.setAttribute("aria-label", label);
    });
    return <Sidebar rows={rows} actions={actions} badge={badge} control={control} searchOpen={searchOpen} activePage={activePage} />;
  }, host);
  return {
    setSearchOpen(next: boolean) { flush(() => setSearchOpen(next)); },
    setActivePage(next: string) { flush(() => setActivePage(next)); },
    setBadge(next: NoticeBadge) { flush(() => setBadge(next)); },
    setControl(next?: PostingControl) { flush(() => setControl(next)); },
    update(next: readonly RoomRow[]) { flush(() => setRows(next)); },
    markCurrent(id: string, ink: string) {
      flush(() => setRows(previous => previous.map(row => row.room.id === id ? { ...row, ink } : row)));
    },
    dispose,
  };
}
