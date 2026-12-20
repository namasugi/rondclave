// Deterministic Brotli (quality 11) precompression for native and Worker static GET assets.
import { createHash } from 'node:crypto';
import { closeSync, constants as fsConstants, fstatSync, lstatSync, mkdirSync, openSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { brotliCompressSync, brotliDecompressSync, constants as zlibConstants } from 'node:zlib';

const DEFAULT_ROOT = fileURLToPath(new URL('..', import.meta.url));
const O_NOFOLLOW = fsConstants.O_NOFOLLOW ?? 0;

export const LOCALE_TAGS = ['en', 'ja', 'zh-Hans', 'zh-Hant', 'es', 'pt-BR'];

// Exact asset list and order mirrored from src/main.rs web_release().
const NATIVE_RELEASE_INPUTS = [
  'web/client-bindings.js', 'web/client.wasm',
  ...LOCALE_TAGS.map(tag => `web/locales/${tag}.json`),
  'web/app.js', 'web/index.html', 'web/locale-boot.js', 'web/access.js',
  'web/style.css', 'web/select.css', 'web/select.js', 'web/surface-motion.js',
  'web/theme.js', 'web/markdown.js', 'web/vendor/marked-18.4.1.umd.js',
  'web/media.js', 'web/media.css', 'web/emoji.js',
  'web/vendor/emoji-18.json', 'web/vendor/emoji-search-18.json', 'web/manifest.webmanifest',
];

const sha256Hex = data => createHash('sha256').update(data).digest('hex');

function assertDirNoSymlink(path, label) {
  const stat = lstatSync(path, { throwIfNoEntry: false });
  if (!stat) return false;
  if (!stat.isDirectory()) throw new Error(`Expected directory (not symlink or file) at ${label}`);
  return true;
}

function readRegularFile(path, label = path, { optional = false } = {}) {
  const stat = lstatSync(path, { throwIfNoEntry: false });
  if (!stat) {
    if (optional) return null;
    throw new Error(`Missing required file: ${label}`);
  }
  if (!stat.isFile()) throw new Error(`Expected regular file (not symlink or directory) at ${label}`);
  const fd = openSync(path, fsConstants.O_RDONLY | O_NOFOLLOW);
  try {
    if (!fstatSync(fd).isFile()) throw new Error(`Expected regular file at ${label}`);
    return readFileSync(fd);
  } finally {
    closeSync(fd);
  }
}

export function writeRegularFileNoFollow(path, data, label = path) {
  const stat = lstatSync(path, { throwIfNoEntry: false });
  if (stat && !stat.isFile()) throw new Error(`Refusing to write non-regular file (possible symlink): ${label}`);
  const fd = openSync(path, fsConstants.O_WRONLY | fsConstants.O_CREAT | fsConstants.O_TRUNC | O_NOFOLLOW, 0o644);
  try {
    writeFileSync(fd, data);
  } finally {
    closeSync(fd);
  }
}

export function compressBrotli(rawBytes) {
  return brotliCompressSync(rawBytes, {
    params: {
      [zlibConstants.BROTLI_PARAM_QUALITY]: 11,
      [zlibConstants.BROTLI_PARAM_SIZE_HINT]: rawBytes.length,
    },
  });
}

function matchesRawBrotli(brBytes, rawBytes) {
  try {
    return brotliDecompressSync(brBytes, { maxOutputLength: Math.max(1, rawBytes.length) }).equals(rawBytes);
  } catch {
    return false;
  }
}

export function syncBrotliFile(brPath, rawBytes, label = brPath, { allowReuse = true } = {}) {
  const stat = lstatSync(brPath, { throwIfNoEntry: false });
  if (stat && !stat.isFile()) throw new Error(`Refusing to overwrite non-regular file (possible symlink): ${label}`);
  if (allowReuse && stat && matchesRawBrotli(readRegularFile(brPath, label), rawBytes)) return false;
  writeRegularFileNoFollow(brPath, compressBrotli(rawBytes), label);
  return true;
}

function readPackageVersion(cargoTomlPath) {
  let inPackage = false;
  for (const line of readRegularFile(cargoTomlPath, 'Cargo.toml').toString('utf8').split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed.startsWith('[')) inPackage = trimmed === '[package]';
    else if (inPackage) {
      const match = /^version\s*=\s*"([\w.+-]+)"\s*$/.exec(trimmed);
      if (match) return match[1];
    }
  }
  throw new Error('Missing package.version in Cargo.toml');
}

function buildNativeAssets(root) {
  const cache = new Map();
  const read = rel => {
    if (!cache.has(rel)) cache.set(rel, readRegularFile(join(root, rel), rel));
    return cache.get(rel);
  };
  const version = readPackageVersion(join(root, 'Cargo.toml'));
  const hash = createHash('sha256');
  const lenBuf = Buffer.allocUnsafe(8);
  for (const rel of NATIVE_RELEASE_INPUTS) {
    const asset = read(rel);
    lenBuf.writeBigUInt64BE(BigInt(asset.length), 0);
    hash.update(lenBuf).update(asset);
  }
  // serde_json uses BTreeMap by default, emitting sorted keys ("build", "version").
  const release = JSON.stringify({ build: hash.digest('hex'), version });
  return {
    'index.html': read('web/index.html'),
    'client.wasm': read('web/client.wasm'),
    ...Object.fromEntries(LOCALE_TAGS.map(tag => [`locale-${tag}.json`, read(`web/locales/${tag}.json`)])),
    'app.js': Buffer.concat([Buffer.from(`'use strict';\nconst runningAppRelease = ${release};\n`), read('web/client-bindings.js'), Buffer.from('\n'), read('web/app.js')]),
    'access.js': Buffer.concat([Buffer.from("'use strict';\n"), read('web/locale-boot.js'), Buffer.from('\n'), read('web/access.js')]),
    'markdown.js': Buffer.concat([Buffer.from('/*\n'), read('web/vendor/marked-LICENSE.txt'), Buffer.from('\n*/\n'), read('web/vendor/marked-18.4.1.umd.js'), Buffer.from('\n;\n'), read('web/markdown.js')]),
    'emoji.js': Buffer.concat([Buffer.from('/*\n'), read('web/vendor/unicode-LICENSE.txt'), Buffer.from('\n*/\n"use strict";\nconst emojiPalette = '), read('web/vendor/emoji-18.json'), Buffer.from(';\n'), read('web/emoji.js')]),
    'theme.js': read('web/theme.js'),
    'style.css': read('web/style.css'),
    'media.css': read('web/media.css'),
    'select.css': read('web/select.css'),
    'ink-icons.svg': read('web/ink-icons.svg'),
    'logo.svg': read('web/logo.svg'),
    'emoji-search-18.v2.json': read('web/vendor/emoji-search-18.json'),
  };
}

function parseManifestObject(text) {
  try {
    const parsed = text === null ? null : JSON.parse(text);
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

export function precompressWeb({ check = false, root = DEFAULT_ROOT } = {}) {
  if (!assertDirNoSymlink(join(root, 'web'), 'web')) throw new Error('Missing web directory');
  const brDir = join(root, 'web', 'br');
  const manifestPath = join(brDir, 'manifest.json');
  const assets = buildNativeAssets(root);
  const names = Object.keys(assets);
  const rawHashes = Object.fromEntries(names.map(name => [name, sha256Hex(assets[name])]));
  const manifestText = `${JSON.stringify(rawHashes, null, 2)}\n`;
  const hasBrDir = assertDirNoSymlink(brDir, 'web/br');

  if (!check && !hasBrDir) mkdirSync(brDir);
  if (check) {
    if (!hasBrDir) throw new Error('Missing web/br directory. Run npm run client:build and commit the generated assets.');
    const expected = new Set(['manifest.json', ...names.map(name => `${name}.br`)]);
    const actual = readdirSync(brDir);
    for (const entry of actual) {
      if (!expected.has(entry)) throw new Error(`Unexpected extra entry in web/br: ${entry}. Remove stale precompressed assets.`);
      if (!lstatSync(join(brDir, entry), { throwIfNoEntry: false })?.isFile()) {
        throw new Error(`Expected regular file (not symlink or directory) at web/br/${entry}`);
      }
    }
    const actualSet = new Set(actual);
    for (const entry of expected) {
      if (!actualSet.has(entry)) throw new Error(`Missing web/br/${entry}. Run npm run client:build and commit the generated assets.`);
    }
  }

  const existingManifestText = readRegularFile(manifestPath, 'web/br/manifest.json', { optional: !check })?.toString('utf8') ?? null;
  if (check) {
    if (existingManifestText !== manifestText) throw new Error('Stale or non-canonical web/br/manifest.json. Run npm run client:build.');
    for (const name of names) {
      const brLabel = `web/br/${name}.br`;
      if (!matchesRawBrotli(readRegularFile(join(brDir, `${name}.br`), brLabel), assets[name])) {
        throw new Error(`Stale or corrupted ${brLabel}. Run npm run client:build.`);
      }
    }
    return;
  }

  const existingManifest = parseManifestObject(existingManifestText);
  for (const name of names) {
    const allowReuse = existingManifest !== null && Object.hasOwn(existingManifest, name) && existingManifest[name] === rawHashes[name];
    syncBrotliFile(join(brDir, `${name}.br`), assets[name], `web/br/${name}.br`, { allowReuse });
  }
  if (existingManifestText !== manifestText) writeRegularFileNoFollow(manifestPath, manifestText, 'web/br/manifest.json');
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  if (args.some(arg => arg !== '--check')) throw new Error('Usage: node scripts/precompress-web.mjs [--check]');
  precompressWeb({ check: args.includes('--check') });
}
