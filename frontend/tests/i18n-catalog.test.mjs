import assert from 'node:assert/strict';
import test from 'node:test';
import ja from '../src/i18n/ja.ts';
import en from '../src/i18n/en.ts';
import zhHans from '../src/i18n/zh-Hans.ts';
import zhHant from '../src/i18n/zh-Hant.ts';
import es from '../src/i18n/es.ts';
import ptBR from '../src/i18n/pt-BR.ts';
import deferredKo from '../src/i18n/ko.ts';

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
  assert.equal(zhHans['archive.label'], '已归档的房间');
  assert.equal(zhHant['archive.label'], '已封存的聊天室');
  assert.equal(ptBR['common.save'], 'Salvar');
  assert.equal(es['common.save'], 'Guardar');
});

test('Korean draft does not invent, replace or omit parameters for existing keys', () => {
  assert.ok(Object.keys(deferredKo).length > 0);
  for (const [key, value] of Object.entries(deferredKo)) {
    assert.ok(Object.hasOwn(en, key), key);
    checkCopy(key, value);
  }
});
