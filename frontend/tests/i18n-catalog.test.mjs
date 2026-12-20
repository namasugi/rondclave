import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync, readdirSync } from 'node:fs';
import { parseSync } from '@babel/core';

const ownerRoleLabels = JSON.parse(readFileSync(new URL('../src/i18n/owner-role-labels.json', import.meta.url), 'utf8'));

// Read TypeScript catalogs without relying on Node's experimental
// TypeScript loader; this also works on the pinned Node 22.12 toolchain.
const readCatalog = name => {
  const source = readFileSync(new URL(`../src/i18n/${name}.ts`, import.meta.url), 'utf8');
  const ast = parseSync(source, {
    configFile: false, babelrc: false, parserOpts: { plugins: ['typescript'] },
  });
  let root = ast.program.body.find(node => node.type === 'ExportDefaultDeclaration').declaration;
  while (['TSAsExpression', 'TSSatisfiesExpression'].includes(root.type)) root = root.expression;
  assert.equal(root.type, 'ObjectExpression', name);
  return Object.fromEntries(root.properties.map(property => {
    assert.equal(property.type, 'ObjectProperty', name);
    const key = property.key.value ?? property.key.name;
    const value = property.value;
    if (key === 'common.owner' && value.type === 'MemberExpression') {
      assert.equal(value.object.name, 'ownerRole', name);
      assert.equal(value.computed, true, name);
      assert.equal(value.property.type, 'StringLiteral', name);
      assert.equal(value.property.value, name, key);
      return [key, ownerRoleLabels[name]];
    }
    assert.equal(value.type, 'StringLiteral', name);
    return [key, value.value];
  }));
};
const [ja, en, zhHans, zhHant, es, ptBR, deferredKo] =
  ['ja', 'en', 'zh-Hans', 'zh-Hant', 'es', 'pt-BR', 'ko'].map(readCatalog);

const active = { ja, en, 'zh-Hans': zhHans, 'zh-Hant': zhHant, es, 'pt-BR': ptBR };
const referenceKeys = Object.keys(en).sort();
const placeholders = (value) => (value.match(/\{[a-zA-Z][a-zA-Z0-9]*\}/g) ?? []).sort();
const checkCopy = (key, value) => {
  assert.equal(typeof value, 'string', key);
  assert.equal(value, value.trim(), key);
  assert.ok(value.length > 0, key);
  assert.equal(value, value.normalize('NFC'), key);
  assert.doesNotMatch(value, /<\/?[a-zA-Z][^>]*>/, key);
  assert.deepEqual(placeholders(value), placeholders(en[key]), key);
  assert.doesNotMatch(value.replace(/\{[a-zA-Z][a-zA-Z0-9]*\}/g, ''), /[{}]/, key);
};

for (const [locale, catalog] of Object.entries(active)) {
  test(`${locale}: exact English keys and plain messages with matching parameters`, () => {
    assert.deepEqual(Object.keys(catalog).sort(), referenceKeys);
    for (const key of referenceKeys) {
      assert.match(key, /^[a-z][a-zA-Z0-9]*(?:\.[a-z][a-zA-Z0-9]*)+$/);
      checkCopy(key, catalog[key]);
      if (key.endsWith('.one')) {
        const baseKey = key.slice(0, -4);
        assert.ok(Object.hasOwn(catalog, baseKey), key);
        assert.deepEqual(placeholders(catalog[key]), placeholders(catalog[baseKey]), key);
      }
    }
  });
}

test('regional Chinese and Brazilian Portuguese terms are not fallback copies', () => {
  assert.equal(zhHans['auth.signIn'], '登录');
  assert.equal(zhHant['auth.signIn'], '登入');
  assert.equal(zhHans['archive.label'], '已归档的圆桌');
  assert.equal(zhHant['archive.label'], '已封存的圓桌');
  assert.equal(ptBR['common.save'], 'Salvar');
  assert.equal(es['common.save'], 'Guardar');
});

test('active user copy uses the table glossary, not the previous room term', () => {
  const old = { en: /\brooms?\b/i, ja: /部屋/, 'zh-Hans': /房间|聊天室/,
    'zh-Hant': /房間|聊天室/, es: /\bsalas?\b/i, 'pt-BR': /\bsalas?\b/i };
  for (const [locale, catalog] of Object.entries(active)) {
    for (const [key, value] of Object.entries(catalog)) {
      // Existing API-facing placeholder names are intentionally stable.
      assert.doesNotMatch(value.replace(/\{[a-zA-Z][a-zA-Z0-9]*\}/g, ''), old[locale], `${locale}: ${key}`);
    }
  }
});

test('Korean draft does not invent, replace or omit parameters for existing keys', () => {
  assert.ok(Object.keys(deferredKo).length > 0);
  for (const [key, value] of Object.entries(deferredKo)) {
    assert.ok(Object.hasOwn(en, key), key);
    checkCopy(key, value);
  }
});

test('classic browser controllers call existing message keys', () => {
  for (const asset of ['app.js', 'access.js', 'emoji.js', 'media.js', 'select.js']) {
    const source = readFileSync(new URL(`../../web/${asset}`, import.meta.url), 'utf8');
    for (const [, key] of source.matchAll(/\b(?:t|quantity)\(\s*["']([\w.]+)["'](?=\s*[,)])/g)) {
      assert.ok(Object.hasOwn(en, key), `${asset}: ${key}`);
    }
  }
});

test('generated web/locales JSON files match active TS catalogs exactly', () => {
  const localesDir = new URL('../../web/locales/', import.meta.url);
  const expectedFiles = Object.keys(active).map(locale => `${locale}.json`).sort();
  assert.deepEqual(readdirSync(localesDir).sort(), expectedFiles);
  for (const [locale, catalog] of Object.entries(active)) {
    const parsed = JSON.parse(readFileSync(new URL(`${locale}.json`, localesDir), 'utf8'));
    assert.equal(typeof parsed, 'object', locale);
    assert.notEqual(parsed, null, locale);
    assert.equal(Array.isArray(parsed), false, locale);
    assert.equal(Object.getPrototypeOf(parsed), Object.prototype, locale);
    assert.deepEqual(Object.keys(parsed).sort(), referenceKeys, locale);
    for (const key of referenceKeys) {
      assert.equal(typeof parsed[key], 'string', `${locale}: ${key}`);
      assert.equal(parsed[key], catalog[key], `${locale}: ${key}`);
    }
    assert.equal(parsed['common.owner'], ownerRoleLabels[locale], `${locale}: common.owner`);
  }
});
