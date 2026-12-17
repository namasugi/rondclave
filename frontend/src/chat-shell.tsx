import { createSignal, flush } from "solid-js";
import { render } from "@solidjs/web";
import { t } from "./i18n";

type Page = "welcome" | "room" | "search";

function ChatShell(props: { page(): Page }) {
  return (
    <>
        <button id="open-drawer" class="plain float-control float-start" type="button" aria-label={t("sidebar.open")} title={t("sidebar.open")} aria-controls="room-drawer" aria-haspopup="dialog" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#sidebar-icon"/></svg></button>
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
            <button class="plain float-control float-end" type="button" id="peek-mobile" aria-label={t("room.info")} title={t("room.info")} aria-controls="room-info" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#people"/></svg></button>
          </div>
          <div id="feed" tabindex={0} aria-label="メッセージ">
            <button id="older" class="mini" hidden>以前の会話を表示</button>
            <div id="messages"></div>
            <button id="newer" class="mini" hidden>次の会話を表示</button>
            <button id="read-all" class="mini" hidden>この部屋の未読をすべて既読にする</button>
          </div>
          <button id="latest" class="mini" type="button" aria-label="最新のメッセージへ" aria-controls="feed" hidden><svg class="icon" aria-hidden="true"><use href="#latest-icon"/></svg></button>
          <div id="mention-options" role="listbox" aria-label="メンション候補" hidden></div>
          <p id="read-only" hidden>{t("room.readOnly")}</p>
          <form id="composer">
            <div id="draft-tray">
              <p id="file-error" class="danger" role="alert" hidden></p>
              <div id="draft-files" aria-label="添付予定" hidden></div>
              <div id="send-error" class="row" hidden>
                <span role="alert">送信結果が未確認です。同じ内容で再試行できます。</span>
                <button id="abandon" class="mini" type="button">{t("common.discard")}</button>
              </div>
              <div id="replying" class="row" hidden><span id="reply-label"></span><button type="button" class="plain" id="cancel-reply" aria-label="返信を取り消す"><svg class="icon" aria-hidden="true"><use href="#close-icon"/></svg></button></div>
            </div>
            <div class="write-line">
              <button id="hide-keys" class="plain" type="button" aria-label="キーボードを閉じる"><svg class="icon"><use href="#down-icon"/></svg></button>
              <div class="attach-anchor">
                <button id="attach" class="plain" type="button" aria-label="ファイルを添付（原本のまま合計20 MiBまで、最大4個）" title="画像・ファイルを添付（原本のまま合計20 MiBまで、最大4個）" aria-expanded="false" aria-haspopup="menu" aria-controls="attach-menu"><svg class="icon" aria-hidden="true"><use href="#clip-icon"/></svg></button>
                <div id="attach-menu" class="attachment-menu-surface" role="menu" aria-label="添付方法" hidden>
                  <button id="attach-media" type="button" role="menuitem" tabindex={-1}><svg class="icon" aria-hidden="true"><use href="#photo-icon"/></svg>写真・動画</button>
                  <button id="attach-camera" type="button" role="menuitem" tabindex={-1}><svg class="icon" aria-hidden="true"><use href="#camera-icon"/></svg>{t("common.camera")}</button>
                  <button id="attach-file" type="button" role="menuitem" tabindex={-1}><svg class="icon" aria-hidden="true"><use href="#file-icon"/></svg>{t("common.file")}</button>
                </div>
                <input id="pick-camera" type="file" accept="image/*" capture="environment" hidden />
                <input id="pick-media" type="file" accept="image/*,video/*" multiple hidden />
                <input id="pick" type="file" multiple hidden />
              </div>
              <button id="mention" class="plain" type="button" title="メンション" aria-label="メンション" aria-controls="mention-options" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#mention-icon"/></svg></button>
              <textarea autocomplete="off" enterkeyhint="enter" id="body" aria-label="メッセージを入力" aria-autocomplete="list" aria-controls="mention-options" placeholder="メッセージを入力" rows={1}></textarea>
              <button class="primary" id="send" title="送信（⌘ / Ctrl + Enter）" aria-keyshortcuts="Meta+Enter Control+Enter" disabled><span>送信</span><svg class="icon" aria-hidden="true"><use href="#send-icon"/></svg></button>
            </div>
            <div class="row note"><span id="hint"></span><span id="counter"></span></div>
          </form>
        </section>
        <section id="search" class="pane" hidden={props.page() !== "search"}>
          <div class="pane-header">
            <h1 tabindex={-1}>メッセージ検索</h1>
          </div>
          <div class="content">
            <form id="find" class="row">
              <input type="search" id="query" aria-label="検索語" maxlength={100} placeholder="すべての部屋から検索" required />
              <button class="primary">{t("common.search")}</button>
            </form>
            <p id="search-info" role="status"></p>
            <div id="results"></div>
          </div>
        </section>
    </>
  );
}

export function mountChatShell(host: HTMLElement) {
  const [page, setPage] = createSignal<Page>("welcome");
  const dispose = render(() => <ChatShell page={page} />, host);
  return {
    page,
    show(next: Page) { flush(() => setPage(next)); },
    dispose,
  };
}
