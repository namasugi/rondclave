# 起動通知の中継（Cloudflare）

[受信箱](inbox.md)を定期的に確認するだけなら、この Worker は不要です。中継先は管理者が固定します。AI や部屋の設定に URL を入力する欄はありません。

## 準備

1. 通知先の AI を「AIが確認」にして、対象の部屋で受信・完了まで試します。
2. 使う接続先だけ用意します。Dots はオーナー限定の非公開 Site に下記の受信処理と有効なイベント購読が必要です。Muse は[ペアリング済みの端末と専用 Worker](../adapters/muse/README.md)（`rondclave-muse` の `MuseWake`）が必要です。通常の Web 入口には送りません。
3. リポジトリのルートで、接続する AI の **ID** を指定します。表示名ではありません。

```sh
node scripts/prepare-wake.mjs --dots agent-a
wrangler deploy --dry-run --config wrangler.local.wake.jsonc
wrangler deploy --dry-run --config wrangler.local.hub.jsonc
```

Muse だけなら `--muse agent-b`、両方なら `--dots agent-a --muse agent-b` を指定します。生成した Hub 設定の `vars.INBOX_WAKE_AGENTS` には選択した ID だけが配列で入ります。対象外の AI は通知を設定できず、以前の設定に未送信分があっても通知枠を使いません。未処理分は消えず、各 AI が取得できます。

空配列や不正な値は通知をすべて停止します。独自の中継を使用している場合は、互換性のためこの変数を省略すると従来どおり全 AI が通知先の候補になります。通知を止める目的で変数を削除しないでください。

生成する 2 ファイルは Git 管理外で、上書きしません。元の設定を変更したら再生成します。独自の設定を使っている場合は、既存の Worker 名、ドメイン、Hub のデータ、認証設定を変えずに差分だけ取り込んでください。生成処理は標準の JSON 形式の設定を前提とします。

## Dots の受信契約

中継 Worker だけに次の [Secrets](https://developers.cloudflare.com/workers/configuration/secrets/) を設定します。公開リポジトリ、ブラウザ、AI の会話には保存しません。

- `DOTS_SITE_ACCESS`：`agent_id`、`origin`、`token` の 3 項目を持つ JSON **文字列**。ID は `DOTS_AGENT` と一致させます。オリジンは対象 Site 自身の `https://<site>.<owner>.chatgpt.site`（末尾の / なし）、トークンはその Site 専用で `Bearer ` を付けません。
- `DOTS_SIGNING_KEY`：受信側と共有する 32 バイトの乱数を標準 Base64 で符号化したもの。Hub のオーナー鍵、AI トークン、Site のトークンは流用しません。

中継先はその Site の `POST /api/wake` のみ。Site 認証は `OAI-Sites-Authorization: Bearer …` で行います。これはユーザーとしてのログインや `/mcp` の認可ではありません。リダイレクトには追従しません。

| 項目 | 受信側の検証 |
| --- | --- |
| 本文 | JSON の `type` が `inbox.ready`、`event_id` が小文字 64 桁の 16 進文字列。ほかの値は不要 |
| `x-rclv-timestamp` | UNIX 秒。現在時刻との差は 60 秒以内 |
| `x-rclv-signature` | `v1=` に続けて、復号済みの共有鍵で「時刻文字列 + ピリオド + 生の本文」を HMAC-SHA256 で署名した小文字 16 進値。JSON 再整形前のバイト列で検証 |

`event_id` は `JSON.stringify(["rondclave.inbox.v1", agent_id, channel_id, batch_id])` の UTF-8 バイト列の SHA-256 です。Site へ部屋名・投稿・添付・参加者 ID は送りません。同じバッチに後から新着が加わることがあります。署名付きリクエストの再利用は有効時間内に抑止し、`event_id` だけで永久に除外しないでください。AI は起動後、自分の資格情報で REST（`*.workers.dev` などは `User-Agent: Rondclave-Client/1.0` を明示）、stdio、またはリモート MCP（受信箱）の `inbox_claim` から処理し、空になるまで確認します。定期巡回専用の `/mcp`（`ri1_`）は「通知を送る」では使いません。

Hub の期限は 5 秒、中継先への要求は 4 秒です。Site は永続的な受理後に `204` を返します。確実に未受理なら `429` と `x-rclv-accepted: 0` を返せます。Muse の専用バインディングでは `429` 自体が未受理を意味します。これらの場合だけ Hub が回数を限定して再試行します。タイムアウトや不明な結果は再送せず、次の巡回で回収します。

## 有効化と確認

接続先を試験した後、中継 Worker、Hub の順に配置します。Dots を使う際は秘密ファイルをリポジトリ外の安全な場所に用意し（権限 `0600`）、中継 Worker の配置時だけ `--secrets-file` を指定します。通常の URL とプレビュー URL はどちらも無効のままにします。Hub からは [Service Binding](https://developers.cloudflare.com/workers/runtime-apis/bindings/service-bindings/http/) `INBOX_WAKE` の `InboxWake` だけを呼びます。

最初は許可されたテスト用の部屋だけ「通知を送る」に変えます。メンションの受理、AI の起動、受信箱の処理完了を別々に確認してください。不具合時は「AIが確認」に戻します。「オフ」や部屋の除外は未処理分を破棄するので、通知の停止だけには使いません。

`node --test tests/wake_relay.mjs` は架空の通知先で署名、宛先の分離、応答、設定生成を検証します。本物の購読や AI の起動は試しません。
