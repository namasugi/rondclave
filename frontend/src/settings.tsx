import { createSignal, flush, For, Show } from "solid-js";
import { render } from "@solidjs/web";
import { formActionGlyph, InkAction } from "./ink-action";
import { languageNames, localePreference, setLocalePreference, t, type MessageKey } from "./i18n";

export const settingsPages = {
  settings: { title: "settings.title" },
  agents: { title: "settings.participants", trigger: "manage-people", icon: "people", owner: true },
  "settings-notifications": { title: "push.title", trigger: "open-settings-notifications", icon: "bell-icon", owner: false },
  "settings-security": { title: "settings.security", trigger: "open-settings-security", icon: "lock-icon", owner: false },
  "settings-archive": { title: "settings.archive", trigger: "open-settings-archive", icon: "archive-icon", owner: true },
  "settings-data": { title: "settings.data", trigger: "open-settings-data", icon: "download-icon", owner: true },
} as const;
type SettingsPage = keyof typeof settingsPages;
type SettingsChild = Exclude<SettingsPage, "settings">;
const links: readonly SettingsChild[] = ["settings-notifications", "settings-security", "agents", "settings-archive", "settings-data"];

interface SettingsActions {
  open(page: SettingsPage): void;
  close(): void;
  back(): void;
  openArchive(id: string): void;
  archiveMenu(id: string, trigger: HTMLButtonElement): void;
  restoreArchive(id: string, trigger: HTMLButtonElement): void;
  reloadArchive(): void;
}

interface ArchivedRoom {
  id: string;
  name: string;
  archived: true;
  can_manage: boolean;
  room_version: number;
}

interface ArchiveState {
  rows: readonly ArchivedRoom[];
  load: "loading" | "loaded" | "failed";
  pending?: string;
  feedback?: MessageKey;
}

type ArchiveActions = Pick<SettingsActions, "openArchive" | "archiveMenu" | "restoreArchive" | "reloadArchive">;

function ArchiveRooms(props: ArchiveActions & { state(): ArchiveState }) {
  const unavailable = () => props.state().pending ? "true" : undefined;
  return (
    <section id="archived-rooms" class="card" aria-label={t("archive.label")}>
      <p id="archive-status" role="status" tabindex={-1}>
        {props.state().pending ? t("archive.restoring") : props.state().feedback ? t(props.state().feedback!) : ""}
      </p>
      <div class="archive-list">
        <Show when={props.state().load === "loading"}>
          <p class="subtle" role="status">{t("common.loading")}</p>
        </Show>
        <Show when={props.state().load === "failed"}>
          <div class="archive-load-error">
            <p class="danger" role="status">{t("archive.loadFailed")}</p>
            <button type="button" class="quiet" aria-disabled={unavailable()}
              ref={button => { button.onclick = () => { if (!unavailable()) props.reloadArchive(); }; }}>
              {t("common.refresh")}
            </button>
          </div>
        </Show>
        <Show when={props.state().load === "loaded" && !props.state().rows.length}>
          <p class="subtle">{t("archive.empty")}</p>
        </Show>
        <For each={props.state().rows} keyed={room => room.id}>
          {room => (
            <div class="room-tile archived-room" data-archived="1" data-room-id={room().id}>
              <button class="archive-view" type="button" aria-label={t("archive.openNamed", { name: room().name })}
                aria-controls="room" aria-disabled={unavailable()}
                ref={button => { button.onclick = () => { if (!unavailable()) props.openArchive(room().id); }; }}>
                <span class="archived-room-name">{room().name}</span><span>{t("archive.open")}</span>
              </button>
              <Show when={room().can_manage}>
                <div class="archive-ops">
                  <button class="plain archive-restore" type="button" aria-label={t("archive.restoreNamed", { name: room().name })}
                    aria-disabled={unavailable()}
                    ref={button => { button.onclick = () => { if (!unavailable()) props.restoreArchive(room().id, button); }; }}>
                    <svg class="icon" aria-hidden="true"><use href="#restore-icon"/></svg>{t("room.restore")}
                  </button>
                  <button class="plain room-more" type="button" data-room-action={room().id}
                    aria-label={t("room.namedActions", { name: room().name })} aria-haspopup="dialog"
                    aria-controls="room-actions" aria-disabled={unavailable()}
                    ref={button => { button.onclick = () => { if (!unavailable()) props.archiveMenu(room().id, button); }; }}>
                    <svg class="icon" aria-hidden="true"><use href="#more-icon"/></svg>
                  </button>
                </div>
              </Show>
            </div>
          )}
        </For>
      </div>
    </section>
  );
}

function SettingsNavigation(props: Pick<SettingsActions, "open">) {
  return (
    <nav class="settings-nav" aria-label={t("settings.navigation")}>
      {links.map(id => {
        const entry = settingsPages[id];
        return (
          <button id={entry.trigger} data-owner={entry.owner ? "" : undefined} type="button"
            aria-controls={id} ref={button => { button.onclick = () => props.open(id); }}>
            <svg class="icon" aria-hidden="true"><use href={"#" + entry.icon} /></svg>
            <span>{t(entry.title)}</span>
            <svg class="icon settings-next" aria-hidden="true"><use href="#back-icon" /></svg>
          </button>
        );
      })}
    </nav>
  );
}

function Settings(props: SettingsActions & {
  route(): SettingsPage | undefined;
  passkeyAddLabel(): MessageKey;
  keyStatus(): (() => string) | undefined;
  releaseLabel(): MessageKey;
  archiveState(): ArchiveState;
  peopleHeading(): MessageKey;
}) {
  const initialPasskeyAction = () => props.passkeyAddLabel() === "security.addPasskey";
  const passkeyActionLabel = () => t(props.passkeyAddLabel());
  const passkeyActionGlyph = formActionGlyph("passkey-add");
  return (
    <>
      <div class="layer-shade" aria-hidden="true"></div>
      <div id="manage-card" class="layer-card">
        <div class="grip" id="manage-grip">
          <svg id="settings-mark" class="icon surface-header-mark" aria-hidden="true" data-settings-root={props.route() === "settings" ? "" : undefined}><use href="#options"/></svg>
          <button class="plain" id="manage-back" aria-label={t("settings.back")} hidden={props.route() == null || props.route() === "settings"} ref={button => { button.onclick = props.back; }}><svg class="icon"><use href="#back-icon"/></svg></button>
          <h1 id="settings-title" tabindex={-1}><span id="settings-title-label">{t(props.route() === "agents" ? props.peopleHeading() : settingsPages[props.route() ?? "settings"].title)}</span></h1>
          <button class="plain" id="close-manage" aria-label={t("settings.close")} autofocus ref={button => { button.onclick = props.close; }}><svg class="icon"><use href="#close-icon"/></svg></button>
        </div>
        <div id="settings-pages">
        <section id="agents" class="pane" hidden={props.route() !== "agents"}>
          <div class="content">
            <div id="issued" class="card" hidden>
              <h2 id="token-heading"></h2>
              <p>{t("participants.tokenHint")}</p>
              <textarea id="token" aria-label={t("participants.issuedToken")} readonly rows={3} spellcheck="false" autocomplete="off"></textarea>
              <div class="row"><button id="copy">{t("common.copy")}</button><button class="primary" id="dismiss">{t("common.close")}</button></div>
              <details>
                <summary>{t("participants.mcpExample")}</summary>
                <p>{t("participants.mcpTokenFile")}</p>
                <code id="command"></code>
              </details>
            </div>
            <div id="people-profile" hidden></div>
            <div id="people-deck">
              <section id="people-list" class="people-pane">
                <div class="people-primary">
                  <button id="people-invite-open" class="people-action" type="button" aria-controls="people-invite">
                    <svg class="icon" aria-hidden="true"><use href="#link-icon"/></svg><span>{t("participants.invite")}</span>
                  </button>
                  <button id="people-add-open" class="people-action" type="button" aria-controls="people-add">
                    <svg class="icon" aria-hidden="true"><use href="#plus"/></svg><span>{t("participants.addAi")}</span>
                  </button>
                </div>
                <p id="people-status" role="status"></p>
                <button id="people-reload" type="button" class="quiet" hidden>{t("common.refresh")}</button>
                <section id="membership" class="people-group" hidden aria-labelledby="people-human-heading">
                  <h2 id="people-human-heading">{t("participants.members")}</h2>
                  <div id="members" class="people-rows"></div>
                </section>
                <section id="people-ai" class="people-group" hidden aria-labelledby="people-ai-heading">
                  <h2 id="people-ai-heading">{t("common.agent")}</h2>
                  <div id="roster" class="people-rows"></div>
                  <p id="people-no-ai" class="muted" hidden>{t("participants.emptyAi")}</p>
                </section>
                <button id="people-audit-open" class="people-nav" type="button" aria-controls="people-audit" hidden>
                  <svg class="icon" aria-hidden="true"><use href="#options"/></svg><span>{t("aiManagement.audit")}</span>
                  <svg class="icon people-next" aria-hidden="true"><use href="#back-icon"/></svg>
                </button>
              </section>
            <section id="people-invite" class="people-pane access-block" hidden>
              <p>{t("participants.inviteHint")}</p>
              <form id="invite" class="access-row">
                <label>{t("permission.defaultOpen")}<select id="invite-permission">
                  <option value="read">{t("permission.read")}</option>
                  <option value="write">{t("permission.write")}</option>
                </select></label>
                <button id="invite-create" class="primary"><svg class="icon" aria-hidden="true"><use href="#link-icon"/></svg>{t("participants.createInvite")}</button>
              </form>
              <div id="invite-issued" class="card" hidden>
                <p id="invite-detail"></p>
                <textarea id="invite-url" readonly rows={3} spellcheck="false" autocomplete="off" aria-label={t("participants.inviteLink")}></textarea>
                <div class="row"><button id="copy-invite">{t("common.copy")}</button><button id="dismiss-invite">{t("common.close")}</button></div>
              </div>
              <h3 id="people-links-heading">{t("people.pendingLinks")}</h3>
              <div id="invites"></div>
              <p id="people-no-links" hidden>{t("people.emptyInvites")}</p>
              <button id="review-invites" class="mini" aria-haspopup="dialog" aria-controls="notifications" hidden><svg class="icon" aria-hidden="true"><use href="#bell-icon"/></svg>{t("participants.reviewApplications")}</button>
            </section>
              <section id="people-add" class="people-pane" hidden>
            <form id="add-agent" class="card">
              <label>ID<input id="agent-id" required pattern="[a-z0-9_\-]{1,48}" title={t("participants.agentIdHint")} placeholder="agent-demo" autocapitalize="none" spellcheck="false" autocomplete="off" /></label>
              <label>{t("common.displayName")}<input id="agent-name" maxlength="80" required placeholder={t("participants.agentNameExample")} autocomplete="off" /></label>
              <label>{t("agentType.label")}<select id="agent-type" required>
                <option value="">{t("common.choose")}</option>
                <option value="dots">Dots</option><option value="codex">Codex</option>
                <option value="claude_duet">Claude Duet</option><option value="claude_code">Claude Code</option>
                <option value="muse">Muse</option><option value="grokbot">GrokBot</option>
                <option value="gemini">Gemini</option><option value="other">{t("agentType.other")}</option>
              </select></label>
              <button class="primary">{t("participants.addAi")}</button>
            </form>
              </section>
              <section id="people-detail" class="people-pane" hidden>
                <nav id="people-detail-nav" class="people-rows" aria-label={t("settings.participants")}>
                  <button id="people-connect-open" class="people-nav" type="button" aria-controls="people-connect">
                    <svg class="icon" aria-hidden="true"><use href="#link-icon"/></svg><span class="people-nav-text"><strong>{t("people.connect")}</strong><small>{t("people.connectSummary")}</small></span>
                    <svg class="icon people-next" aria-hidden="true"><use href="#back-icon"/></svg>
                  </button>
                  <button id="people-permissions-open" class="people-nav" type="button" aria-controls="people-permissions">
                    <svg class="icon" aria-hidden="true"><use href="#lock-icon"/></svg><span class="people-nav-text"><strong>{t("people.access")}</strong><small>{t("people.permSummary")}</small></span>
                    <svg class="icon people-next" aria-hidden="true"><use href="#back-icon"/></svg>
                  </button>
                  <button id="people-inbox-open" class="people-nav" type="button" aria-controls="people-inbox">
                    <svg class="icon" aria-hidden="true"><use href="#bell-icon"/></svg><span class="people-nav-text"><strong>{t("people.notifications")}</strong><small>{t("people.notificationSummary")}</small></span>
                    <svg class="icon people-next" aria-hidden="true"><use href="#back-icon"/></svg>
                  </button>
                </nav>
                <button id="people-revoke-member" type="button" class="quiet danger revoke-member" hidden>{t("participants.revokeMember")}</button>
              </section>
              <section id="people-connect" class="people-pane" hidden>
                <div id="people-methods" class="connect-tabs" role="tablist" aria-label={t("people.connect")}></div>
                <p id="people-methods-empty" class="muted" hidden>{t("agentType.noMethods")}</p>
                <section id="people-remote" class="connect-panel access-block" role="tabpanel" aria-labelledby="people-remote-open" hidden>
                  <div id="remote-mcp-keys" class="access-block" hidden>
                    <p>{t("people.remoteHint")}</p>
                    <label>{t("remoteMcp.endpoint")}<input id="remote-mcp-url" readonly spellcheck="false" autocomplete="off" /></label>
                    <select id="remote-mcp-agent" aria-label={t("common.agent")} autocomplete="off" hidden></select>
                    <div id="remote-mcp-details" class="access-block" hidden>
                      <label>{t("remoteMcp.scope")}<select id="remote-mcp-profile">
                        <option value="room">{t("remoteMcp.oneRoom")}</option>
                        <option value="chat">{t("remoteMcp.chat")}</option>
                        <option value="inbox">{t("remoteMcp.inbox")}</option>
                      </select></label>
                      <p id="remote-mcp-inbox-hint" class="muted" hidden>{t("remoteMcp.inboxUnavailable")}</p>
                      <div id="remote-mcp-room-options" class="access-block" hidden>
                        <label>{t("common.room")}<select id="remote-mcp-room" autocomplete="off"></select></label>
                        <label>{t("permission.room")}<select id="remote-mcp-permission">
                          <option value="read">{t("permission.read")}</option>
                          <option value="write">{t("permission.write")}</option>
                        </select></label>
                      </div>
                      <div class="row">
                        <button id="remote-mcp-issue" type="button">{t("roomKey.issue")}</button>
                        <button id="remote-mcp-revoke" class="mini danger" type="button" hidden>{t("roomKey.revoke")}</button>
                        <button id="remote-mcp-copy-instructions" class="mini" type="button">{t("connect.copyAiInstructions")}</button>
                      </div>
                    </div>
                    <p id="remote-mcp-status" role="status"></p>
                    <p id="remote-mcp-expiry" class="muted" hidden></p>
                    <div id="remote-mcp-issued" class="card" hidden>
                      <p>{t("roomKey.oneTime")}</p>
                      <textarea id="remote-mcp-token" aria-label={t("remoteMcp.key")} readonly rows={3} spellcheck="false" autocomplete="off"></textarea>
                      <div class="row">
                        <button id="remote-mcp-copy" type="button">{t("common.copy")}</button>
                        <button id="remote-mcp-dismiss" type="button">{t("common.close")}</button>
                      </div>
                    </div>
                  </div>
                </section>
                <section id="people-http" class="connect-panel access-block" role="tabpanel" aria-labelledby="people-http-open" hidden>
                  <div class="http-scope-toggle" role="group" aria-label={t("remoteMcp.scope")}>
                    <button id="http-scope-room" type="button" aria-pressed="true" aria-controls="room-api-keys">{t("httpScope.room")}</button>
                    <button id="http-scope-all" type="button" aria-pressed="false" aria-controls="people-local">{t("httpScope.all")}</button>
                  </div>
                  <div id="room-api-keys" class="access-block">
                    <p>{t("people.httpHint")}</p>
                    <select id="room-key-agent" aria-label={t("common.agent")} autocomplete="off" hidden></select>
                    <label>{t("common.room")}<select id="room-key-room" autocomplete="off" disabled></select></label>
                    <div id="room-key-details" hidden>
                      <label>{t("permission.room")}<select id="room-key-permission" autocomplete="off">
                        <option value="read">{t("permission.read")}</option>
                        <option value="write">{t("permission.write")}</option>
                      </select></label>
                      <div class="row">
                        <button id="room-key-issue" type="button">{t("roomKey.issue")}</button>
                        <button id="room-key-revoke" class="mini danger" type="button" hidden>{t("roomKey.revoke")}</button>
                        <button id="room-key-copy-instructions" class="mini" type="button">{t("connect.copyAiInstructions")}</button>
                      </div>
                    </div>
                    <p id="room-key-status" role="status"></p>
                    <div id="room-key-issued" class="card" hidden>
                      <p>{t("roomKey.oneTime")}</p>
                      <textarea id="room-key-token" aria-label={t("roomKey.title")} readonly rows={3} spellcheck="false" autocomplete="off"></textarea>
                      <div class="row"><button id="room-key-copy" type="button">{t("common.copy")}</button>
                        <button id="room-key-dismiss" type="button">{t("common.close")}</button></div>
                    </div>
                  </div>
                  <div id="people-local" class="access-block" hidden>
                    <p>{t("httpScope.allHint")}</p>
                    <div class="row">
                      <div id="people-local-actions" class="row"></div>
                      <button id="local-copy-instructions" class="mini" type="button">{t("connect.copyAiInstructions")}</button>
                    </div>
                  </div>
                </section>
                <section id="people-muse" class="connect-panel access-block" role="tabpanel" aria-labelledby="people-muse-open" hidden>
                  <div id="people-muse-mount"></div>
                </section>
                <section id="people-legacy-methods" class="access-block" hidden>
                  <h2>{t("agentType.existing")}</h2>
                  <p class="muted">{t("agentType.existingHint")}</p>
                  <div id="people-existing-methods" class="people-rows"></div>
                </section>
              </section>
              <section id="people-permissions" class="people-pane" hidden>
                <div id="people-default-permission"></div>
            <section id="room-access" class="access-block">
              <h2>{t("participants.roomPermissions")}</h2>
              <p id="grant-note" hidden>{t("permission.roomOverrides")}</p>
              <form id="grant" class="access-block" hidden>
                <label>{t("common.room")}<select id="grant-room" required></select></label>
                <select id="grant-person" aria-label={t("participants.memberOrAi")} required hidden></select>
                <div class="access-row">
                  <label>{t("permission.room")}<select id="grant-permission">
                    <option value="none">{t("permission.none")}</option>
                    <option value="read">{t("permission.read")}</option>
                    <option value="write">{t("permission.write")}</option>
                  </select></label>
                  <button id="save-grant" disabled></button>
                </div>
              </form>
              <p id="grant-info" role="status"></p>
            </section>
                <section id="people-app-management" class="access-block" aria-labelledby="people-app-heading" hidden>
                  <h3 id="people-app-heading">{t("people.appAccess")}</h3>
                  <p id="people-app-description">{t("people.appAccessSummary")}</p>
                  <div id="people-management-toggle"></div>
                </section>
              </section>
              <section id="people-inbox" class="people-pane" hidden>
                <p id="inbox-intro" class="muted">{t("participants.inboxIntro")}</p>
            <section id="agent-inbox" class="access-block" hidden>
              <select id="inbox-agent" aria-label={t("participants.inboxWhichAgent")} autocomplete="off" hidden></select>
              <form id="inbox-form" class="access-block" autocomplete="off" hidden>
                <label>{t("participants.inboxMode")}<select id="inbox-mode" aria-describedby="inbox-method"></select></label>
                <p id="inbox-method"></p>
                <div id="inbox-options" class="access-block" hidden>
                  <div>
                    <h3 id="inbox-room-label">{t("participants.inboxRooms")}</h3>
                    <div id="inbox-rooms" role="group" aria-labelledby="inbox-room-label"></div>
                  </div>
                  <div class="access-row">
                    <label>{t("participants.inboxOtherAi")}<select id="inbox-mentions">
                      <option value="off">{t("participants.inboxExclude")}</option>
                      <option value="on">{t("participants.inboxMentions")}</option>
                    </select></label>
                  </div>
                  <div class="access-row">
                    <label>{t("participants.inboxBatchDelay")}
                      <input id="inbox-delay" type="number" inputmode="numeric" min="0" max="60" step="1" required />
                    </label>
                    <label>{t("participants.inboxRate")}
                      <input id="inbox-rate" type="number" inputmode="numeric" min="1" max="60" step="1" required />
                    </label>
                  </div>
                </div>
                <InkAction id="save-inbox" type="submit" mark="confirm" label={t("participants.inboxSave")} disabled />
              </form>
              <p id="inbox-note" role="status"></p>
              <button id="reload-inbox" class="mini" type="button" hidden>{t("participants.inboxReload")}</button>
              <details id="generic-webhook" class="access-block" hidden>
                <summary>{t("webhook.title")}</summary>
                <p id="generic-webhook-state" role="status"></p>
                <form id="generic-webhook-form" class="access-block" autocomplete="off" hidden>
                  <label>{t("webhook.receiver")}<input type="url" id="generic-webhook-url" required maxlength={512} placeholder="https://" autocapitalize="none" spellcheck="false" /></label>
                  <label>{t("webhook.agentKind")}<select id="generic-webhook-kind">
                    <option value="other">{t("webhook.other")}</option>
                    <option value="claude_code">Claude Code</option>
                    <option value="codex">Codex</option>
                  </select></label>
                  <p>{t("webhook.previewHint")}</p>
                  <div class="row">
                    <button type="submit" id="generic-webhook-save">{t("common.save")}</button>
                    <button type="button" id="generic-webhook-test" class="mini" hidden>{t("webhook.test")}</button>
                  </div>
                </form>
                <form id="generic-webhook-scope" class="access-block" hidden>
                  <p id="generic-webhook-scope-label">{t("webhook.scope")}</p>
                  <div id="generic-webhook-rooms" role="group" aria-labelledby="generic-webhook-scope-label"></div>
                  <button type="submit">{t("webhook.applyScope")}</button>
                </form>
                <button type="button" id="generic-webhook-remove" class="mini danger" hidden>{t("common.remove")}</button>
                <div id="generic-webhook-issued" class="card" hidden>
                  <p>{t("webhook.oneTime")}</p>
                  <textarea id="generic-webhook-secret" aria-label={t("webhook.signingSecret")} readonly rows={3} autocomplete="off" spellcheck="false"></textarea>
                  <div class="row">
                    <button type="button" id="generic-webhook-copy">{t("common.copy")}</button>
                    <button type="button" id="generic-webhook-dismiss">{t("common.close")}</button>
                  </div>
                </div>
              </details>
            </section>
              </section>
              <section id="people-audit" class="people-pane" hidden>
                <div id="management-audit-list"></div>
              </section>
            </div>
          </div>
        </section>
        <section id="settings" class="pane" hidden={props.route() !== "settings"}>
          <div class="content">
            <section class="card" aria-labelledby="account-title">
              <h2 id="account-title">{t("settings.account")}</h2>
              <div id="identity">
                <span class="avatar mine"><svg class="icon" aria-hidden="true"><use href="#person-icon"/></svg></span>
                <span class="who"><strong id="identity-name"></strong><bdi id="identity-id"></bdi></span>
                <span id="identity-role"></span>
                <button id="edit-profile" class="plain" type="button" aria-label={t("profile.edit")} aria-expanded="false" aria-controls="profile-editor"><svg class="icon" aria-hidden="true"><use href="#rename-icon"/></svg></button>
              </div>
              <form id="profile-editor" autocomplete="off" hidden>
                <label>{t("common.displayName")}<input id="profile-name" required /></label>
                <label>{t("common.userId")}
                  <span class="profile-address">
                    <span aria-hidden="true">@</span>
                    <input id="profile-handle" autocapitalize="none" autocorrect="off" spellcheck="false" dir="ltr" aria-describedby="profile-format" required />
                  </span>
                </label>
                <small id="profile-format">{t("profile.handleFormat")}</small>
                <p id="profile-error" class="danger" role="alert"></p>
                <div class="row">
                  <InkAction id="profile-cancel" mark="cancel" label={t("common.cancel")} />
                  <InkAction id="profile-save" type="submit" mark="confirm" label={t("common.save")} disabled />
                </div>
              </form>
            </section>
            <SettingsNavigation open={props.open} />
            <label class="card" for="app-language">{t("settings.language")}
              <select id="app-language" value={localePreference()}
                ref={field => { field.onchange = () => setLocalePreference(field.value); }}>
                <option value="system">{t("settings.systemLanguage")}</option>
                {Object.entries(languageNames).map(([tag, label]) => <option value={tag} lang={tag}>{label}</option>)}
              </select>
            </label>
            <label class="card" for="theme">{t("settings.appearance")}
              <select id="theme">
                <option value="system">{t("settings.themeSystem")}</option>
                <option value="light">{t("settings.themeLight")}</option>
                <option value="dark">{t("settings.themeDark")}</option>
              </select>
            </label>
            <div class="card" id="my-avatar">
              <h2>{t("profile.avatar")}</h2>
              <div class="profile-controls">
                <div id="avatar-current"></div>
                <img id="avatar-preview" width={78} height={78} alt={t("profile.imagePreview")} hidden />
                <div class="avatar-controls" data-avatar-picker>
                  <input id="avatar-photo" type="file" accept="image/png,image/jpeg,image/webp" hidden />
                  <input id="avatar-camera" type="file" accept="image/*" capture="environment" hidden />
                  <input id="avatar-file" type="file" accept=".png,.jpeg,.jpg,.webp" hidden />
                  <button id="avatar-pick" type="button" aria-haspopup="dialog" aria-controls="avatar-menu" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#photo-icon"/></svg>{t("profile.chooseImage")}</button>
                  <button id="avatar-clear" type="button" aria-haspopup="dialog" aria-controls="avatar-menu" aria-expanded="false" hidden><svg class="icon" aria-hidden="true"><use href="#restore-icon"/></svg>{t("common.remove")}</button>
                  <InkAction id="avatar-cancel" mark="cancel" label={t("common.cancel")} hidden />
                  <InkAction id="avatar-save" mark="confirm" label={t("common.save")} hidden />
                </div>
              </div>
              <p>{t("profile.avatarHint")}</p>
              <p role="status" id="avatar-status"></p>
            </div>
            <section class="card" id="app-release" aria-labelledby="app-release-title" hidden>
              <div class="release-row">
                <div><h2 id="app-release-title">{t("release.appVersion")}</h2><bdi id="current-release" dir="ltr"></bdi></div>
                <button id="apply-release" type="button"><svg class="icon" aria-hidden="true"><use href="#refresh-icon"/></svg><span>{t(props.releaseLabel())}</span></button>
              </div>
              <p id="release-status" role="status" hidden></p>
              <div data-owner>
                <button id="copy-layout-check" class="mini" type="button">{t("release.copyLayoutDiagnostic")}</button>
                <output id="layout-check-result" role="status"></output>
                <code id="layout-check-text" hidden></code>
              </div>
            </section>
            <div class="card"><button id="logout"><svg class="icon" aria-hidden="true"><use href="#logout-icon"/></svg>{t("auth.signOut")}</button></div>
          </div>
        </section>
        <section id="settings-notifications" class="pane settings-subpage" hidden={props.route() !== "settings-notifications"}>
          <div class="content">
            <section class="card" aria-labelledby="push-device-heading">
              <h2 id="push-device-heading">{t("push.thisDevice")}</h2>
              <p id="push-device-state" role="status">{t("common.loading")}</p>
              <div class="row">
                <button type="button" id="push-enable" hidden><svg class="icon" aria-hidden="true"><use href="#bell-icon"/></svg><span id="push-enable-label">{t("push.enable")}</span></button>
                <button type="button" id="push-disable" class="quiet" hidden>{t("push.disable")}</button>
              </div>
            </section>
            <form class="card access-block" id="push-preferences" hidden>
              <h2>{t("push.choose")}</h2>
              <label class="row"><input id="push-mentions" type="checkbox"/>{t("push.mentions")}</label>
              <label class="row"><input id="push-replies" type="checkbox"/>{t("push.replies")}</label>
              <label class="row"><input id="push-posts" type="checkbox"/>{t("push.posts")}</label>
              <label id="push-approvals-row" class="row" hidden><input id="push-approvals" type="checkbox"/>{t("push.approvals")}</label>
              <InkAction id="push-save" type="submit" mark="confirm" label={t("common.save")} disabled />
              <p id="push-preference-state" role="status"></p>
            </form>
          </div>
        </section>
        <section id="settings-security" class="pane settings-subpage" hidden={props.route() !== "settings-security"}>
          <div class="content">
            <section class="card" id="keys">
              <h2>{t("security.passkeys")}</h2>
              <label for="return-lock">{t("security.lockWhenReturning")}
                <select id="return-lock">
                  <option value="off">{t("security.lockOff")}</option>
                  <option value="on">{t("security.lockOn")}</option>
                </select>
              </label>
              <div id="key-list"></div>
              <button id="passkey-add" type="button" aria-describedby="key-status"
                class={initialPasskeyAction() ? "ink-action" : undefined}
                aria-label={passkeyActionLabel()} title={passkeyActionLabel()}>
                {passkeyActionGlyph}<span class={initialPasskeyAction() ? "ink-action-label" : undefined}>{passkeyActionLabel()}</span>
              </button>
              <p id="key-status" role="status">{props.keyStatus()?.()}</p>
            </section>
            <section class="card" id="sessions" aria-labelledby="sessions-heading">
              <h2 id="sessions-heading">{t("security.sessions")}</h2>
              <div id="session-list" role="list"></div>
              <button id="sessions-revoke-others" type="button" class="quiet danger" hidden>{t("security.signOutOthers")}</button>
              <p id="sessions-status" role="status"></p>
            </section>
          </div>
        </section>
        <section id="settings-archive" class="pane settings-subpage" hidden={props.route() !== "settings-archive"}>
          <div class="content">
            <ArchiveRooms state={props.archiveState} openArchive={props.openArchive} archiveMenu={props.archiveMenu}
              restoreArchive={props.restoreArchive} reloadArchive={props.reloadArchive} />
          </div>
        </section>
        <section id="settings-data" class="pane settings-subpage" hidden={props.route() !== "settings-data"}>
          <div class="content">
            <div class="card"><h2>{t("data.aiPosting")}</h2><p id="pause-info"></p><p id="usage"></p></div>
            <div class="card">
              <h2>{t("data.export")}</h2>
              <p id="export-note">{t("data.exportHint")}</p>
              <p id="export-detail">{t("data.exportContents")}</p>
              <button id="export" aria-describedby="export-note export-detail"><svg class="icon" aria-hidden="true"><use href="#download-icon"/></svg>{t("data.exportAll")}</button>
              <span id="progress" role="status"></span>
              <label>{t("data.exportRoomLabel")}<select id="export-room"></select></label>
              <button id="markdown" aria-describedby="export-note" disabled><svg class="icon" aria-hidden="true"><use href="#download-icon"/></svg>{t("data.exportRoom")}</button>
              <span id="md-progress" role="status"></span>
            </div>
          </div>
        </section>
        </div>
      </div>
    </>
  );
}

export function mountSettings(host: HTMLDialogElement, actions: SettingsActions) {
  const [route, setRoute] = createSignal<SettingsPage>();
  const [passkeyAddLabel, setPasskeyAddLabel] = createSignal<MessageKey>("security.addPasskey");
  const [keyStatus, setKeyStatus] = createSignal<() => string>();
  const [releaseLabel, setReleaseLabel] = createSignal<MessageKey>("release.check");
  const [peopleHeading, setPeopleHeading] = createSignal<MessageKey>("settings.participants");
  const [archiveState, setArchiveState] = createSignal<ArchiveState>({ rows: [], load: "loading" });
  const dispose = render(() =>
    <Settings {...actions} route={route} passkeyAddLabel={passkeyAddLabel} keyStatus={keyStatus} releaseLabel={releaseLabel}
      archiveState={archiveState} peopleHeading={peopleHeading} />, host);
  return {
    route,
    archiveState,
    peopleHeading(key: MessageKey) { flush(() => setPeopleHeading(key)); },
    updateArchive(next: Partial<ArchiveState>) { flush(() => setArchiveState(current => ({ ...current, ...next }))); },
    keyStatus(next?: () => string) { flush(() => setKeyStatus(() => next)); },
    passkeyLabel(key: MessageKey) { flush(() => setPasskeyAddLabel(key)); },
    releaseLabel(key: MessageKey) { flush(() => setReleaseLabel(key)); },
    // The existing controller restores focus/scroll and opens the native
    // dialog in this same input event, after the new visible pane is committed.
    setRoute(next?: SettingsPage) { flush(() => setRoute(next)); },
    dispose,
  };
}
