import { number, t } from "./i18n";

export interface ComposerState {
  count: number;
  locked: boolean;
  sending: boolean;
  attempt: boolean;
  canSend: boolean;
  reference?: { kind: "quote" | "reply"; preview: string };
}

export const blankComposer: ComposerState = {
  count: 0, locked: true, sending: false, attempt: false, canSend: false,
};

export function Composer(props: { state(): ComposerState }) {
  const retry = () => props.state().attempt && !props.state().sending;
  const nearLimit = () => props.state().count >= 7000;
  const reference = () => {
    const draft = props.state().reference;
    return draft ? t(draft.kind === "quote" ? "message.quotePreview" : "message.replyPreview",
      { text: draft.preview }) : "";
  };
  // Keep the textarea uncontrolled. IME, insertion/caret, trusted gesture
  // focus and draft/file ownership remain with the native event controller.
  return (
          <form id="composer">
            <div id="draft-tray">
              <p id="file-error" class="danger" role="alert" hidden></p>
              <div id="draft-files" aria-label={t("attachment.pending")} hidden></div>
              <div id="send-error" class="row" hidden={!retry()}>
                <span role="alert">{t("message.unknownDelivery")}</span>
                <button id="abandon" class="mini" type="button">{t("common.discard")}</button>
              </div>
              <div id="replying" class="row" hidden={!props.state().reference}><span id="reply-label">{reference()}</span><button type="button" class="plain" id="cancel-reply" disabled={props.state().locked} aria-label={t(props.state().reference?.kind === "quote" ? "message.cancelQuote" : "message.cancelReply")}><svg class="icon" aria-hidden="true"><use href="#close-icon"/></svg></button></div>
            </div>
            <div class="write-line">
              <button id="hide-keys" class="plain" type="button" aria-label={t("message.closeKeyboard")}><svg class="icon"><use href="#down-icon"/></svg></button>
              <div class="attach-anchor">
                <button id="attach" class="plain" type="button" disabled={props.state().locked} aria-label={t("attachment.attach")} title={t("attachment.attach")} aria-expanded="false" aria-haspopup="menu" aria-controls="attach-menu"><svg class="icon" aria-hidden="true"><use href="#clip-icon"/></svg></button>
                <div id="attach-menu" class="attachment-menu-surface" role="menu" aria-label={t("attachment.methods")} hidden>
                  <button id="attach-media" type="button" role="menuitem" tabindex={-1}><svg class="icon" aria-hidden="true"><use href="#photo-icon"/></svg>{t("attachment.photosVideos")}</button>
                  <button id="attach-camera" type="button" role="menuitem" tabindex={-1}><svg class="icon" aria-hidden="true"><use href="#camera-icon"/></svg>{t("common.camera")}</button>
                  <button id="attach-file" type="button" role="menuitem" tabindex={-1}><svg class="icon" aria-hidden="true"><use href="#file-icon"/></svg>{t("common.file")}</button>
                </div>
                <input id="pick-camera" disabled={props.state().locked} type="file" accept="image/*" capture="environment" hidden />
                <input id="pick-media" disabled={props.state().locked} type="file" accept="image/*,video/*" multiple hidden />
                <input id="pick" disabled={props.state().locked} type="file" multiple hidden />
              </div>
              <button id="mention" disabled={props.state().locked} class="plain" type="button" title={t("message.mention")} aria-label={t("message.mention")} aria-controls="mention-options" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#mention-icon"/></svg></button>
              <textarea autocomplete="off" enterkeyhint="enter" id="body" readonly={props.state().locked} aria-label={t("message.input")} aria-autocomplete="list" aria-controls="mention-options" placeholder={t("message.input")} rows={1}></textarea>
              <button class={retry() ? "primary retry-send" : "primary"} id="send" title={t("message.sendShortcut")} aria-keyshortcuts="Meta+Enter Control+Enter" disabled={!props.state().canSend}><span>{t(props.state().sending ? "message.sending" : retry() ? "common.retry" : "message.send")}</span><svg class="icon" aria-hidden="true"><use href="#send-icon"/></svg></button>
            </div>
            <div class={nearLimit() ? "row note near-limit" : "row note"}><span id="hint"></span><span id="counter" class={props.state().count > 8000 ? "danger" : undefined}>{nearLimit() ? number(props.state().count) + " / " + number(8000) : ""}</span></div>
          </form>
  );
}
