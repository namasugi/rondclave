# Rondclave のテスト

[セットアップ](readme/README.ja.md) · [運用と MCP ツール](design.md)

テストには一時的な Hub と試験用の認証情報を使います。Cloudflare 版もローカルの workerd で実行し、本番へのデプロイや実際の招待送信は行いません。

## 準備

安定版 Rust、C コンパイラ、Node.js 24 LTS、Wrangler 4、Python 3 と Python 版 Playwright を用意します。フロントエンドのビルド・検証のみなら Node.js 22.12 以上で動きますが、Wrangler には[別の動作要件](https://developers.cloudflare.com/workers/wrangler/install-and-update/#wrangler-system-requirements)があります。以下はリポジトリのルートで実行します。過去のテスト環境記録では Linux、Rust 1.100.1、Node.js 24、Wrangler 4.173.1 を使用していました。

```sh
rustup target add wasm32-unknown-unknown
npm ci --ignore-scripts
python3 -m playwright install chromium webkit
```

クライアントの再生成と `npm run client:check` には、`client/Cargo.toml` と同じバージョンの `wasm-bindgen-cli` が必要です。上記の `npm ci` でBinaryen 132.0.0とTerser 5.51.4が入ります。配信ファイルの検査（`npm run web:check`）とBrotli圧縮だけの更新には `wasm-bindgen-cli` は不要です。

```sh
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

追加のPythonパッケージは一部テストのみ必要です。`tests/ui/solid_payload.py` はPython標準ライブラリとNode.js（`node:zlib`）のみで動きます。`--sdk` 指定のMCP接続試験には `mcp`（1.29.0）と `httpx`、`tests/inbox_providers.py` には `websockets`（16以上）、`tests/ui/sso_invite.py` には `cryptography` が必要です。

`wrangler` が PATH にない場合は `WRANGLER`、`wasm-bindgen` が PATH にない場合は `WASM_BINDGEN` に実行ファイルを指定します。手元の Chromium を使う場合は `RONDCLAVE_CHROMIUM` に実行ファイルを指定できます。

## Web クライアント（Rust/Wasm）

メインのブラウザUIは `client/`（`rondclave-client`、`wasm32-unknown-unknown`）の Rust/Wasm で、`web-sys` を通じて DOM を直接操作します。構成の詳細は [`client/README.md`](../client/README.md) を参照してください。

- **生成物** — `web/client-bindings.js` は `wasm-bindgen` で生成し、Terserで縮小したJSです。Wasmは `wasm-opt -Oz` で最適化し、`/client.wasm` から `application/wasm` として配信します。辞書は `web/locales/` に6言語分（`en`、`ja`、`zh-Hans`、`zh-Hant`、`es`、`pt-BR`）あります。
- **起動** — `web/access.js` がURLのフラグメントとクエリを消去し、認証情報を付けずにWasmと選択言語の辞書を並行取得します。`web/app.js` はストリーミング初期化と `prepareLocale` の完了を待ってUIを起動します。以降はRustが未取得の辞書を必要に応じて読み込みます。Museの単体ページは独自の文言をRust内に持ち、外部の言語JSONを取得しません。
- **初回描画前・通知・ベンダー資産** — `/access.js`（生成済み `web/locale-boot.js` と `web/access.js`）がロケール決定、ローカライズされた `#boot-message`、`takePushLaunch`、URL フラグメント／クエリの即時消去とメモリ内トークン引き継ぎ、上記並列取得の開始を行います。`/theme.js` は描画前にテーマとメタカラーを適用します。`/push-sw.js` はプッシュ通知とクリック遷移専用で、`fetch` リスナーやキャッシュを持ちません。`web/vendor/` の Marked 18.4.1（字句解析のみ）と Unicode Emoji 18 データは各ライセンス文付きで配信し、描画・検索UIは `client/src/markdown.rs` と `client/src/emoji.rs` が担当します。
- **Brotli配信** — `scripts/precompress-web.mjs` で公開用の静的ファイル19種類を品質11で事前圧縮し、`web/br/` に保存します。非対応のブラウザには元の内容を返します。対象の応答には `Vary: Accept-Encoding` を付け、どちらの形式も明示的に拒否された場合は406を返します。
- **再訪時の通信** — Wasmと辞書だけに `Cache-Control: private, no-cache` と弱いETagを付けます。ブラウザが送る `If-None-Match` が一致すれば本文のない304を返します。ネイティブ版ではこの2種類についてHTTP/1.1のリクエストにHTTP/1.1と `Connection: close` で応答します。HTMLやJS、認証、チャット、その他のAPIの応答は引き続き `no-store` です。
- **Worker版** — クライアントの圧縮方式は `req.cf.clientAcceptEncoding` があれば優先します。Brotliの応答には `no-transform` を追加します。ローカルのWranglerはブラウザの複数指定を受けるとgzipへ変換する場合があり、明示的な `br` の指定と通常のブラウザの両方で検査します。
- **リリース識別子** — ネイティブ版は埋め込んだファイル、Worker版は公開ビルド入力からハッシュを計算します。両方とも `/app.js` の先頭に `runningAppRelease` を出力します。Worker版の `app.js` は `scripts/stamp-web-release.mjs` で識別子を付けた後に別途圧縮します。

```sh
npm run web:check                        # web/locale-boot.js、クライアント生成物、web/br/ の検査（CLI 不要）
npm run web:build                        # web/locale-boot.js、クライアント生成物、web/br/ を再生成
npm run client:build                     # web/client-bindings.js、web/client.wasm、web/locales/*.json、web/br/ を再生成
npm run client:check                     # 固定 wasm-bindgen-cli・binaryen・terser でバイト一致の再生成を検査
node scripts/precompress-web.mjs         # web/ 側の静的資産だけ更新した場合の web/br/ 再生成
node scripts/precompress-web.mjs --check # web/br/ の整合性検査
cargo build --locked
cargo clippy --manifest-path client/Cargo.toml --locked --lib --target wasm32-unknown-unknown -- -D warnings
node --test tests/static_assets.mjs
python3 tests/ui/rust_client.py
python3 tests/ui/solid_payload.py
python3 tests/ui/locale_loading.py
python3 tests/ui/startup_recovery.py
python3 tests/muse_solid_webkit.py
```

- `tests/static_assets.mjs` は、Worker の `staticAssetResponse` を Node で直接呼び、`Accept-Encoding` の `q` 交渉マトリクス、`406`、`cf.clientAcceptEncoding`、`If-None-Match` による `304`、`no-transform`、対象外資産の `no-store` 維持を検査します。
- `tests/ui/rust_client.py` は、Wasmのストリーミング初期化、CSP、Rustからのエクスポート、旧JS版が読み込まれないこと、部屋の表示や送信、設定、言語切り替えを検査します。ネイティブ版ではChromiumの通信記録から初回200、再訪304も確認します。
- `tests/ui/solid_payload.py` は、ネイティブとWorkerdの両方で19種類のファイルを22パスから取得し、Brotliの復号結果、キャッシュ方針、CSP、対象外ルートの扱いを検査します。ネイティブではHTTP/1.1の接続終了と304の `Content-Length` も確認します。
- `tests/ui/locale_loading.py` は、起動時に選択中の辞書だけを取得すること、切り替え時の追加取得と再利用、操作が重なった場合の優先順位、取得失敗後の再試行を検査します。
- `tests/ui/startup_recovery.py` は、Wasm または辞書の応答が遅い間の表示、取得失敗時の案内、再読み込みによる復帰、招待リンクの扱いを検査します。
- `tests/muse_solid_webkit.py` は、Muse の単体ページで Wasm のストリーミング初期化が成功し、メイン画面の言語 JSON を取得しないことを確認します。

### ベンチマーク

[正式版の実測結果と移植時の比較](client-benchmark.md)を再現するには、ローカル環境で次のコマンドを実行します。回線速度別の初回・再訪の計測にはリリースビルドを使い、ログイン後の操作計測にはデバッグビルドを使います。

```sh
cargo build --locked --release --bin rclv
python3 scripts/bench-client-network.py --rounds 3 --output target/client-network.json
python3 scripts/bench-client.py --engine chromium-default --rounds 5 --output target/client-bench.json
python3 scripts/bench-client.py --engine webkit --rounds 5 --output target/client-bench-webkit.json
```

過去の JS 実装はリポジトリ内にローカルコピーを残さず、Git のコミット `969341814ba9c6493b8a7f9ce9ce623220693006` で参照できます。

## コアとブリッジ

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --lib --target wasm32-unknown-unknown -- -D warnings
cargo test --locked
cargo build --locked
wrangler deploy --dry-run
```

```sh
python3 tests/e2e.py
python3 tests/e2e.py --cloud
python3 tests/e2e.py --recovery
```

`e2e.py` は HTTP と stdio MCP の両方を通し、本人確認、送信・再送、添付、停止・再開、既読、書き出し、ログアウトを検査します。`--cloud` はローカル HTTPS、`--recovery` は同じストレージで Worker を再起動し、メンテナンス時のアクセス制限とトークンの更新を検査します。

## AI の受信箱

```sh
python3 tests/inbox_bridge.py
python3 tests/inbox_http.py
python3 tests/ui/inbox.py
python3 tests/inbox_recovery.py
python3 tests/inbox_wake.py
node --test tests/wake_relay.mjs
python3 tests/inbox_providers.py
python3 tests/muse_web_http.py
python3 tests/muse_service_http.py
python3 tests/muse_service_ui.py
```

ローカルの workerd と Chromium の仮想パスキーを使います。実際の AI サービスには送信しません。

- `inbox_bridge.py`：同じ stdio プロセスでのツール一覧、ページ取得、返信、再送、待機、終了。
- `inbox_http.py`：受信箱専用キーの発行、既定オフ、HTTPS での認証、巡回、重複防止、停止と失効。Python の `mcp` パッケージ（1.29.0）を入れた環境では `--sdk` で公式クライアントからの接続も試せます。
- `ui/inbox.py`：「参加者」での受信設定、AI 用 REST API、権限変更、再起動後の未処理分。
- `inbox_recovery.py`：アラームの予約失敗、待機中の切断、処理中の重複通知の抑制と権限の取り消し。
- `inbox_wake.py`：模擬サービスへの通知後、55 秒と 70 秒の投稿を追加通知なしで受け取り、最後の発言から 60 秒で待機を終えること。実行時間は約 2 分半です。
- `wake_relay.mjs`：通知先の設定生成、署名、宛先の分離、再送条件。
- `inbox_providers.py`：Python の `websockets`（16 以上）が必要です。Dots 単独と Muse を追加した構成で、通知対象の選択画面・API、署名付き模擬受信、Muse の WebSocket、別の AI の HTTPS 巡回を検査します。[Muse 端末側の試験](../adapters/muse/README.md#local-test)は SDK の導入後に別途実行します。
- `muse_web_http.py`：部屋ごとに発行したキーの認証、受信、返信、無効化。
- `muse_room_actions_http.py`：紐づけた部屋の履歴・参加者・添付参照、追加同意を必要とする書き込み、再送、停止と失効。
- `muse_service_http.py`、`muse_service_ui.py`：[共有登録](muse-service.md)での部屋ごとの許可、過去ログの除外、返信先の照合、個別解除、キー更新。

## パスキーと招待

```sh
python3 tests/ui/auth_access.py
python3 tests/ui/auth_access.py --cloud
python3 tests/ui/return_lock.py
python3 tests/ui/return_lock.py --cloud
python3 tests/ui/mobile_account.py --cloud
python3 tests/ui/read_receipts.py
python3 tests/ui/browser.py
python3 tests/ui/browser.py --cloud
python3 tests/ui/realtime.py
python3 tests/ui/realtime.py --cloud
```

`auth_access.py` は Chromium の仮想認証器で、初回登録、ログイン、鍵の追加と削除、使い切りの復旧コードを検査します。別のブラウザーから参加を申請し、オーナーだけに表示される「お知らせ」の件数更新、番号不一致、承認と却下を確認します。

`realtime.py` はオーナーと参加者を同時に接続し、未参加の部屋や参加前の投稿の更新では受信データ自体がないこと、再接続時の差分取得、権限の取り消し、接続できないときの定期確認を検査します。

既定が「閲覧のみ」のメンバーでも、プライベートとオープンの両方の部屋を作って投稿でき、既存の部屋の権限は変わらないことを確認します。人と AI の権限を変えて、参加前の投稿が引用・検索・添付・サムネイル・リアクションからも見えないことを確認します。`browser.py` は画面幅を変え、通信失敗後の再試行も検査します。

## 招待時の SSO

この試験には Python の `cryptography` が必要です。

```sh
python3 -m pip install cryptography
python3 tests/ui/sso_invite.py
python3 tests/ui/sso_invite.py --cloud
```

ループバック内のテスト用 OpenID Connect プロバイダーを使い、認可コード、PKCE（S256）、RS256 署名の検証を通します。SSO 後もパスキー登録と承認が必要であること、メールアドレスの表示範囲、同一アドレスやアドレスなしの申請、承認後のパスキーによるログインを検査します。

## 表示と操作

```sh
python3 tests/markdown_render.py
python3 tests/ui/markdown_view.py
python3 tests/ui/chat_features.py
python3 tests/ui/keyboard_viewport.py
python3 tests/ui/delete_post.py
python3 tests/ui/emoji.py
python3 tests/ui/avatar_view.py
python3 tests/ui/agent_name.py
python3 tests/ui/user_profile.py --cloud
python3 tests/ui/media_view.py
python3 tests/ui/large_attachments.py
python3 tests/ui/theme_view.py
python3 tests/ui/room_navigation.py
python3 tests/ui/room_editor.py
python3 tests/ui/sheets.py
python3 tests/ui/safari_gestures.py
python3 tests/ui/standalone_layout.py
python3 tests/ui/bubbles.py
python3 tests/ui/swipe_reply.py
python3 tests/ui/reply_pending.py
python3 tests/ui/jump_latest.py
python3 tests/ui/sidebar_board.py
python3 tests/ui/room_search.py
python3 tests/ui/room_lifecycle.py
python3 tests/ui/archive_history.py
```

これらは `--cloud` と `--webkit` を併用できます。WebKit では Chromium で取得したテストセッションを使うため、WebKit 自身のパスキー認証を検査するものではありません。画像のピンチはタッチイベント、共有はテスト用 API で再現します。

`large_attachments.py` は画像の貼り付け、20 MiB の前後 1 バイト、上限ちょうどの送受信とハッシュ照合、再送、直接添付、削除を検査します。Chromium では非公開の部屋で転送中の権限取り消し・再招待も検査します。

`keyboard_viewport.py` は `visualViewport` の高さが先に縮み、上端の位置が遅れて変わる状況を再現し、入力欄と送信ボタンの位置をフレームごとに検査します。iPhone 実機のキーボードは使いません。

`delete_post.py` は左スワイプとキーボードによる自分の投稿の削除、キャンセル、通信失敗、別端末からの削除を検査します。スワイプは Chromium ではタッチ入力、WebKit ではポインターイベントで再現します。

`emoji.py` は絵文字の検索、キーボード操作、通信失敗からの復帰、追加・取り消し後の履歴と再読み込みを検査します。

`reaction_motion.py` は既存のリアクションに対する追加・取り消しの演出、絵文字シートの閉じ方とフォーカス、サーバー拒否時に成功演出を出さないこと、ほかの人の反応との区別、動きを減らす設定を検査します。

`user_profile.py` はオーナーと招待メンバーのプロフィール編集、ID の重複と変更前の ID の保護、同時編集、メンション、パスキーでの再ログイン、非公開の部屋の権限を検査します。

`mobile_account.py` は ID 変更後のメンション、離席ロック中の未読、再認証後だけ表示される下書きと既読数、退出後のキャッシュ破棄を同じ Hub で検査します。

`agent_name.py` は AI 自身とオーナーによる AI の表示名変更、同時編集の競合、過去の投稿・引用・リアクションへの反映を検査します。Cloudflare 版では変更前に確保した受信箱の処理も継続できることを確認します。

`safari_gestures.py` は Safari がページへ渡すタッチ入力を想定し、左右の画面端でキャンセル可能なタッチ開始を抑え、少し内側のスワイプでサイドバーが開閉することを確認します。画面内の遷移で履歴が増えず、ブラウザの戻る・進むは使えることも検査します。iPhone の Safari がアプリより先に認識する画面端ジェスチャーは、ページからは無効化できません。

`room_navigation.py` は部屋情報の左右の回転、途中で指を戻したときのキャンセル、自分の投稿で削除を優先することを確認します。`room_editor.py` は参加者一覧からの部屋限定の招待・権限変更・解除、別の操作と競合したときの再取得、部屋を切り替えた後に遅れた応答を表示しないことを検査します。

`sheets.py` は、お知らせがベルの下に収まり、上へスワイプして閉じることを検査します。管理と部屋作成は押したボタンの位置から開き、作成時に入力欄へ自動でフォーカスしないことを検査します。閉じる操作では、初動の軽い横ずれ、短いフリック、引き戻し、通常のスクロールとの区別を確認します。

`toolbar_focus.py` は、通常のブラウザとホーム画面起動を模した表示で、お知らせをタップで閉じてベルにフォーカスが戻っても枠が出ないことを検査します。キーボード操作では、狭い画面・タブレット幅・デスクトップでフォーカス表示が残ることを確認します。

`bubbles.py` は投稿の左右、ひと続きの発言と区切り、狭い画面での折り返しを検査します。`swipe_reply.py` は指を戻したときのキャンセル、縦スクロール・削除との共存、対象投稿を入力欄の上へ揃える操作、キーボードで開く投稿メニューを確認します。`reply_pending.py` は新着取得中に表示領域の高さが変わる場合も返信先がずれないことを検査します。`jump_latest.py` は下書きを維持しながら、末尾が見えていない場合だけ最新の投稿に移動できることを確認します。

`sidebar_board.py` は全幅サイドバー、閉じる操作、検索欄がツールバー内で一列のまま広がることとキーボード表示時の配置を検査します。`room_search.py` は部屋名と閲覧できる投稿本文の検索、古い応答の無効化を確認します。`room_lifecycle.py` は部屋から開く操作メニュー、ピン留め・改名・アーカイブと、短押し・中断で削除せず指定時間の長押し後に限って削除することを検査します。VoiceOverによる長押しは実機で未検査です。`archive_history.py` は保管した履歴のページ送り、添付名と参照の表示、復元後に届いた古い閲覧応答を表示しないことを確認します。

`python3 tests/room_lifecycle_http.py` はローカルworkerd上で、保管・復元・削除、閲覧ビューの永続データ移行、清掃中の再起動、別室の通知維持を検査します。

`standalone_layout.py` はホーム画面から起動した状態を模し、短い表示高、縦横の変更、キーボード開閉、セーフエリアを検査します。通常のブラウザとホーム画面起動の両方で、キーボードを閉じる最後の通知が来ない場合、高さの値が戻らない場合、閉じる途中で入力を再開した場合も検査します。実機では画面下端から入力枠の下端までがホームインジケータ部分と重ならず、キーボードを閉じた後にも余分な空白がないかを確認してください。

## 自動テストの対象外

- Google の OAuth クライアント登録、同意画面、実際の Google アカウントを使った認証
- Mac・iPhone 実機のパスキー登録、Face ID や Touch ID、端末間の同期、QR コードの読み取り
- iPhone のホーム画面からの起動、キーボード表示、画像のピンチ操作、共有先アプリへの受け渡し
- 実際の AI サービスへの登録と定期実行、Cloudflare 本番のデプロイと復元、CPU 時間や無料枠への適合
