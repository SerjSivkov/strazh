// M24.16 / M25.17: unit tests for the localization dictionary.
const fs = require('node:fs');
const vm = require('node:vm');
const src = fs.readFileSync(__dirname + '/i18n.js', 'utf8');
const app = fs.readFileSync(__dirname + '/app.js', 'utf8');
const html = fs.readFileSync(__dirname + '/index.html', 'utf8');
const sandbox = {
  localStorage: { getItem: () => 'ru', setItem: () => {} },
  document: { documentElement: { lang: 'ru' }, getElementById: () => null, querySelectorAll: () => [] },
  location: { hash: '#/' },
  route: () => {},
};
vm.createContext(sandbox);
vm.runInContext(src, sandbox);
const { STRAZH_I18N, t, tt } = vm.runInContext('({ STRAZH_I18N, t, tt })', sandbox);
const ruKeys = Object.keys(STRAZH_I18N.ru);
const enKeys = Object.keys(STRAZH_I18N.en);
if (ruKeys.length !== enKeys.length) throw new Error(`RU/EN key count mismatch: ${ruKeys.length} vs ${enKeys.length}`);
for (const key of ruKeys) {
  if (!(key in STRAZH_I18N.en)) throw new Error(`missing EN key ${key}`);
  if (!STRAZH_I18N.en[key]) throw new Error(`empty EN value for ${key}`);
}
if (t('str.435', { p0: 2, p1: '109.8', p2: 5, p3: 4 }) !== STRAZH_I18N.ru['str.435'].replace('{p0}', '2').replace('{p1}', '109.8').replace('{p2}', '5').replace('{p3}', '4')) {
  throw new Error('placeholder substitution failed');
}
if (!tt('str.324')) throw new Error('tt() failed to resolve static key');
// M25.17: no dead keys and no untranslated keys used in app.js / index.html
const used = new Set([
  ...[...app.matchAll(/\b(?:tt|t)\(\s*["'](str\.[A-Za-z0-9_.]+|common\.[a-z.]+|theme\.[a-z.]+)["']/g)].map(m => m[1]),
  ...[...html.matchAll(/data-i18n(?:-[a-z]+)?="([^"]+)"/g)].map(m => m[1]),
]);
const missing = [...used].filter(k => !(k in STRAZH_I18N.ru));
if (missing.length) throw new Error('missing used keys: ' + missing.join(', '));
const dead = ruKeys.filter(k => k.startsWith('str.') && !used.has(k));
if (dead.length) throw new Error('dead dictionary keys: ' + dead.join(', '));
console.log(`i18n tests OK (${ruKeys.length} keys, ${used.size} used, 0 dead)`);
