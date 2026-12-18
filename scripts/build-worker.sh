#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
if [ ! -f node_modules/@simplewebauthn/server/package.json ]; then
    echo "Install Worker dependencies first: npm ci --ignore-scripts" >&2
    exit 1
fi
npm run --silent web:check
cargo build --locked --release --lib --target wasm32-unknown-unknown
mkdir -p cloud/build
cp "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/rondclave.wasm" cloud/build/rondclave.wasm
node scripts/worker-notices.mjs
node scripts/stamp-web-release.mjs
cp web/solid-muse-service.js cloud/build/muse-service.js.txt
cp web/solid-muse-setup.js cloud/build/muse-setup.js.txt
{
    printf "'use strict';\n"
    cat web/locale-boot.js
    printf '\n'
    cat web/access.js
} > cloud/build/access.js.txt
cp web/media.js cloud/build/media.js.txt
cp web/push-sw.js cloud/build/push-sw.js.txt
cp web/theme.js cloud/build/theme.js.txt
cp web/select.js cloud/build/select.js.txt
cp web/surface-motion.js cloud/build/surface-motion.js.txt
{
    printf '/*\n'
    cat web/vendor/unicode-LICENSE.txt
    printf '\n*/\n"use strict";\nconst emojiPalette = '
    cat web/vendor/emoji-18.json
    printf ';\n'
    cat web/emoji.js
} > cloud/build/emoji.js.txt
cp web/vendor/emoji-search-18.json cloud/build/emoji-search.js.txt
# Keep the license in the response and match the native /markdown.js bytes.
{
    printf '/*\n'
    cat web/vendor/marked-LICENSE.txt
    printf '\n*/\n'
    cat web/vendor/marked-18.4.1.umd.js
    printf '\n;\n'
    cat web/markdown.js
} > cloud/build/markdown.js.txt
