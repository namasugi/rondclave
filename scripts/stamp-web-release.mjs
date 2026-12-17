// Keep release identity tied to public build inputs, never deployment secrets,
// local Wrangler overrides, modification dates or the Git branch name.
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';

function files(dir, extensions) {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = dir + '/' + entry.name;
    if (entry.name.startsWith('.') || path === 'cloud/build') return [];
    if (entry.isDirectory()) return files(path, extensions);
    return entry.isFile() && extensions.test(entry.name) ? [path] : [];
  });
}

const version = /^version = "([\w.+-]+)"$/m.exec(readFileSync('Cargo.toml', 'utf8'))?.[1];
if (!version) throw new Error('Missing Rondclave version in Cargo.toml');
const inputs = [
  'Cargo.toml', 'Cargo.lock', 'package.json', 'package-lock.json',
  'scripts/build-worker.sh', 'scripts/build-web-ui.mjs', 'scripts/build-muse-ui.mjs', 'scripts/stamp-web-release.mjs',
  ...files('frontend', /\.(?:ts|tsx|json)$/),
  ...files('cloud', /\.js$/),
  ...files('src', /\.(?:rs|sql)$/),
  ...files('web', /\.(?:js|html|css|json|svg|png|webmanifest|txt)$/),
].sort();
const sha = createHash('sha256');
for (const path of inputs) {
  const bytes = readFileSync(path);
  sha.update(path + '\0' + bytes.length + '\0').update(bytes);
}
const release = JSON.stringify({ version, build: sha.digest('hex') });
writeFileSync('cloud/build/web-release.json', release);
writeFileSync('cloud/build/app.js.txt', "'use strict';\nconst runningAppRelease = " +
  release + ';\n' + readFileSync('web/solid-ui.js', 'utf8') + '\n' + readFileSync('web/app.js', 'utf8'));
