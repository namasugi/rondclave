# Rondclave Web Client (`client/`)

Maintainer guide for the sole Rust/Wasm browser client (`rondclave-client`, `cdylib`, `wasm32-unknown-unknown`). The superseded Solid main UI (`web/solid-ui.js`) is retired, and [`docs/solid-2-migration.md`](../docs/solid-2-migration.md) is kept only as history.

## Architecture

- **Direct `web-sys` DOM & state** — Feature modules under `client/src/` build and update DOM nodes directly via `web-sys` and `wasm-bindgen`, with no Solid runtime, no `eval`, and no runtime JS code strings.
- **Generated assets (`web/client-bindings.js`, `web/client.wasm`, `web/locales/<tag>.json`, `web/br/`)** — Produced by `scripts/build-client.mjs` (`npm run client:build`) using `wasm-bindgen` (`--target no-modules --no-typescript --remove-name-section --remove-producers-section`), `wasm-opt -Oz` from pinned `binaryen` (`132.0.0`), `terser -m -c` from pinned `terser` (`5.51.4`), and deterministic Brotli quality 11 precompression via `scripts/precompress-web.mjs`.
  - `web/client-bindings.js` contains only the generated digest header and minified classic JS glue with a lexical `wasm_bindgen` binding.
  - `web/client.wasm` is the `wasm-opt -Oz` Wasm binary served at `GET /client.wasm` with `application/wasm`.
  - Six external UTF-8 JSON locale catalogs (`en`, `ja`, `zh-Hans`, `zh-Hant`, `es`, `pt-BR`) are emitted by `client/build.rs` and copied into `web/locales/<tag>.json`. Each file is a flat JSON object keyed by message key and served at `/locales/{tag}.json`.
  - `web/br/` holds checked-in `<name>.br` files and `manifest.json` for eligible public GET assets.
- **Async streaming bootstrap** — After scrubbing the URL fragment and query, `web/access.js` starts credential-free parallel fetches for the selected `/locales/{tag}.json` catalog and `/client.wasm`. Inside an async bootstrap function, `web/app.js` awaits `wasm_bindgen({ module_or_path })` using the streaming `Response` or promise (never browser `initSync`), awaits `wasm_bindgen.prepareLocale(tag, messages)` with the prepaint document language and parsed JSON object, and then runs the app body. Rust handles later locale changes and initial preference mismatches by fetching only missing catalogs. Standalone Muse pages embed their own copy in Rust, load Wasm asynchronously, and require no external locale JSON.
- **Browser API bridge (`web/app.js`)** — Instantiates the exported Rust surfaces (`RondclaveSurface`, `RondclaveUi`, `RondclaveMarkdown`, `RondclaveMedia`, `RondclaveEmoji`, `enhanceSelects`), imports exported functions from `wasm_bindgen`, and registers browser references, state, and default/rest wrapper functions via `wasm_bindgen.bindApp({ ... })` (`client/src/runtime.rs`).
- **Content Security Policy** — HTML entrypoints (`/`, `/ui`, `/setup`, `/invite`) allow `script-src 'self' 'wasm-unsafe-eval'` (never `'unsafe-eval'`). Script responses (`/app.js`, `/access.js`, etc.) keep `script-src 'self'`.

## Transport Negotiation and Caching

Precompressed Brotli delivery (`web/br/<name>.br`) covers exactly 19 asset names across 22 public GET routes. HTML aliases `/`, `/ui`, `/invite`, and `/setup` all map to `index.html`, and `/locales/<tag>.json` maps to `locale-<tag>.json`. The remaining names are `client.wasm`, `app.js`, `access.js`, `markdown.js`, `emoji.js`, `theme.js`, `style.css`, `media.css`, `select.css`, `ink-icons.svg`, `logo.svg`, and `emoji-search-18.v2.json`. No public route exposes files under `/br/`.

- **Manifest and backend packaging** — `web/br/manifest.json` maps each name to the 64-character lowercase hex SHA-256 of its raw bytes. Native (`src/web_assets.rs`) embeds `web/br/*.br` and `web/br/manifest.json`, checks each raw digest against the manifest, and serves `web/br/app.js.br` with the native release header. For Cloudflare Workers, `scripts/stamp-web-release.mjs` computes a separate `cloud/build/app.js.br.bin` after stamping the Worker release header, `scripts/build-worker.sh` copies the other `web/br/*.br` files to `cloud/build/<name>.br.bin` and copies `web/br/manifest.json` to `cloud/build/br-manifest.js.txt`, and `wrangler.jsonc` matches `**/*.br.bin` under its `Data` rule.
- **Cache policy** — Only `/client.wasm` and the six `/locales/<tag>.json` catalogs send `Cache-Control: private, no-cache` with a weak ETag (`W/"<raw_sha256_hex>"`). Matching `If-None-Match` headers (weak, strong equivalent, `*`, or comma-separated lists) return a bodyless `304`. All credentials, sessions, chat, API, HTML, `app.js`, JS, CSS, icons, errors, and other routes keep `Cache-Control: no-store`. Existing CSP, `Content-Type`, and other security headers stay preserved.
- **`Accept-Encoding` negotiation** — Rust (`src/web_assets.rs`) and JS (`cloud/static-assets.js`) share identical rules. Coding names are case-insensitive with trimmed whitespace, `q` parses standard values from `0` through `1` with up to 3 decimal places (including `q=1.` and `q=0.`), and duplicate codings resolve to the lowest `q`. Explicit `br` overrides `*` (including `br;q=0`), while `*` applies when `br` is omitted. Explicit `identity` wins when its `q` is strictly higher than `br`, and missing headers, gzip-only headers, invalid `q`, or `br;q=0` select identity. When `identity` is explicitly rejected (`identity;q=0` or `*;q=0` without explicit `identity`) and `br` is disallowed, eligible routes return empty `406` with `Vary: Accept-Encoding`, `Cache-Control: no-store`, and no `ETag`. Eligible routes send `Vary: Accept-Encoding` on identity, `br`, `304`, and `406` responses, and `Content-Encoding: br` appears on compressed `200` responses only. Compression applies exclusively to these 19 eligible public GET assets.
- **Worker-only `no-transform` and `cf.clientAcceptEncoding`** — `cloud/static-assets.js` prefers `req.cf.clientAcceptEncoding` when present as a string. On pre-encoded `br` responses (including `304` when `br` was negotiated), the Worker appends `, no-transform` to `Cache-Control` so intermediaries preserve the compression. Native responses and Worker identity responses omit `no-transform`.
- **Local Wrangler caveat** — Local `workerd` Miniflare applies an outer `ensureAcceptableEncoding` wrapper that can reorder mixed browser headers (such as `gzip, deflate, br, zstd`) to `gzip`, re-encode even pre-encoded `br` payloads or `304` responses, and map some rejected encodings (such as `*;q=0`) to `415`. Verify the Worker negotiation matrix directly in Node (`node --test tests/static_assets.mjs`) alongside real HTTP checks for explicit `br`, `304`, and mixed browser headers (`python3 tests/ui/solid_payload.py`).

## Layout

- `client/Cargo.toml` / `client/Cargo.lock` — pins `wasm-bindgen = "=0.2.130"`, `js-sys = "=0.3.107"`, and `web-sys = "=0.3.107"`.
- `client/build.rs` — reads `frontend/src/i18n/{en,ja,zh-Hans,zh-Hant,es,pt-BR}.ts` and `owner-role-labels.json`, verifies key parity across all locales, and generates `$OUT_DIR/i18n_catalogs.rs` plus the six `$OUT_DIR/<tag>.json` catalogs copied into `web/locales/`.
- `client/src/lib.rs` — module root for core helpers (`dom.rs`, `runtime.rs`, `i18n.rs`, `markdown.rs`, `emoji.rs`, `media.rs`, `select.rs`, `surface.rs`, `ink.rs`, `sheet.rs`, `gestures.rs`, `agent_type.rs`) and UI/sync features (`access`, `agents`, `auth`, `chat`, `connect`, `delta`, `feed`, `keyboard`, `keys`, `layers`, `muse`, `nav`, `network`, `notices`, `order`, `people`, `posts`, `profile`, `reactions`, `reads`, `refresh`, `room_info`, `rooms`, `saved`, `send`, `session`, `settings`, `shell`, `sidebar`, `uploads`).

## Companion Browser Assets

- **Prepaint locale, token scrub, and parallel fetch (`/access.js`)** — Combines `'use strict';`, the generated `web/locale-boot.js` (resolves `rondclave.locale.v1` or device language before paint, sets `<html lang>` and title, updates `#boot-message`), and `web/access.js` (captures `#push=<64 hex>` in memory via `takePushLaunch`, immediately scrubs URL fragment/query via `history.replaceState(null, '', '/ui')`, starts parallel credential-free fetches for the selected `/locales/{tag}.json` catalog and `/client.wasm`, and forwards setup/invite token capabilities in memory to `wasm_bindgen.bindPasskeyUi`).
- **Prepaint theme (`/theme.js`)** — Applies `rondclave.theme` (`light`, `dark`, or `system`) and updates `color-scheme` and `theme-color` meta tags before first paint.
- **Push Service Worker (`/push-sw.js`)** — Notification delivery only (`push` and `notificationclick` with 64-hex ticket validation). Deliberately has no `fetch` listener and no caches.
- **Vendored libraries (`web/vendor/`)** —
  - Marked `18.4.1` (`marked-18.4.1.umd.js`, `marked-LICENSE.txt`) served above `web/markdown.js` at `/markdown.js` as a lexer only. Rendering and sanitization live in `client/src/markdown.rs`.
  - Unicode Emoji 18 data (`emoji-18.json`, `emoji-search-18.json`, `unicode-LICENSE.txt`) served with `web/emoji.js` at `/emoji.js` and `/emoji-search-18.v2.json`. History, search, and picker UI live in `client/src/emoji.rs`.

## Build and Verification

Native Cargo-only installs embed the checked-in `web/client-bindings.js`, `web/client.wasm`, `web/locales/*.json`, and `web/br/` assets with no Node.js or `wasm-bindgen-cli` required.

To regenerate or verify exact client output, install the pinned Node devDependencies (`binaryen` `132.0.0` for `wasm-opt` and `terser` `5.51.4`), the Rust target, and the exact `wasm-bindgen-cli` version matching `client/Cargo.toml`.

```sh
npm ci --ignore-scripts
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

If `wasm-bindgen` is not on `PATH`, set `WASM_BINDGEN` to the executable path.

```sh
npm run web:build                    # regenerate web/locale-boot.js, web/client-bindings.js, web/client.wasm, web/locales/*.json, and web/br/
npm run web:check                    # check locale-boot, client digests, and web/br/ (no wasm-bindgen-cli needed)
npm run client:build                 # regenerate web/client-bindings.js, web/client.wasm, web/locales/*.json, and web/br/
npm run client:check                 # exact byte-for-byte regeneration using pinned wasm-bindgen-cli, binaryen, and terser
node scripts/precompress-web.mjs     # refresh web/br/ alone after static web/ edits
node scripts/precompress-web.mjs --check
```

Useful targeted checks when changing `client/` or static transport behavior are listed below. `tests/ui/solid_payload.py` uses the Python standard library plus Node.js (`node:zlib`) for Brotli verification.

```sh
cargo clippy --manifest-path client/Cargo.toml --locked --lib --target wasm32-unknown-unknown -- -D warnings
node --test tests/static_assets.mjs
python3 tests/ui/rust_client.py
python3 tests/ui/solid_payload.py
python3 tests/ui/locale_loading.py
```

See the [verification guide](../docs/verification.md) for the full test list. The [client benchmarks](../docs/client-benchmark.md) cover first visits, repeat visits, and interaction timings.

## Reproducibility, Release, and Digest Policy

- `scripts/build-client.mjs` sets `CARGO_INCREMENTAL=0`, `SOURCE_DATE_EPOCH=0`, `TZ=UTC`, `LC_ALL=C`, and `--remap-path-prefix` for the repo root, sysroot, `CARGO_HOME`, and target directory so outputs are reproducible across machines.
- `web/client-bindings.js` carries a generated header with four values alongside the pinned `wasm-bindgen` version.
  - `Inputs-SHA256` over `client/Cargo.toml`, `client/Cargo.lock`, `client/build.rs`, `scripts/build-client.mjs`, optional Cargo/toolchain config files, `client/src/**`, `frontend/src/i18n/**`, and the pinned `binaryen` and `terser` versions from `package.json`.
  - `Output-SHA256` over the generated minified classic JS glue body, which `npm run web:check` also checks for a lexical `wasm_bindgen` declaration and absence of embedded sync init.
  - `Wasm-SHA256` over the `wasm-opt -Oz` `web/client.wasm` binary (with WebAssembly magic header validation).
  - `Locales-SHA256` over the six flat string-object JSON files in `web/locales/` with verified key parity.
- Always commit `web/client-bindings.js`, `web/client.wasm`, `web/locales/*.json`, and `web/br/` together alongside changes to `client/` or `frontend/src/i18n/`. Static changes under `web/` affecting any of the 19 precompressed assets also require refreshing `web/br/` via `node scripts/precompress-web.mjs`. When upgrading `wasm-bindgen`, update `client/Cargo.toml`, `client/Cargo.lock`, and the pinned `wasm-bindgen-cli` version together.
- **Release identity**
  - Worker (`scripts/stamp-web-release.mjs` → `cloud/build/web-release.json`) hashes public build inputs (including `web/client.wasm`, `web/locales/*.json`, and `scripts/precompress-web.mjs`, excluding `cloud/build`, `web/br`, secrets, Wrangler overrides, timestamps, and Git branch names) and emits `app-header.js.txt`, `client.js.txt`, `app-tail.js.txt`, `app.js.txt`, and its own `app.js.br.bin`.
  - Native (`src/main.rs` → `web_release()`) hashes the actual embedded served asset bytes (including `web/client-bindings.js`, `web/client.wasm`, `web/locales/*.json`, `web/app.js`, HTML, CSS, early scripts, and vendor files), and `web/br/app.js.br` carries that native header.
  - Both prepend `const runningAppRelease = ...;` before `web/client-bindings.js` and `web/app.js` when serving `/app.js`.
