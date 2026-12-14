# Rondclave のテスト

[セットアップ](../README.ja.md) · [運用と MCP ツール](design.md)

テストには一時的な Hub と試験用の認証情報を使います。Cloudflare 版もローカルの workerd で実行し、本番へのデプロイや実際の招待送信は行いません。

## 準備

安定版 Rust、C コンパイラ、Node.js 22 以上、Wrangler 4、Python 3 と Python 版 Playwright を用意します。以下はリポジトリのルートで実行します。動作確認には Linux、Rust 1.100.1、Node.js 24、Wrangler 4.173.1 を使いました。

```sh
rustup target add wasm32-unknown-unknown
npm ci --ignore-scripts
python3 -m playwright install chromium webkit
```

`wrangler` が PATH にない場合は `WRANGLER` に実行ファイルを指定します。手元の Chromium を使う場合は `RONDCLAVE_CHROMIUM` に実行ファイルを指定できます。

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

## パスキーと招待

```sh
python3 tests/ui/auth_access.py
python3 tests/ui/auth_access.py --cloud
python3 tests/ui/browser.py
python3 tests/ui/browser.py --cloud
```

`auth_access.py` は Chromium の仮想認証器で、初回登録、ログイン、鍵の追加と削除、使い切りの復旧コードを検査します。別のブラウザーから参加を申請し、オーナーだけに表示される「お知らせ」の件数更新、番号不一致、承認と却下を確認します。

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
python3 tests/ui/avatar_view.py
python3 tests/ui/media_view.py
python3 tests/ui/theme_view.py
```

この 6 本は `--cloud` と `--webkit` を併用できます。WebKit では Chromium で取得したテストセッションを使うため、WebKit 自身のパスキー認証を検査するものではありません。画像のピンチはタッチイベント、共有はテスト用 API で再現します。

## 自動テストの対象外

- Google の OAuth クライアント登録、同意画面、実際の Google アカウントを使った認証
- Mac・iPhone 実機のパスキー登録、Face ID や Touch ID、端末間の同期、QR コードの読み取り
- iPhone のホーム画面からの起動、キーボード表示、画像のピンチ操作、共有先アプリへの受け渡し
- 外部の MCP クライアントとの接続、Cloudflare 本番のデプロイと復元、CPU 時間や無料枠への適合
