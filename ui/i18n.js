'use strict';
// Interface texts, one file per language in i18n/. {0}, {1}… are placeholders. A text missing in a language falls back
// to English.

const I18N = {};
const LANGS = { en: 'English', it: 'Italiano', es: 'Español', fr: 'Français', de: 'Deutsch', pt: 'Português' };

/// The saved language, otherwise the first system language the app speaks, otherwise English.
let LANG = (() => {
  let saved = null;
  try { saved = JSON.parse(localStorage.getItem('lang')); } catch { /* storage unavailable */ }
  const codes = [saved, ...(navigator.languages ?? [navigator.language])].map((l) => String(l).slice(0, 2).toLowerCase());
  return codes.find((c) => Object.hasOwn(LANGS, c)) ?? 'en';
})();

/// Separator between short facts on one line: wide spaces, the normal ones of the font are too narrow.
const MID = '\u2002·\u2002';

function t(key, ...args) {
  const s = (I18N[LANG]?.[key] ?? I18N.en[key] ?? key).replaceAll(' · ', MID);
  return args.length ? s.replace(/\{(\d)\}/g, (_, i) => args[i] ?? '') : s;
}

/// Static texts of index.html: data-i18n (content) and data-i18n-title (tooltip).
function applyStatic() {
  document.documentElement.lang = LANG;
  document.querySelectorAll('[data-i18n]').forEach((el) => (el.textContent = t(el.dataset.i18n)));
  document.querySelectorAll('[data-i18n-title]').forEach((el) => (el.title = t(el.dataset.i18nTitle)));
}
