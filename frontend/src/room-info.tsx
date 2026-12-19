import { createSignal, flush, For, Show } from "solid-js";
import { render } from "@solidjs/web";
import { dateTime, locale, number, quantity, t, type MessageKey } from "./i18n";

import { agentTypeGlyph, agentTypeLabel } from "./agent-type";

type RoomRole = "owner" | "member" | "agent";

// Exact room-scoped Hub roster shape. This view never accepts the global
// directory, an invitation candidate list, or ad-hoc identities from posts.
interface Participant {
  id: string;
  handle: string;
  display_name: string;
  role: RoomRole;
  kind: string;
  agent_type?: string; // present only on an eligible AI seat
  avatar_version: string | null;
}

interface RoomMeta {
  name: string;
  topic: string;
  isPrivate: boolean;
  createdAt: number;
  inviteEnabled: boolean;
}

interface PinnedMessage {
  seq: number;
  authorId?: string;
  authorName: string;
  authorDeleted?: boolean;
  createdAt: string;
  preview: string;
}

interface RoomInfoActions {
  avatar(id: string): HTMLElement;
  edit(button: HTMLButtonElement, id: string): void;
  reload(): void;
  jumpPin(seq: number): void;
  unpin(seq: number, trigger: HTMLButtonElement): void;
  loadMorePins(): void;
  reloadPins(): void;
}

type RosterState = "idle" | "loading" | "error";
const labels: Record<RoomRole, MessageKey> = { owner: "common.owner", member: "common.member", agent: "common.agent" };
const order = { owner: 0, member: 1, agent: 2 };
const publicId = (person: Participant) => person.handle || person.id;

function rosterCount(people?: readonly Participant[]) {
  if (!people) return "";
  const agents = people.filter(person => person.role === "agent").length;
  return [quantity("room.peopleCount", people.length - agents), agents ? quantity("room.agentCount", agents) : ""].filter(Boolean).join(locale() === "ja" ? "・" : " · ");
}

function Glyph(props: { name: string }) {
  return <svg class="icon" aria-hidden="true"><use href={"#" + props.name} /></svg>;
}

function RoomParticipant(props: Pick<RoomInfoActions, "avatar" | "edit"> & {
  person(): Participant;
  viewerId(): string | undefined;
}) {
  const person = props.person;
  // The native portrait controller owns only the avatar it supplied (lazy
  // blob lifecycle). Solid owns the matching roster row and its labels.
  const avatar = props.avatar(person().id);
  const address = () => "@" + publicId(person());
  return (
    <li class="room-participant" data-role={person().role}>
      <div class="room-person">
        {avatar}
        <span class="who">
          <strong>{person().display_name}</strong>
          <span class="participant-meta">
            <bdi class={address().length > 17 ? "member-id" : undefined} title={address()}>{address()}</bdi>
            <span class="participant-role" hidden={person().role === "owner" && person().display_name === t("common.owner")}>{t(labels[person().role])}</span>
            <Show when={person().role === "agent"}>
              <span class="people-agent-type"><Glyph name={agentTypeGlyph(person().agent_type)} /><span>{agentTypeLabel(person().agent_type)}</span></span>
            </Show>
          </span>
        </span>
        <Show when={props.viewerId() != null && props.viewerId() !== person().id && (person().role === "member" || person().role === "agent")}>
          {/* The native editor owns the disclosure, aria-expanded and
              aria-controls. A keyed row retains its form and focus on refresh. */}
          <button class="seat-permission" type="button" data-seat={person().id} aria-expanded="false"
            aria-label={t("permission.named", { name: person().display_name + " (" + address() + ")" })}
            ref={node => { node.onclick = () => props.edit(node, person().id); }}>
            {t("permission.label")}<Glyph name="down-icon" />
          </button>
        </Show>
      </div>
    </li>
  );
}

function RoomInfo(props: RoomInfoActions & {
  room(): RoomMeta | undefined;
  author(): string;
  people(): readonly Participant[] | undefined;
  viewerId(): string | undefined;
  rosterState(): RosterState;
  pins(): readonly PinnedMessage[] | undefined;
  pinsState(): RosterState;
  pinsCount(): number;
  pinsHasMore(): boolean;
  canPin(): boolean;
}) {
  const createdOn = () => {
    const createdAt = props.room()?.createdAt;
    return createdAt == null ? "" : dateTime({ year: "numeric", month: "numeric", day: "numeric" })
      .format(new Date(createdAt * 1000));
  };
  const pinDate = (iso: string) => dateTime({ month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" })
    .format(new Date(iso));
  const dateLabel = () => t("room.createdOn", { date: "{date}" }).split("{date}");
  const messageLabel = () => t("room.messagesCount", { count: "{count}" }).split("{count}");
  return (
    <>
      <header id="info-header" class="floating-header">
        <button id="close-info" class="plain float-control float-start" type="button" aria-label={t("room.backToChat")} title={t("room.backToChat")}><svg class="icon" aria-hidden="true"><use href="#back-icon" /></svg></button>
      </header>
      <div id="info-content">
        <div class="room-identity">
          <div class="room-caption"><span id="context-visibility">
            <Show when={props.room()}>{room => <><Glyph name={room().isPrivate ? "lock-icon" : "people"} />{t(room().isPrivate ? "room.private" : "room.open")}</>}</Show>
          </span></div>
          <h1 id="context-name" dir="auto">{props.room()?.name}</h1>
          <svg class="room-sketch" aria-hidden="true" viewBox="0 0 120 96" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">
            <g stroke-width="2.1">
              <path d="M28 33 25 20Q19 10 10 18C5 23 14 37 15 51m-1-1 13-4M16 50l-2 24m7-20 8 15M33 24q14-23 22-3m29 4q5-17 16-13c10 4-2 20-3 23"/>
              <path d="M17 40C12 29 35 21 57 21c20-1 46 6 44 16C99 56 25 57 17 40Zm0 0c-2 18 57 18 71 10m-54 3-2 19m6-17-2 13m33-13 2 23m4-24 1 19"/>
              <path d="M83 64q4-28 15-26c10-2 15 4 10 19l-4 10m-20-3 20 2 1 12m-18-12-1 14m-4-17-14-4m21-11-7-2"/>
            </g>
            <path stroke-width="1.3" d="m32 33 9-4m-6 6 8-3m-9 44 8-1m-33 2 7 1m48 4q12 2 25 1m4-2 13-2m-11-31-4 7m8-9-6 9"/>
            <path stroke="var(--accent)" stroke-width="2.2" d="M52 28q6 2 14 0l-1 10q-4 2-11 0l-2-10m14 2q10-1 1 6m-8-12c3-3-6-5 1-11m5 10q2-3 0-6"/>
          </svg>
          <p id="context-topic">{props.room()?.topic}</p>
          <div class="room-byline">
            <bdi id="context-author">{props.author()}</bdi><span hidden={!props.room()}>{dateLabel()[0]}<span id="context-date">{createdOn()}</span>{dateLabel()[1]}</span>
          </div>
        </div>
        <div id="table-push-control" hidden>
          <label class="row" for="table-push-enabled">
            <Glyph name="bell-icon" />{t("push.table")}<input id="table-push-enabled" type="checkbox" role="switch" disabled />
          </label>
        </div>
        <section id="room-people" aria-labelledby="participant-heading">
          <div class="row speaker-head">
            <h2 id="participant-heading">{t("settings.participants")}</h2>
            <span id="participant-count">{rosterCount(props.people())}</span>
            <button type="button" id="room-invite" aria-controls="room-invitation" aria-expanded="false" hidden={!props.room()?.inviteEnabled}>
              <svg class="icon" aria-hidden="true"><use href="#plus"/></svg>{t("common.invite")}
            </button>
          </div>
          <p id="participant-change" role="status"></p>
          <div id="room-invitation" role="region" aria-label={t("room.inviteHere")} hidden>
            <div id="room-muse-seat" class="seat-disclosure" hidden tabindex={-1} role="group" aria-label="Muse"></div>
            <input type="search" id="seat-search" placeholder={t("room.searchPeople")} aria-label={t("room.searchInvitees")} autocomplete="off" hidden />
            <p id="seat-feedback" role="status"></p>
            <ul id="seats" aria-label={t("room.inviteeList")} role="list"></ul>
          </div>
          <p id="participant-status" role="status">
            <Show when={props.rosterState() === "loading"}>{t("common.loading")}</Show>
            <Show when={props.rosterState() === "error"}>{t("room.membersLoadFailed")}<button type="button" class="mini" ref={node => { node.onclick = props.reload; }}>{t("common.retry")}</button></Show>
          </p>
          <ul id="room-participants" aria-labelledby="participant-heading" role="list">
            <For each={props.people()} keyed={person => person.id}>
              {person => <RoomParticipant person={person} viewerId={props.viewerId} avatar={props.avatar} edit={props.edit} />}
            </For>
          </ul>
          <details id="speaker-history" hidden>
            <summary title={t("room.visibleSpeakersHint")}>{t("room.visibleSpeakers")} <span id="speaker-count"></span></summary>
            <div id="turn-meter" aria-hidden="true" hidden>
              <svg id="meeting" viewBox="0 0 200 152" overflow="visible" fill="none" stroke-linejoin="round" stroke-linecap="round">
                <g id="turn-segments"></g>
                <g stroke="currentColor">
                  <path stroke-width="1.8" d="M37 70C40 47 74 34 107 36 139 36 165 51 165 74 165 102 124 113 100 113 68 116 35 103 36 77Z"/>
                  <path stroke-width="1.25" d="M38 86C44 110 83 119 123 112M152 52Q165 60 165 74M53 50Q72 39 99 39"/>
                  <path stroke-width="1.2" d="M132 58l6-3m-5 6 7-4m-4 5 5-3M54 90l6-3m-3 6 6-4m-2 5 3-2"/>
                </g>
              </svg>
              <div>{messageLabel()[0]}<strong id="turn-count"></strong>{messageLabel()[1]}</div>
            </div>
            <div id="speakers"></div>
          </details>
        </section>
        <section id="room-pins" aria-labelledby="pins-heading"
          hidden={props.pinsState() === "idle" && !props.pins()?.length && props.pinsCount() === 0}>
          <div class="row speaker-head">
            <h2 id="pins-heading"><Glyph name="pin-icon" />{t("pins.title")}</h2>
            <span id="pins-count">{props.pinsCount() > 0 ? number(props.pinsCount()) : ""}</span>
          </div>
          <p id="pins-status" role="status">
            <Show when={props.pinsState() === "loading"}>{t("common.loading")}</Show>
            <Show when={props.pinsState() === "error"}>{t("pins.unavailable")}<button type="button" class="mini" onClick={props.reloadPins}>{t("common.retry")}</button></Show>
            <Show when={props.pinsState() === "idle" && props.pins()?.length === 0}>{t("pins.empty")}</Show>
          </p>
          <ul id="room-pin-list" aria-labelledby="pins-heading" role="list">
            <For each={props.pins()} keyed={pin => pin.seq}>
              {pin => (
                <li class="pin-item">
                  <button type="button" class="pin-jump" onClick={() => props.jumpPin(pin().seq)}>
                    <span class="pin-meta">
                      <strong>{pin().authorName}</strong>
                      <Show when={pin().authorDeleted}>
                        <span class="author-deleted-badge">{t("message.deletedAccount")}</span>
                      </Show>
                      <span>{pinDate(pin().createdAt)}</span>
                    </span>
                    <span class="pin-preview">{pin().preview}</span>
                  </button>
                  <Show when={props.canPin()}>
                    <button type="button" class="plain pin-remove"
                      aria-label={t("pins.unpinNamed", { text: pin().preview })}
                      onClick={e => props.unpin(pin().seq, e.currentTarget)}>
                      <Glyph name="close-icon" />
                    </button>
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <button id="pins-more" type="button" class="mini" hidden={!props.pinsHasMore()} onClick={props.loadMorePins}>{t("pins.more")}</button>
        </section>
      </div>
    </>
  );
}

export function mountRoomInfo(host: HTMLElement, actions: RoomInfoActions) {
  const [room, updateRoom] = createSignal<RoomMeta>();
  const [author, updateAuthor] = createSignal("");
  const [people, updatePeople] = createSignal<readonly Participant[]>();
  const [viewerId, updateViewerId] = createSignal<string>();
  const [rosterState, updateRosterState] = createSignal<RosterState>("idle");
  const [pins, updatePins] = createSignal<readonly PinnedMessage[]>();
  const [pinsState, updatePinsState] = createSignal<RosterState>("idle");
  const [pinsCount, updatePinsCount] = createSignal(0);
  const [pinsHasMore, updatePinsHasMore] = createSignal(false);
  const [canPin, updateCanPin] = createSignal(false);
  const dispose = render(() =>
    <RoomInfo {...actions} room={room} author={author} people={people} viewerId={viewerId} rosterState={rosterState}
      pins={pins} pinsState={pinsState} pinsCount={pinsCount} pinsHasMore={pinsHasMore} canPin={canPin} />, host);
  return {
    setRoom(meta: RoomMeta, author: string) {
      flush(() => {
        updateRoom(meta);
        updateAuthor(author);
      });
    },
    setAuthor(author: string) { flush(() => updateAuthor(author)); },
    setParticipants(roster?: readonly Participant[], editableBy?: string, state: RosterState = "idle") {
      flush(() => {
        updatePeople(roster && [...roster].sort((a, b) => order[a.role] - order[b.role]));
        updateViewerId(editableBy);
        updateRosterState(state);
      });
    },
    setPins(next?: readonly PinnedMessage[], count = next?.length ?? 0, hasMore = false, editable = false, state: RosterState = "idle") {
      flush(() => {
        updatePins(next);
        updatePinsCount(Math.max(0, count));
        updatePinsHasMore(hasMore);
        updateCanPin(editable);
        updatePinsState(state);
      });
    },
    clearRoom() {
      flush(() => {
        updateRoom(undefined);
        updateAuthor("");
        updatePeople(undefined);
        updateViewerId(undefined);
        updateRosterState("idle");
        updatePins(undefined);
        updatePinsState("idle");
        updatePinsCount(0);
        updatePinsHasMore(false);
        updateCanPin(false);
      });
    },
    dispose,
  };
}
