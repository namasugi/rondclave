# Solid 2 migration (historical)

> This document records the earlier Solid 2 migration. The [Rust/Wasm client](../client/README.md) now powers the web UI. See the [verification guide](verification.md) for current build and test instructions.

The frontend is migrating by feature, on a branch separate from releases. The comparison point is `c375879616062d7ee469db76972e2b925c4595a9`. No API, security boundaries, deploy configuration or stored data change here.

## Ownership and sequence

| Surface | Migration boundary |
| --- | --- |
| Settings | Move the settings sheet's navigation, visible route, chrome and static pages into Solid. Keep the existing sheet gesture, WebAuthn, avatar/file picker and route load/leave controllers on stable nodes until their behavior is covered. |
| Shell and sidebar | Own shell presentation and room rows; keep stable keyed room nodes, gesture arbitration, search focus, optimistic reorder and back/forward history behavior. |
| Room details | Own room-specific view and controls; retain server enforcement of membership, authorization, invite and archive visibility. |
| Conversation | Own feed and composer separately. Preserve message identity, scroll anchoring and virtualization, focus, pending reply, optimistic mutations, attachment lifetime, drafts and realtime/cache behavior. |
| Remaining legacy surfaces | Move enrollment, login, notifications, participant controls and remaining components. Remove only adapters with no more consumers. |

The staged bundle and the existing controller share state through typed, narrow view boundaries. A boundary has one owner for a DOM subtree and for each changeable value. Imperative listeners that rely on trusted user gestures and explicit capture/passive flags keep their timing. WebAuthn, synchronous focus, swipe settle, cleanup on lock/session change and trusted-gesture file pickers are not moved to delayed effects. Descriptive/permission data still comes from the existing API and UI never confers authority.

## Build and rollback

Frontend contributors need Node.js 22.12+ (the native CLI still only needs Rust). Run `npm ci --ignore-scripts`, `npm run web:types` and `npm run web:build` when editing the Solid view, then commit `web/solid-ui.js` along with its sources. `npm run web:check` checks for drift without writing files.

Keep classic script loading at `/app.js` and retain the synchronous access/theme and existing helper script ordering. Solid and its compiler/runtime are pinned in the npm lockfile. One minified IIFE is generated with an explicit browser target; no CDN imports, inline code, module preload or split output. Both backends embed the same payload; each retains its existing release-stamp strategy, caching and security headers. Native Cargo-only installs embed the committed asset. Regeneration and a byte-for-byte check must use the same locked dependencies. The Worker build verifies the checked-in bundle. The Worker digest includes source, compiler options, tooling lock and generated payload; native's asset digest includes the actual served bytes.

Keep the branch reversible across each feature. Reverting the migration commits restores the previous browser assets; no database rollback or credential rotation is required. No deploy or broad public release is part of this branch.

## Release gates

- Compare with the real baseline on loopback native and Workerd; serve the same app and APIs, not a mock replacement server. Confirm payload parity, same-origin/CSP, manifest and update detector.
- Verify affected flows on Chromium and WebKit, including mobile-width, reduced-motion, keyboard navigation/focus, aborted gestures and invited-member access.
- Verify important iPhone-specific interactions in a targeted iOS simulator when available. Desktop WebKit touch replay is not device evidence.
- Keep the existing Playwright assertions for passkeys, private/archived rooms, attachments, untrusted text, cache/session cleanup and version update. Add regression checks at each new component's boundary.
- Compare first-render and transferred script size against the base before release. Do not expose credentials, test-state exports or conversation data in developer artifacts.

## Locale boundary

English is the fallback. The first boot resolves the device’s ordered language preferences before the app script runs. Simplified and Traditional Chinese honor an explicit script; otherwise Taiwan, Hong Kong and Macau use Traditional. Portuguese is Brazilian Portuguese. The user can choose a UI language or return to device matching from Settings. That preference belongs to the browser, independent of sign-in, and never changes room names, participant names, messages, identifiers or original attachments.

Use semantic keys in `frontend/src/i18n`, full-sentence translations and named parameters. Counts and dates follow the active locale. Keyed DOM nodes stay mounted during language changes; native chording/clipboard/picker flows do not depend on the display string. Emoji keyword matching still draws on the existing Japanese and English datasets.

## Verification commands

`npm run web:types`, `npm run web:check` and `node --test frontend/tests/i18n-catalog.test.mjs` check the build, artifacts and catalog parity. After building native `rclv`, `python tests/ui/solid_payload.py` compares native and Workerd application and early access payloads. `tests/ui/locale_selection.py` exercises the actual locale toggle (including preserved drafts) in Chromium and WebKit; `tests/ui/passkey_add.py` checks a genuine virtual passkey ceremony, including locale switching while enrollment is prepared. For the Workerd tests, use Node.js 24 LTS, Wrangler 4, a local Chromium executable and Playwright’s browser dependencies. Wrangler has its own [Node.js requirements](https://developers.cloudflare.com/workers/wrangler/install-and-update/#wrangler-system-requirements), separate from the frontend build.

The production app’s Rust/Cloudflare code and authentication contract are preserved. Browser-specific imperatives (native dialogs, trusted click stacks, viewport, focus/scroll, asset lifetimes, network/cache, and gestures) remain explicit adapters rather than being rewritten as delayed effects.

The runtime notices from every dependency emitted by Vite are embedded in the generated scripts (including the Solid MIT notices). When updating the [official Solid tooling](https://docs.solidjs.com/getting-started/manual-setup/), keep versions locked, check npm registry advisories, and rerun type, build parity and browser tests on the advertised Node floor before releasing.
