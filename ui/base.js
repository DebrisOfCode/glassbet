'use strict';
// Shared tools: selectors, formats in the chosen language, preferences, state of the interface.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const appWindow = window.__TAURI__.window.getCurrentWindow();

const $ = (s, el = document) => el.querySelector(s);
const $$ = (s, el = document) => [...el.querySelectorAll(s)];
const $id = (id) => document.getElementById(id);
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const cap = (s) => s.charAt(0).toLocaleUpperCase(LANG) + s.slice(1);

/// Formats follow the region of the system when it speaks the chosen language ("en-US", "pt-BR"). English is otherwise
/// British, like the texts.
let LOCALE;
function setLocale() {
  const system = navigator.language;
  LOCALE = system.slice(0, 2).toLowerCase() === LANG ? system : LANG === 'en' ? 'en-GB' : LANG;
}

// ---------- Numbers ----------
// One format across the app, the one of the language: "56.2%" in English, "56,2 %" in German.
const nfCache = new Map();
function nf(x, d, opt = {}) {
  const key = d + (opt.style ?? '') + (opt.signDisplay ?? '') + (opt.useGrouping ?? '');
  if (!nfCache.has(key)) nfCache.set(key, new Intl.NumberFormat(LOCALE, { minimumFractionDigits: d, maximumFractionDigits: d, ...opt }));
  return nfCache.get(key).format(x).replace('-', '−');
}
const none = (x) => x == null || isNaN(x);
const num = (x, d = 2) => (none(x) ? '–' : nf(x, d));
const pct = (p, d = 1) => (none(p) ? '–' : nf(p, d, { style: 'percent' }));
/// Tiny probabilities: "<0.1%" instead of a "0.0%" that looks impossible.
const pctMin = (p) => (p > 0 && p < 0.001 ? '<' + pct(0.001) : pct(p));
const signed = (x, d = 1) => (none(x) ? '–' : nf(x, d, { style: 'percent', signDisplay: 'exceptZero' }));
const pts = (x, d = 1) => (none(x) ? '–' : nf(x, d, { signDisplay: 'exceptZero' }));
/// Odds: two decimals, none from 100 up (the precision would be fake there).
const odd = (o) => (o && isFinite(o) && o > 0 ? nf(o, o >= 100 ? 0 : 2) : '–');
/// Some sources write venues in capitals: "MOVISTAR ARENA" becomes "Movistar Arena", acronyms stay.
const ACRONYMS = new Set(['BMW', 'LDLC', 'MEWA', 'SAP']);
const placeName = (s) => (s && s === s.toUpperCase() ? s.replace(/\p{L}+/gu, (w) => (w === 'AND' ? 'and' : ACRONYMS.has(w) ? w : w[0] + w.slice(1).toLowerCase())) : s);
/// Odds inside a field: two decimals and no thousands separator, so they read back the same.
const oddField = (o) => (o ? nf(o, 2, { useGrouping: false }) : '');

// ---------- Dates ----------
let fmtDay, fmtTime, fmtFull, fmtShort, fmtDate, fmtMonth, fmtRel;
function setFormats() {
  setLocale();
  nfCache.clear();
  const day = (opt) => new Intl.DateTimeFormat(LOCALE, opt);
  // "09:30", but "9:30 AM".
  const time = { hour: day({ hour: 'numeric' }).resolvedOptions().hour12 ? 'numeric' : '2-digit', minute: '2-digit' };
  fmtDay = day({ weekday: 'long', day: 'numeric', month: 'long' });
  fmtTime = day(time);
  fmtFull = day({ weekday: 'short', day: 'numeric', month: 'short', ...time });
  fmtShort = day({ day: 'numeric', month: 'short' });
  fmtDate = day({ day: 'numeric', month: 'short', year: 'numeric' });
  fmtMonth = day({ month: 'long', year: 'numeric' });
  fmtRel = new Intl.RelativeTimeFormat(LOCALE, { numeric: 'auto' });
}
const dateOf = (utc) => new Date(utc * 1000);
/// Time in two pieces, for narrow columns: ["3:00", "PM"], or ["15:00", ""] where the clock has 24 hours.
function clock(date) {
  const parts = fmtTime.formatToParts(date);
  const half = parts.find((p) => p.type === 'dayPeriod')?.value ?? '';
  return [parts.filter((p) => p.type !== 'dayPeriod').map((p) => p.value).join('').trim(), half];
}

// ---------- Preferences and state ----------
const store = {
  get(k, d) { try { const v = localStorage.getItem(k); return v == null ? d : JSON.parse(v); } catch { return d; } },
  set(k, v) { try { localStorage.setItem(k, JSON.stringify(v)); } catch { /* storage not available */ } },
};

const state = {
  leagues: [],
  range: store.get('range', '3'),
  filter: store.get('filter', null),
  fixtures: [],
  selected: null,
  last: {}, // last match opened for each sport
  analysis: null,
  stale: false, // new data arrived while odds were being typed
  section: store.get('section', 0),
  bkSection: store.get('bkSection', 0),
  sport: store.get('sport', 'football'),
  slip: store.get('slip', []),
  view: 'matches',
  outLeague: null,
  outOrder: store.get('outOrder', 'now'), // rows of Outrights: table (now) or forecast (end)
  btLeague: null,
  btDays: 400,
  sync: null,
};
