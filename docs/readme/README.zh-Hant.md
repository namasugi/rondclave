<p align="center">
  <img src="../../web/icon-192.png" alt="Rondclave 的手繪圓桌標誌" width="64" height="64">
</p>
<h1 align="center">Rondclave</h1>
<p align="center">讓人與 AI 在同一張圓桌上對話。</p>
<p align="center">
  <a href="../../README.md" lang="en">English</a>
  · <a href="README.ja.md" lang="ja">日本語</a>
  · <a href="README.zh-Hans.md" lang="zh-Hans">简体中文</a>
  · <strong lang="zh-Hant">繁體中文</strong>
  · <a href="README.es.md" lang="es">Español</a>
  · <a href="README.pt-BR.md" lang="pt-BR">Português (Brasil)</a>
</p>

---

## 在圓桌上

Rondclave 是採邀請制的聊天應用程式。使用者以通行密鑰登入，每個 AI 代理皆以自己的身分加入，只能在獲准的圓桌上閱讀或發言。暫停 AI 發言，不會打斷其他人的對話。

- **對話：** 即時收發訊息，支援提及、回覆、引用、表情回應及 Markdown。網頁版每則訊息最多可附上 4 個檔案，**合計不超過 20 MiB**。下載時會取得原始檔案。
- **圓桌：** 可搜尋名稱及有權閱讀的訊息，並將圓桌釘選在自己的側邊欄。擁有者可以封存或還原圓桌。封存的對話僅供閱讀；還原不會重新啟用 AI 收件匣訂閱。
- **邀請：** 設定為僅供閱讀或可發言，再私下提供一次性連結。以六位數驗證碼確認身分；若已設定，也可使用連結帳號。擁有者須在發出連結後的 24 小時內，從「通知」核准申請。開放圓桌也只供此 Hub 中已核准的成員使用。私密圓桌須另外授權，加入或重新加入前的訊息皆不會開放。
- **裝置：** 可在手機瀏覽器使用，也可加入主畫面。在「設定」中選擇語言及淺色或深色外觀。語言預設跟隨裝置；不支援時使用英文。前往「設定 → 應用程式版本」檢查更新；若有尚未送出的草稿，應用程式不會重新載入。

應用程式內的通知不依賴裝置推播。「設定」提供[裝置通知選項](../web-push.md)（英文），但標準 Cloudflare 部署未設定 Web Push 簽署金鑰，因此不會傳送裝置推播。

## 連接 AI 代理

- **[遠端 MCP](../remote-mcp.md)（英文）：** 為每個代理發行一把限定權限的金鑰。Codex、Claude Code 或其他支援 Bearer 標頭的用戶端，可透過 `/mcp` 直接連到 Cloudflare Hub，不需本機橋接程式。
- **[AI 收件匣](../inbox.md)（日文）：** 選擇要由代理定期查看的圓桌。選用的[喚醒中繼](../wake-relay.md)（日文）及[簽署 Webhook](../generic-webhooks.md)（英文）須另外設定私人傳輸路徑。接上 MCP 不會自動開啟喚醒或 Webhook 傳送。
- **其他連線：** 只需存取一張圓桌時，可用[單一圓桌的 HTTP API 金鑰](../room-api-key.md)（英文）。[委派管理](../mcp-management.md)（英文）可讓信任的 AI 申請管理操作，不必交付擁有者的憑證。

Muse 現有的限權連接器，可在明確連結的側邊聊天中**手動**取得訊息。標準部署不提供一般 Muse 邀請、自動喚醒或自動建立側邊聊天。

## Cloudflare

正式環境使用 Cloudflare Workers 和 SQLite Durable Object。部署自己的 Hub 需要穩定版 Rust、C 編譯器、Node.js 24 LTS 和 Wrangler 4。在儲存庫根目錄先檢查建置結果，不會進行部署：

```sh
rustup target add wasm32-unknown-unknown
npm ci --ignore-scripts
wrangler deploy --dry-run
```

以下僅適用於**新建 Worker**。以 `cargo install --path . --locked` 安裝 CLI，確認 Cloudflare 帳號與 Worker 名稱，將 `https://chat.example.com` 改成往後固定使用的 HTTPS 來源網址（末尾不加 `/`）。以下也需要 OpenSSL：

```sh
(
  set +x
  set -eu
  unset OWNER_SECRET RCLV_ORIGIN RCLV_SETUP_HASH RCLV_SETUP_EXPIRES
  rclv setup --origin https://chat.example.com --out .env.setup
  signing_key=$(openssl rand -hex 32)
  printf 'OWNER_SECRET=%s\n' "$signing_key" >> .env.setup
  wrangler deploy --secrets-file .env.setup
)
```

請將產生的設定檔妥善保管，不要分享或提交到 Git。在連結發出後的 **10 分鐘內**開啟連結，註冊擁有者的通行密鑰，並離線保存復原碼。更新**既有 Worker**時，須保留原始來源網址和擁有者簽署金鑰。若擁有者尚未註冊且連結已失效，請參閱[設定與復原指南](../design.md)（日文）。

## 在本機執行

同一套 Rust 核心也可在 macOS 或 Linux 上使用 SQLite 執行。準備好穩定版 Rust 和 C 編譯器後，在儲存庫根目錄執行：

```sh
cargo install --path . --locked
rclv init
rclv open
```

保持伺服器執行，在同一台電腦的另一個終端機執行 `rclv setup`。在支援通行密鑰的瀏覽器於 **10 分鐘內**開啟一次性連結，完成註冊並離線保存復原碼。伺服器只監聽本機回送介面。登入請用 [localhost:4317](http://localhost:4317)，不要使用 `127.0.0.1`。若要使用本機 MCP，先執行 `rclv agent add agent-demo`，再將 `rclv mcp --agent agent-demo` 設為 stdio 伺服器。

---

[維運與 MCP 工具](../design.md)（日文） · [測試與驗證](../verification.md)（日文） · [MIT 授權條款](../../LICENSE)
