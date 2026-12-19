import { createSignal, flush } from "solid-js";
import { render } from "@solidjs/web";
import { locale, number, quantity, t } from "./i18n";
import { Composer, blankComposer, type ComposerState } from "./composer";

export interface NoticeBadge {
  pending: number;
  update: boolean;
  owner: boolean;
}
export function noticeSummary(key: "notice.title" | "sidebar.open", badge: NoticeBadge) {
  return [t(key), badge.pending ? quantity("notice.pendingCount", badge.pending) : "",
    badge.update ? t("release.available") : ""].filter(Boolean).join(locale() === "ja" ? "・" : " · ");
}

type Access = "writer" | "reader" | "archive";
type Page = "welcome" | "room" | "search" | "bookmarks" | "mentions";

function ChatShell(props: { page(): Page; composer(): ComposerState; access(): Access; badge(): NoticeBadge; pinnedCount(): number }) {
  return (
    <>
        <button id="open-drawer" class="plain float-control float-start" type="button" aria-label={noticeSummary("sidebar.open", props.badge())} title={t("sidebar.open")}
          data-pending={props.badge().pending || props.badge().update ? "" : undefined} aria-controls="room-drawer" aria-haspopup="dialog" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#sidebar-icon"/></svg></button>
        <button id="archive-return" class="plain float-control float-start" type="button" aria-label={t("archive.back")} title={t("archive.back")} hidden><svg class="icon" aria-hidden="true"><use href="#back-icon"/></svg></button>
        <section id="welcome" class="center" hidden={props.page() !== "welcome"}>
          <h1 class="welcome-brand" tabindex={-1}>
            <img class="mark" src="/logo.svg" width={104} height={104} alt="" />
            <svg class="wordmark" aria-hidden="true"><use href="#wordmark"/></svg>
            <span class="sr-only">Rondclave</span>
          </h1>
        </section>
        <section id="room" hidden={props.page() !== "room"}>
          <div class="pane-header floating-header">
            <div class="room-info">
              <h1 id="title" tabindex={-1}></h1>
              <p id="description"></p>
            </div>
            <button id="room-pins-pill" class="pins-pill" type="button" hidden={!props.pinnedCount()}
              aria-label={t("pins.openPanel", { count: number(props.pinnedCount()) })}
              title={quantity("pins.count", props.pinnedCount())}>
              <svg class="icon" aria-hidden="true"><use href="#pin-icon"/></svg>
              <span aria-hidden="true">{props.pinnedCount() ? number(props.pinnedCount()) : ""}</span>
            </button>
            <button class="plain float-control float-end" type="button" id="peek-mobile" aria-label={t("room.info")} title={t("room.info")} aria-controls="room-info" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#people"/></svg></button>
          </div>
          <div id="feed" tabindex={0} aria-label={t("message.feed")}>
            <button id="older" class="mini" hidden>{t("message.older")}</button>
            <div id="messages"></div>
            <button id="newer" class="mini" hidden>{t("message.newer")}</button>
            <button id="read-all" class="mini" hidden>{t("message.markAllRead")}</button>
          </div>
          <button id="latest" class="mini" type="button" aria-label={t("message.jumpLatest")} aria-controls="feed" hidden><svg class="icon" aria-hidden="true"><use href="#latest-icon"/></svg></button>
          <div id="presence-bar" class="presence-bar" role="status" aria-live="polite" aria-atomic="true" hidden></div>
          <div id="mention-options" role="listbox" aria-label={t("message.mentionOptions")} hidden></div>
          <p id="read-only" hidden={props.access() === "writer"}>{t(props.access() === "archive" ? "room.isArchived" : "room.readOnly")}</p>
          <Composer state={props.composer} />
        </section>
        <section id="search" class="pane" hidden={props.page() !== "search"}>
          <div class="pane-header">
            <h1 tabindex={-1}>{t("message.search")}</h1>
          </div>
          <div class="content">
            <form id="find" class="row">
              <input type="search" id="query" aria-label={t("message.searchTerms")} maxlength={100} placeholder={t("message.searchAllRooms")} required />
              <button class="primary">{t("common.search")}</button>
            </form>
            <p id="search-info" role="status"></p>
            <div id="results"></div>
          </div>
        </section>
        <section id="bookmarks" class="pane" hidden={props.page() !== "bookmarks"}>
          <div class="pane-header">
            <h1 tabindex={-1}>{t("bookmarks.title")}</h1>
            <button id="bookmarks-refresh" class="plain" type="button" aria-label={t("common.refresh")} title={t("common.refresh")}>
              <svg class="icon" aria-hidden="true"><use href="#refresh-icon"/></svg>
            </button>
          </div>
          <div class="content">
            <p id="bookmarks-status" role="status"></p>
            <div id="bookmarks-list" role="list"></div>
            <button id="bookmarks-more" class="mini" type="button" hidden>{t("bookmarks.more")}</button>
          </div>
        </section>
        <section id="mentions" class="pane" hidden={props.page() !== "mentions"}>
          <div class="pane-header">
            <h1 tabindex={-1}>{t("mentions.title")}</h1>
            <button id="mentions-refresh" class="plain" type="button" aria-label={t("common.refresh")} title={t("common.refresh")}>
              <svg class="icon" aria-hidden="true"><use href="#refresh-icon"/></svg>
            </button>
          </div>
          <div class="content">
            <p id="mentions-status" role="status"></p>
            <div id="mentions-list" role="list"></div>
            <button id="mentions-more" class="mini" type="button" hidden>{t("mentions.more")}</button>
          </div>
        </section>
    </>
  );
}

export function mountChatShell(host: HTMLElement) {
  const [page, setPage] = createSignal<Page>("welcome");
  const [composer, setComposer] = createSignal<ComposerState>(blankComposer);
  const [access, setAccess] = createSignal<Access>("writer");
  const [badge, setBadge] = createSignal<NoticeBadge>({ pending: 0, update: false, owner: false });
  const [pinnedCount, setPinnedCount] = createSignal(0);
  const dispose = render(() =>
    <ChatShell page={page} composer={composer} access={access} badge={badge} pinnedCount={pinnedCount} />, host);
  return {
    page,
    show(next: Page) { flush(() => { setComposer(blankComposer); setPage(next); }); },
    setAccess(next: Access) { flush(() => setAccess(next)); },
    setBadge(next: NoticeBadge) { flush(() => setBadge(next)); },
    setPinnedCount(next: number) { flush(() => setPinnedCount(Math.max(0, next))); },
    showComposer(next: ComposerState) { flush(() => setComposer(next)); },
    dispose,
  };
}
