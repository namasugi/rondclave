// Keep release identity tied to public build inputs, never deployment secrets,
// local Wrangler overrides, modification dates or the Git branch name.
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { syncBrotliFile } from './precompress-web.mjs';

function files(dir, extensions) {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = dir + '/' + entry.name;
    if (
      entry.name.startsWith('.') ||
      entry.name === 'target' ||
      entry.name === 'node_modules' ||
      path === 'cloud/build' ||
      path === 'web/br'
    ) {
      return [];
    }
    if (entry.isDirectory()) return files(path, extensions);
    return entry.isFile() && (!extensions || extensions.test(entry.name)) ? [path] : [];
  });
}

const version = /^version = "([\w.+-]+)"$/m.exec(readFileSync('Cargo.toml', 'utf8'))?.[1];
if (!version) throw new Error('Missing Rondclave version in Cargo.toml');
const LOCALES = ['en', 'ja', 'zh-Hans', 'zh-Hant', 'es', 'pt-BR'];
for (const required of [
  'client/Cargo.toml',
  'client/Cargo.lock',
  'client/build.rs',
  'client/src',
  'web/client.wasm',
  ...LOCALES.map(tag => 'web/locales/' + tag + '.json'),
]) {
  if (!existsSync(required)) throw new Error('Missing required build input: ' + required);
}
const inputs = [
  'Cargo.toml', 'Cargo.lock', 'package.json', 'package-lock.json',
  'scripts/build-worker.sh', 'scripts/build-web-ui.mjs',
  'scripts/build-client.mjs', 'scripts/precompress-web.mjs', 'scripts/stamp-web-release.mjs',
  'client/Cargo.toml', 'client/Cargo.lock', 'client/build.rs',
  ...files('client/src'),
  ...files('frontend', /\.(?:ts|tsx|json)$/),
  ...files('cloud', /\.js$/),
  ...files('src', /\.(?:rs|sql)$/),
  ...files('web', /\.(?:js|html|css|json|svg|png|wasm|webmanifest|txt)$/),
].sort();
const sha = createHash('sha256');
for (const path of inputs) {
  const bytes = readFileSync(path);
  sha.update(path + '\0' + bytes.length + '\0').update(bytes);
}
const release = JSON.stringify({ version, build: sha.digest('hex') });
const appHeader = "'use strict';\nconst runningAppRelease = " + release + ';\n';
const clientBindings = readFileSync('web/client-bindings.js', 'utf8');
const appTail = readFileSync('web/app.js', 'utf8');
const appJs = appHeader + clientBindings + '\n' + appTail;
writeFileSync('cloud/build/web-release.json', release);
writeFileSync('cloud/build/app-header.js.txt', appHeader);
writeFileSync('cloud/build/client.js.txt', clientBindings);
writeFileSync('cloud/build/app-tail.js.txt', appTail);
writeFileSync('cloud/build/app.js.txt', appJs);
syncBrotliFile('cloud/build/app.js.br.bin', Buffer.from(appJs, 'utf8'));
