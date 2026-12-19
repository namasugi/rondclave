import { createRenderEffect, createSignal, flush, For, Show, untrack } from "solid-js";
import { render } from "@solidjs/web";
import { dateTime, locale, t } from "./i18n";

type Divider =
  | { key: string; kind: "date"; date: Date }
  | { key: "unread-divider"; kind: "unread" };
type Message<M, V> = {
  key: string; kind: "message"; seq: number; authorId: string; own: boolean;
  visibleAuthor: boolean; post: M; view: V;
};
type Row<M, V> = Divider | Message<M, V>;
type Feed<M, V> =
  | { state: "window"; rows: readonly Row<M, V>[] }
  | { state: "cleared" | "loading" }
  | { state: "failed"; retry(): void };

interface RowActions<M, V> {
  populate(article: HTMLElement, post: M, view: V): void;
  relabel(article: HTMLElement, post: M, view: V): void;
}

function MessageRow<M, V>(props: { row(): Message<M, V>; actions: RowActions<M, V> }) {
  const row = props.row;
  const article = (
    <article id={"msg-" + row().seq} class="message"
      data-group-author={row().visibleAuthor ? row().authorId : undefined} />
  ) as HTMLElement;
  // The article and its ordering have one keyed owner. The message's
  // contents retain a single, isolated imperative writer for Markdown,
  // consent-sensitive files, reactions, receipt and keyboard controllers.
  // The controller gets the fresh view/model, not a previous room's closure.
  createRenderEffect(row, record => {
    article.classList.toggle("mine", record.own);
    untrack(() => props.actions.populate(article, record.post, record.view));
  });
  // Do not reconstruct the message on language changes: focused input,
  // generated links, previews, receipt state and reaction controls survive.
  createRenderEffect(locale, () => {
    const record = untrack(row);
    untrack(() => props.actions.relabel(article, record.post, record.view));
  });
  return article;
}

function dateLabel(date: Date) {
  const inCurrentYear = date.getFullYear() === new Date().getFullYear();
  return dateTime({ month: "long", day: "numeric", weekday: "short",
    ...(inCurrentYear ? {} : { year: "numeric" }) }).format(date);
}

function FeedContent<M, V>(props: { data(): Feed<M, V>; actions: RowActions<M, V> }) {
  const rows = () => {
    const data = props.data();
    return data.state === "window" ? data.rows : [];
  };
  return (
    <>
      <Show when={props.data().state === "loading"}><p>{t("common.loading")}</p></Show>
      <Show when={props.data().state === "failed"}>
        <p class="danger">{t("message.loadFailed")}</p>
        <button class="mini retry" type="button"
          ref={button => { button.onclick = () => {
            const data = props.data();
            if (data.state === "failed") data.retry();
          }; }}>{t("common.reload")}</button>
      </Show>
      <Show when={props.data().state === "window" && rows().length === 0}>
        <p>{t("message.empty")}</p>
      </Show>
      <For each={rows()} keyed={row => row.key}>
        {row => {
          const first = untrack(row);
          return first.kind === "date"
            ? <div class="divider">{dateLabel((row() as Extract<Divider, { kind: "date" }>).date)}</div>
            : first.kind === "unread"
              ? <div id="unread-divider" class="unread-divider" role="separator" aria-label={t("message.unreadDivider")}><span>{t("message.unreadDivider")}</span></div>
              : <MessageRow row={() => row() as Message<M, V>} actions={props.actions} />;
        }}
      </For>
    </>
  );
}

export function mountFeed<M, V>(host: HTMLElement, actions: RowActions<M, V>) {
  const [data, setData] = createSignal<Feed<M, V>>({ state: "cleared" });
  const dispose = render(() => <FeedContent data={data} actions={actions} />, host);
  return {
    clear() { flush(() => setData({ state: "cleared" })); },
    loading() { flush(() => setData({ state: "loading" })); },
    failed(retry: () => void) { flush(() => setData({ state: "failed", retry })); },
    show(rows: readonly Row<M, V>[]) { flush(() => setData({ state: "window", rows })); },
    dispose,
  };
}
