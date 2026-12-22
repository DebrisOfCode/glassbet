// Texts of the interface: every language has the same keys and placeholders as English, every key the code asks for
// exists, every key is used, and what is missing falls back to English. Run with: node --test tests/i18n.test.mjs
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const ui = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'ui');
const read = (file) => fs.readFileSync(path.join(ui, file), 'utf8');
const files = (dir, end) => fs.readdirSync(path.join(ui, dir)).filter((f) => f.endsWith(end)).map((f) => path.posix.join(dir, f));

/// The texts as the app loads them, on a system in the given language.
function load(system, saved = null) {
  const page = {
    navigator: { language: system, languages: [system] },
    localStorage: { getItem: () => (saved == null ? null : JSON.stringify(saved)) },
    document: { documentElement: {}, querySelectorAll: () => [] },
  };
  const code = ['i18n.js', ...files('i18n', '.js')].map(read).join('\n');
  return vm.runInNewContext(`${code}\n;({ I18N, LANGS, t, LANG })`, page);
}

const { I18N, LANGS } = load('en-GB');
const english = Object.keys(I18N.en);
const markup = read('index.html');
const code = files('.', '.js').filter((f) => f !== 'i18n.js').map(read).join('\n');

const asked = new Set([
  ...[...markup.matchAll(/data-i18n(?:-title)?="([^"]+)"/g)].map((m) => m[1]),
  ...[...code.matchAll(/\bt\(\s*'([^']+)'\s*[,)]/g)].map((m) => m[1]),
]);
/// Beginnings of the keys put together while running: 'warn.' + w, `why.${k}`.
const starts = new Set([...code.matchAll(/['`]([a-z][\w-]*(?:\.[\w-]+)*\.)(?:'|\$\{)/g)].map((m) => m[1]));
/// Keys kept in tables and passed on by name.
const named = new Set([...code.matchAll(/'([\w-]+(?:\.[\w-]+)*)'/g)].map((m) => m[1]));

test('every language of the menu has its file, listed in the page', () => {
  assert.deepEqual(Object.keys(I18N).sort(), Object.keys(LANGS).sort());
  for (const lang of Object.keys(LANGS)) assert.ok(markup.includes(`src="i18n/${lang}.js"`), lang);
});

test('languages have the keys and the placeholders of English', () => {
  const holes = (s) => [...s.matchAll(/\{\d\}/g)].map((m) => m[0]).sort().join();
  for (const lang of Object.keys(LANGS)) {
    assert.deepEqual(Object.keys(I18N[lang]).filter((k) => !(k in I18N.en)), [], `${lang}: keys English does not have`);
    assert.deepEqual(english.filter((k) => !(k in I18N[lang])), [], `${lang}: missing keys`);
    assert.deepEqual(english.filter((k) => holes(I18N[lang][k]) !== holes(I18N.en[k])), [], `${lang}: different placeholders`);
    assert.deepEqual(english.filter((k) => !I18N[lang][k].trim()), [], `${lang}: empty texts`);
  }
});

test('every key the code asks for exists', () => {
  assert.deepEqual([...asked].filter((k) => !(k in I18N.en)), []);
  // A beginning can also be the middle of a longer one: `why.${sport}` and then `gap.${n}`.
  assert.deepEqual([...starts].filter((s) => !english.some((k) => k.startsWith(s) || k.includes(`.${s}`))), []);
});

test('every key is used', () => {
  const used = (k) => asked.has(k) || named.has(k) || [...starts].some((s) => k.startsWith(s));
  assert.deepEqual(english.filter((k) => !used(k)), []);
});

test('the page has no text of its own', () => {
  const body = markup.slice(markup.indexOf('<body')).replace(/<!--[\s\S]*?-->/g, '');
  const words = body.replace(/<[^>]*>/g, ' ').split(/\s+/).filter(Boolean);
  assert.deepEqual([...new Set(words)], ['GlassBet']);
});

test('the language follows the choice, then the system, then English', () => {
  assert.equal(load('pt-BR').LANG, 'pt');
  assert.equal(load('pt-BR', 'de').LANG, 'de');
  assert.equal(load('ja-JP').LANG, 'en');
});

test('what is missing falls back to English', () => {
  const { I18N: texts, t } = load('fr-FR');
  assert.equal(t('nav.data'), texts.fr['nav.data']);
  delete texts.fr['nav.data'];
  assert.equal(t('nav.data'), texts.en['nav.data']);
  assert.equal(t('list.next', '1 Jan'), texts.fr['list.next'].replace('{0}', '1 Jan'));
});
