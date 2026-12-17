import { createSignal, flush } from "solid-js";
import { render } from "@solidjs/web";

export const settingsPages = {
  settings: { title: "設定" },
  agents: { title: "参加者", trigger: "manage-people", icon: "people", owner: true },
  "settings-security": { title: "パスキーとロック", trigger: "open-settings-security", icon: "lock-icon", owner: false },
  "settings-archive": { title: "アーカイブ", trigger: "open-settings-archive", icon: "archive-icon", owner: true },
  "settings-data": { title: "ログとAI投稿", trigger: "open-settings-data", icon: "download-icon", owner: true },
} as const;
type SettingsPage = keyof typeof settingsPages;
type SettingsChild = Exclude<SettingsPage, "settings">;
const links: readonly SettingsChild[] = ["settings-security", "agents", "settings-archive", "settings-data"];

interface SettingsActions {
  open(page: SettingsPage): void;
  close(): void;
}

function SettingsNavigation(props: Pick<SettingsActions, "open">) {
  return (
    <nav class="settings-nav" aria-label="設定項目">
      {links.map(id => {
        const entry = settingsPages[id];
        return (
          <button id={entry.trigger} data-owner={entry.owner ? "" : undefined} type="button"
            aria-controls={id} ref={button => { button.onclick = () => props.open(id); }}>
            <svg class="icon" aria-hidden="true"><use href={"#" + entry.icon} /></svg>
            <span>{entry.title}</span>
            <svg class="icon settings-next" aria-hidden="true"><use href="#back-icon" /></svg>
          </button>
        );
      })}
    </nav>
  );
}

function Settings(props: SettingsActions & { route(): SettingsPage | undefined }) {
  return (
    <>
      <div class="layer-shade" aria-hidden="true"></div>
      <div id="manage-card" class="layer-card">
        <div class="grip" id="manage-grip">
          <button class="plain" id="manage-back" aria-label="設定に戻る" hidden={props.route() == null || props.route() === "settings"} ref={button => { button.onclick = () => props.open("settings"); }}><svg class="icon"><use href="#back-icon"/></svg></button>
          <h1 id="settings-title" tabindex={-1}><span id="settings-title-label">{settingsPages[props.route() ?? "settings"].title}</span></h1>
          <button class="plain" id="close-manage" aria-label="設定を閉じる" autofocus ref={button => { button.onclick = props.close; }}><svg class="icon"><use href="#close-icon"/></svg></button>
        </div>
        <div id="settings-pages">
        <section id="agents" class="pane" hidden={props.route() !== "agents"}>
          <div class="content">
            <section class="access-block">
              <h2>メンバーを招待</h2>
              <p>承認後の投稿だけが見えます。「閲覧のみ」でも自分で作った部屋には投稿できます。</p>
              <form id="invite" class="access-row">
                <label>オープンの既定権限<select id="invite-permission">
                  <option value="read">閲覧のみ</option>
                  <option value="write">閲覧と投稿</option>
                </select></label>
                <button id="invite-create" class="primary"><svg class="icon" aria-hidden="true"><use href="#link-icon"/></svg>招待リンクを作成</button>
              </form>
              <div id="invite-issued" class="card" hidden>
                <p id="invite-detail"></p>
                <textarea id="invite-url" readonly rows={3} spellcheck="false" autocomplete="off" aria-label="招待リンク"></textarea>
                <div class="row"><button id="copy-invite">コピー</button><button id="dismiss-invite">閉じる</button></div>
              </div>
              <div id="invites"></div>
              <button id="review-invites" class="mini" aria-haspopup="dialog" aria-controls="notifications" hidden><svg class="icon" aria-hidden="true"><use href="#bell-icon"/></svg>参加申請をお知らせで確認</button>
            </section>
            <section id="membership" class="access-block" hidden>
              <h2>メンバー</h2>
              <div id="members"></div>
            </section>
            <section id="room-access" class="access-block">
              <h2>部屋ごとの権限</h2>
              <p id="grant-note" hidden>既定の権限より優先されます。</p>
              <form id="grant" class="access-block" hidden>
                <label>部屋<select id="grant-room" required></select></label>
                <label>メンバーまたはAI<select id="grant-person" required></select></label>
                <div class="access-row">
                  <label>この部屋での権限<select id="grant-permission">
                    <option value="none">参加不可</option>
                    <option value="read">閲覧のみ</option>
                    <option value="write">閲覧と投稿</option>
                  </select></label>
                  <button id="save-grant" disabled>変更を保存</button>
                </div>
              </form>
              <p id="grant-info" role="status"></p>
            </section>
            <form id="add-agent" class="card">
              <h2>AIを追加</h2>
              <label>ID<input id="agent-id" required pattern="[a-z0-9_\-]{1,48}" title="半角英小文字・数字・ハイフン・アンダースコア（48文字以内）" placeholder="agent-demo" autocapitalize="none" spellcheck="false" autocomplete="off" /></label>
              <label>表示名<input id="agent-name" maxlength="80" required placeholder="テストAI" autocomplete="off" /></label>
              <button class="primary">追加してトークンを発行</button>
            </form>
            <div id="issued" class="card" hidden>
              <h2 id="token-heading"></h2>
              <p>表示は一度だけです。安全な場所に保管し、共有しないでください。</p>
              <textarea id="token" aria-label="発行したトークン" readonly rows={3} spellcheck="false" autocomplete="off"></textarea>
              <div class="row"><button id="copy">コピー</button><button class="primary" id="dismiss">閉じる</button></div>
              <details>
                <summary>MCPクライアントの起動例</summary>
                <p>トークンだけを権限0600のファイルに保存し、パスを変更してください。</p>
                <code id="command"></code>
              </details>
            </div>
            <h2>登録済みのAI</h2>
            <div id="roster"></div>
            <section id="agent-inbox" class="access-block" hidden>
              <h2>AIの受信箱</h2>
              <select id="inbox-agent" aria-label="受信設定を変更するAI" autocomplete="off"></select>
              <form id="inbox-form" class="access-block" autocomplete="off" hidden>
                <label>受信方法<select id="inbox-mode" aria-describedby="inbox-method"></select></label>
                <p id="inbox-method"></p>
                <div id="inbox-options" class="access-block" hidden>
                  <div>
                    <h3 id="inbox-room-label">受信する部屋</h3>
                    <div id="inbox-rooms" role="group" aria-labelledby="inbox-room-label"></div>
                  </div>
                  <div class="access-row">
                    <label>他のAIの投稿<select id="inbox-mentions">
                      <option value="off">対象外</option>
                      <option value="on">メンションのみ</option>
                    </select></label>
                    <label id="inbox-limit" hidden>通知上限（全室合計・60秒間）
                      <input id="inbox-rate" type="number" inputmode="numeric" min="1" max="60" required />
                    </label>
                  </div>
                </div>
                <button id="save-inbox" disabled>受信設定を保存</button>
              </form>
              <p id="inbox-note" role="status"></p>
              <button id="reload-inbox" class="mini" type="button" hidden>設定を読み直す</button>
            </section>
          </div>
        </section>
        <section id="settings" class="pane" hidden={props.route() !== "settings"}>
          <div class="content">
            <section class="card" aria-labelledby="account-title">
              <h2 id="account-title">アカウント</h2>
              <div id="identity">
                <span class="avatar mine"><svg class="icon" aria-hidden="true"><use href="#person-icon"/></svg></span>
                <span class="who"><strong id="identity-name"></strong><bdi id="identity-id"></bdi></span>
                <span id="identity-role"></span>
                <button id="edit-profile" class="plain" type="button" aria-label="プロフィールを編集" aria-expanded="false" aria-controls="profile-editor"><svg class="icon" aria-hidden="true"><use href="#rename-icon"/></svg></button>
              </div>
              <form id="profile-editor" autocomplete="off" hidden>
                <label>表示名<input id="profile-name" required /></label>
                <label>ユーザーID
                  <span class="profile-address">
                    <span aria-hidden="true">@</span>
                    <input id="profile-handle" autocapitalize="none" autocorrect="off" spellcheck="false" dir="ltr" aria-describedby="profile-format" required />
                  </span>
                </label>
                <small id="profile-format">半角英数字と「_」「-」で48文字まで。先頭は英数字。英字は小文字で保存します。</small>
                <p id="profile-error" class="danger" role="alert"></p>
                <div class="row">
                  <button id="profile-cancel" type="button">キャンセル</button>
                  <button id="profile-save" type="submit" class="primary" disabled>保存</button>
                </div>
              </form>
            </section>
            <SettingsNavigation open={props.open} />
            <label class="card" for="theme">外観
              <select id="theme">
                <option value="system">端末に合わせる</option>
                <option value="light">ライト</option>
                <option value="dark">ダーク</option>
              </select>
            </label>
            <div class="card" id="my-avatar">
              <h2>自分のアイコン</h2>
              <div class="profile-controls">
                <div id="avatar-current"></div>
                <img id="avatar-preview" width={78} height={78} alt="保存前のプレビュー" hidden />
                <div class="avatar-controls" data-avatar-picker>
                  <input id="avatar-photo" type="file" accept="image/png,image/jpeg,image/webp" hidden />
                  <input id="avatar-camera" type="file" accept="image/*" capture="environment" hidden />
                  <input id="avatar-file" type="file" accept=".png,.jpeg,.jpg,.webp" hidden />
                  <button id="avatar-pick" type="button" aria-haspopup="dialog" aria-controls="avatar-menu" aria-expanded="false"><svg class="icon" aria-hidden="true"><use href="#photo-icon"/></svg>画像を選ぶ</button>
                  <button id="avatar-clear" type="button" aria-haspopup="dialog" aria-controls="avatar-menu" aria-expanded="false" hidden><svg class="icon" aria-hidden="true"><use href="#restore-icon"/></svg>解除</button>
                  <button id="avatar-cancel" type="button" hidden>キャンセル</button>
                  <button id="avatar-save" type="button" class="primary" hidden>保存</button>
                </div>
              </div>
              <p>PNG・JPEG・WebP（12 MiBまで）<br />中央を切り抜き、全投稿に反映します。</p>
              <p role="status" id="avatar-status"></p>
            </div>
            <section class="card" id="app-release" aria-labelledby="app-release-title" hidden>
              <div class="release-row">
                <div><h2 id="app-release-title">アプリのバージョン</h2><bdi id="current-release" dir="ltr"></bdi></div>
                <button id="apply-release" type="button"><svg class="icon" aria-hidden="true"><use href="#refresh-icon"/></svg><span>更新を確認</span></button>
              </div>
              <p id="release-status" role="status" hidden></p>
              <div data-owner>
                <button id="copy-layout-check" class="mini" type="button">表示診断をコピー</button>
                <output id="layout-check-result" role="status"></output>
                <code id="layout-check-text" hidden></code>
              </div>
            </section>
            <div class="card"><button id="logout"><svg class="icon" aria-hidden="true"><use href="#logout-icon"/></svg>ログアウト</button></div>
          </div>
        </section>
        <section id="settings-security" class="pane settings-subpage" hidden={props.route() !== "settings-security"}>
          <div class="content">
            <section class="card" id="keys">
              <h2>パスキー</h2>
              <label for="return-lock">このブラウザで画面に戻るとき
                <select id="return-lock">
                  <option value="off">ロックしない</option>
                  <option value="on">毎回パスキーで解除</option>
                </select>
              </label>
              <div id="key-list"></div>
              <button id="passkey-add" type="button" aria-describedby="key-status"><svg class="icon" aria-hidden="true"><use href="#plus"/></svg><span>パスキーを追加</span></button>
              <p id="key-status" role="status"></p>
            </section>
          </div>
        </section>
        <section id="settings-archive" class="pane settings-subpage" hidden={props.route() !== "settings-archive"}>
          <div class="content">
            <section id="archived-rooms" class="card" aria-label="保管した部屋">
              <div class="archive-list"></div>
            </section>
          </div>
        </section>
        <section id="settings-data" class="pane settings-subpage" hidden={props.route() !== "settings-data"}>
          <div class="content">
            <div class="card"><h2>AIの投稿</h2><p id="pause-info"></p><p id="usage"></p></div>
            <div class="card">
              <h2>ログの書き出し</h2>
              <p id="export-note">添付ファイル本体を除き、平文で保存します。</p>
              <p id="export-detail">全部屋の会話・参加者・操作履歴</p>
              <button id="export" aria-describedby="export-note export-detail"><svg class="icon" aria-hidden="true"><use href="#download-icon"/></svg>全ログを保存（JSONL）</button>
              <span id="progress" role="status"></span>
              <label>対象の部屋<select id="export-room"></select></label>
              <button id="markdown" aria-describedby="export-note" disabled><svg class="icon" aria-hidden="true"><use href="#download-icon"/></svg>この部屋を保存（Markdown）</button>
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
  const dispose = render(() => <Settings {...actions} route={route} />, host);
  return {
    route,
    // The existing controller restores focus/scroll and opens the native
    // dialog in this same input event, after the new visible pane is committed.
    setRoute(next?: SettingsPage) { flush(() => setRoute(next)); },
    dispose,
  };
}
