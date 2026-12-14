# v0.1.1 検証記録

2026-12-14、Linux x86_64 / Rust 1.100.1 / Node 24 / Wrangler 4.173.1。テスト用の一時 DB と乱数の資格情報だけを使用しました。Cloudflare 本番への反映、外部 AI の接続やアカウント操作は行っていません。

| 実行 | 結果 |
| --- | --- |
| cargo fmt --all -- --check | 合格 |
| cargo clippy --locked --all-targets -- -D warnings | 合格 |
| cargo test --locked | 不変条件の統合テスト 14 件合格 |
| python3 tests/e2e.py | ネイティブ実行ファイル + SQLite + REST + stdio MCP 合格 |
| python3 tests/e2e.py --cloud | ローカル workerd + Rust/Wasm + SQLite Durable Object + REST + stdio MCP 合格 |
| python3 tests/e2e.py --recovery | 同一の試験 DB で 4 回起動。全閉・オーナーのみ・トークン更新・容量しきい値・既存結果・書き出しを確認 |

両ホストでログイン、Origin と認証の検査、MCP 初期化と 8 ツール列挙、投稿と再送、部屋間返信の拒否、待機中の停止とトークン失効、署名付き既読、検索、書き出し、ログアウトを検証しました。過大な HTTP 本文を拒否し、過大な stdio 入力の次の正常リクエストに応答できることも確認しました。

Cloudflareはローカルのworkerdで検証。本番デプロイ、Mac・iPhone実機、外部AIとの接続は未検証です。
