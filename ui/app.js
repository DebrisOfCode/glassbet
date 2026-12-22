'use strict';
// Interface: window, list of matches, analysis, slip, check, data.
// Before this file: i18n.js and i18n/ (texts), icons.js, base.js (formats and state), glass.js (field and glass), markets.js
// (outcomes), outrights.js.

// ---------- Theme ----------
const THEMES = ['system', 'light', 'dark'];
const THEME_ICON = { system: 'sun-moon', light: 'sun', dark: 'moon' };
let theme = store.get('theme', 'system');
function applyTheme() {
  if (theme === 'system') delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme;
  $id('themeBtn').innerHTML = ic(THEME_ICON[theme]);
  $id('themeBtn').title = t('theme.' + theme);
}
$id('themeBtn').onclick = () => {
  theme = THEMES[(THEMES.indexOf(theme) + 1) % THEMES.length];
  store.set('theme', theme);
  applyTheme();
  toast(t('theme.' + theme));
};

// ---------- Menus ----------
const menuEl = $id('menu');
let menuFrom = null;
/// items: [{k, label, note}] or {head: title of a group}.
function openMenu(btn, items, current, pick) {
  if (menuFrom === btn) return closeMenu();
  closeMenu();
  menuFrom = btn;
  btn.setAttribute('aria-expanded', 'true');
  // The inside scrolls: if the panel did, the line of light on its edge would scroll too.
  menuEl.innerHTML = `<div class="menu-in">${items.map((x) => (x.head ? `<h4>${esc(x.head)}</h4>`
    : `<button role="menuitemradio" aria-checked="${x.k === current}" data-k="${esc(x.k ?? '')}">${ic('check')}<span>${esc(x.label)}</span>${x.note ? `<small>${esc(x.note)}</small>` : ''}</button>`)).join('')}</div>`;
  menuEl.hidden = false;
  const r = btn.getBoundingClientRect();
  menuEl.style.minWidth = `${Math.max(180, r.width)}px`;
  menuEl.firstElementChild.style.maxHeight = `${innerHeight - r.bottom - 16}px`;
  menuEl.style.translate = `${Math.max(8, Math.min(innerWidth - menuEl.offsetWidth - 8, r.right - menuEl.offsetWidth))}px ${r.bottom + 6}px`;
  glassNow(menuEl);
  if (!lessMotion.matches) menuEl.animate([{ opacity: 0, transform: 'translateY(-6px)' }, { opacity: 1, transform: 'none' }], { duration: 180, easing: EASE });
  $$('button', menuEl).forEach((b) => (b.onclick = () => {
    closeMenu(true);
    pick(b.dataset.k || null);
  }));
  ($('[aria-checked=true]', menuEl) ?? $('button', menuEl)).focus({ focusVisible: false });
}
function closeMenu(focus = false) {
  if (!menuFrom) return;
  menuFrom.removeAttribute('aria-expanded');
  if (focus) menuFrom.focus();
  menuFrom = null;
  menuEl.hidden = true;
}
/// Up and down arrows between the buttons of a list.
function arrows(el, sel) {
  el.addEventListener('keydown', (e) => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    const all = $$(sel, el);
    const next = all[all.indexOf(document.activeElement) + (e.key === 'ArrowDown' ? 1 : -1)];
    if (!next) return;
    e.preventDefault();
    next.focus();
  });
}
arrows(menuEl, 'button');
menuEl.addEventListener('keydown', (e) => (e.key === 'Escape' || e.key === 'Tab') && closeMenu(true));
document.addEventListener('pointerdown', (e) => {
  if (menuFrom && !menuEl.contains(e.target) && !menuFrom.contains(e.target)) closeMenu();
});
addEventListener('resize', () => closeMenu());

// ---------- Language ----------
$id('langBtn').onclick = (e) => openMenu(e.currentTarget, Object.entries(LANGS).map(([k, label]) => ({ k, label })), LANG, setLang);

function setLang(code) {
  LANG = code;
  store.set('lang', code);
  applyTexts();
  loadLeagues();
  renderList();
  if (state.analysis) renderAnalysis();
  else renderEmpty();
  if (state.sync) showSync(state.sync);
  if (slipOpen()) renderSlip();
  if (state.view !== 'matches') showView(state.view);
  toast(t('toast.lang', LANGS[code]));
}
function applyTexts() {
  applyStatic();
  applyTheme();
  setFormats();
  renderSports();
  $id('langCode').textContent = LANG.toUpperCase();
}

// ---------- Window ----------
$id('winMin').onclick = () => appWindow.minimize();
$id('winMax').onclick = () => appWindow.toggleMaximize();
$id('winClose').onclick = () => appWindow.close();

let toastTimer;
function toast(msg) {
  const el = $id('toast');
  el.textContent = msg;
  el.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove('show'), 2200);
}

// Tooltips for the signs that do not say everything on their own (form, points of the charts), from the keyboard too. A
// text cut short for lack of room (names with a sponsor) reads in full on hover.
const tipEl = $id('tip');
const isCut = (el) => el.scrollWidth > el.clientWidth && getComputedStyle(el).textOverflow === 'ellipsis' && !el.closest('[title]');
function showTip(e) {
  const el = e.target.closest?.('[data-tip]') ?? (e.target.scrollWidth && isCut(e.target) ? e.target : null);
  tipEl.hidden = !el;
  if (!el) return;
  tipEl.textContent = el.dataset.tip ?? el.textContent;
  const r = el.getBoundingClientRect();
  const x = Math.max(8, Math.min(innerWidth - tipEl.offsetWidth - 8, r.left + r.width / 2 - tipEl.offsetWidth / 2));
  const y = r.top - tipEl.offsetHeight - 6;
  tipEl.style.translate = `${Math.round(x)}px ${Math.round(y < 8 ? r.bottom + 6 : y)}px`;
}
document.addEventListener('pointerover', showTip);
// A click moves the focus here as well: the tooltip is only for those who use the keyboard.
document.addEventListener('focusin', (e) => e.target.matches(':focus-visible') && showTip(e));
document.addEventListener('scroll', () => (tipEl.hidden = true), { capture: true, passive: true });

// ---------- Loading ----------
// If the data arrives right away there is no placeholder (the old contents stay until the new ones are here); the skeleton
// shows only after SK_DELAY and, once shown, stays at least SK_MIN so that it does not flash.
const SK_DELAY = 180;
const SK_MIN = 420;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function withSkeleton(paint, task, current = () => true) {
  let shownAt = 0;
  const timer = setTimeout(() => {
    if (!current()) return;
    paint();
    shownAt = performance.now();
  }, SK_DELAY);
  try {
    const res = await task;
    clearTimeout(timer);
    if (shownAt) await sleep(SK_MIN - (performance.now() - shownAt));
    return res;
  } finally {
    clearTimeout(timer);
  }
}

/// Errors arrive as a code to translate ("match") or as the message of a library.
const errText = (e) => (I18N.en[`err.${e}`] ? t(`err.${e}`) : String(e));
/// Error in place of the contents, with a way to try again.
const retryBtn = () => `<button class="btn">${ic('refresh-cw')}${t('err.retry')}</button>`;
function failed(el, e, again, cls = 'panel') {
  el.innerHTML = `<div class="${cls} none"><p>${esc(errText(e))}</p>${retryBtn()}</div>`;
  $('.btn', el).onclick = again;
}

// Fade in. The opacity is animated on single panels, never on a container with glass inside: in WebView2 a
// see-through ancestor turns the blurred background black.
const fadeTimers = new WeakMap();
function fadeIn(el) {
  el.classList.remove('fade-in');
  void el.offsetWidth;
  el.classList.add('fade-in');
  clearTimeout(fadeTimers.get(el));
  fadeTimers.set(el, setTimeout(() => el.classList.remove('fade-in'), 450));
}

// Placeholders with the shape of the contents.
const sk = (w = '100%', h = 12) => `<i class="sk" style="width:${w};height:${h}px"></i>`;
const times = (n, f) => Array.from({ length: n }, (_, i) => f(i)).join('');
const skFixtures = (n = 8) => `<h3 class="day">${sk('45%')}</h3>` + times(n, (i) => `<div class="fx sk-fx">${sk('32px')}<span>${sk(`${62 + ((i * 13) % 30)}%`)}${sk(`${50 + ((i * 17) % 35)}%`)}</span>${sk('112px', 20)}</div>`);
const skRows = (n) => times(n, (i) => `<div class="sk-row">${sk(`${36 + ((i * 17) % 26)}%`)}${sk('12%')}${sk('12%')}</div>`);
const skCard = (rows = 5, cls = '') => `<section class="panel card ${cls}">${sk('38%', 16)}${skRows(rows)}</section>`;
const skHead = () => `<section class="panel score"><div class="duel">
    <div class="side">${sk('60%', 24)}${sk('44%')}${sk('104px', 20)}</div><div class="vs">${sk('150px')}${sk('110px', 28)}</div><div class="side away">${sk('60%', 24)}${sk('44%')}${sk('104px', 20)}</div>
  </div>${sk('100%', 36)}</section>`;
/// Match on its way. The tabs stay where they are if the sport does not change: only the contents move.
function skMatch() {
  const a = state.analysis;
  $id('secTabs').hidden = !a || isBasket(a) !== (state.sport === 'basket');
  $id('head').innerHTML = skHead();
  $id('secBody').innerHTML = skCards();
}
const skCards = (n = 3, rows = 7) => `<div class="cards">${times(n, () => skCard(rows))}</div>`;

// ---------- Navigation ----------
$$('#nav button').forEach((b) => (b.onclick = () => showView(b.dataset.view)));
function showView(v) {
  closePop();
  state.view = v;
  document.body.classList.toggle('v-matches', v === 'matches');
  $$('#nav button').forEach((b) => b.classList.toggle('on', b.dataset.view === v));
  $$('.view').forEach((el) => el.classList.toggle('on', el.id === 'view-' + v));
  tabs($id('nav'));
  if (v === 'outrights') loadOutrights();
  if (v === 'backtest') loadBacktest();
  if (v === 'data') loadData();
  if (v === 'setup') loadSetup();
}

// ---------- Sport ----------
const SPORT_ICON = { football: 'football', basket: 'basketball' };
function renderSports() {
  document.body.dataset.sport = state.sport;
  $$('[data-sports]').forEach((nav) => {
    if (!nav.firstElementChild) {
      nav.innerHTML = Object.keys(SPORT_ICON).map((s) => `<button data-s="${s}">${ic(SPORT_ICON[s])}<span></span></button>`).join('');
      $$('button', nav).forEach((b) => (b.onclick = () => setSport(b.dataset.s)));
    }
    $$('button', nav).forEach((b) => {
      b.classList.toggle('on', b.dataset.s === state.sport);
      $('span', b).textContent = t('sport.' + b.dataset.s);
    });
    tabs(nav);
  });
}
async function setSport(s) {
  if (state.sport === s) return;
  state.sport = s;
  store.set('sport', s);
  state.filter = null;
  store.set('filter', null);
  renderSports();
  await loadLeagues();
  renderList();
  fadeIn($id('fixtureList'));
  // Each sport remembers its match: field, colours and analysis change together.
  openMatch(state.last[s] ?? visibleFixtures()[0]?.id ?? null);
  if (state.view === 'outrights') loadOutrights();
  if (state.view === 'backtest') loadBacktest();
}

// ---------- Leagues ----------
const pickHtml = (label, icon = '') => `${icon && ic(icon)}<span>${esc(label)}</span>${ic('chevron-down')}`;
const activeLeagues = () => state.leagues.filter((l) => l.enabled && l.sport === state.sport);
const leagueName = (k) => state.leagues.find((l) => l.key === k)?.name;

async function loadLeagues() {
  state.leagues = await invoke('leagues');
  const on = activeLeagues();
  if (state.filter && !on.some((l) => l.key === state.filter)) state.filter = null;
  renderPicks(on);
}
function renderPicks(on = activeLeagues()) {
  $id('leagueBtn').innerHTML = pickHtml((state.filter && leagueName(state.filter)) || t('all'), 'list-filter');
  $id('leagueBtn').classList.toggle('set', !!state.filter);
  for (const id of ['outLeague', 'btLeague']) {
    if (!on.some((l) => l.key === state[id])) state[id] = on[0]?.key ?? null;
    $id(id).innerHTML = pickHtml(leagueName(state[id]) ?? '–');
  }
}

/// Leagues of the sport that are switched on; in football split into men's and women's if there are both.
function leagueItems() {
  const on = activeLeagues();
  const item = (l) => ({ k: l.key, label: l.name, note: t('country.' + l.key) });
  const women = on.filter((l) => l.women), men = on.filter((l) => !l.women);
  if (state.sport === 'basket' || !women.length || !men.length) return on.map(item);
  return [{ head: t('lg.men') }, ...men.map(item), { head: t('lg.women') }, ...women.map(item)];
}
$id('leagueBtn').onclick = (e) => openMenu(e.currentTarget, [{ k: null, label: t('all') }, ...leagueItems()], state.filter, (k) => {
  state.filter = k;
  store.set('filter', k);
  loadLeagues();
  renderList();
  fadeIn($id('fixtureList'));
});
for (const [id, load] of [['outLeague', () => loadOutrights()], ['btLeague', () => loadBacktest()]]) {
  $id(id).onclick = (e) => openMenu(e.currentTarget, leagueItems(), state[id], (k) => {
    state[id] = k;
    loadLeagues();
    load();
  });
}

// ---------- List of matches ----------
function setRange(r) {
  state.range = r;
  store.set('range', r);
  $$('#range button').forEach((x) => x.classList.toggle('on', x.dataset.range === r));
  tabs($id('range'));
}
$$('#range button').forEach((b) => (b.onclick = () => {
  if (state.range === b.dataset.range) return;
  setRange(b.dataset.range);
  loadFixtures(true);
}));

const RANGE_DAYS = { today: [1, 1], 3: [1, 3], 7: [1, 7], past: [10, 0], next: [0, 0] };

// Every request has a number: if the range changes halfway, the last one wins.
let fixturesReq = 0;
async function loadFixtures(skeleton = false) {
  const req = ++fixturesReq;
  const el = $id('fixtureList');
  const fresh = skeleton || !state.fixtures.length;
  try {
    const [backDays, aheadDays] = RANGE_DAYS[state.range] ?? RANGE_DAYS.past;
    const task = invoke('fixtures', { backDays, aheadDays: Math.ceil(aheadDays) });
    let all = fresh ? await withSkeleton(() => (el.innerHTML = skFixtures()), task, () => req === fixturesReq) : await task;
    if (req !== fixturesReq) return;
    if (state.range === 'today') {
      const end = new Date().setHours(23, 59, 59, 999);
      all = all.filter((f) => f.utc * 1000 <= end && f.utc * 1000 > Date.now() - 3 * 3600e3);
    } else if (state.range === 'next') {
      all = all.filter((f) => f.status !== 'ft' && f.utc * 1000 < Date.now() + aheadDays * 864e5);
    } else if (state.range !== 'past') {
      all = all.filter((f) => f.status !== 'ft');
    } else {
      all = all.filter((f) => f.status === 'ft').reverse();
    }
    state.fixtures = all;
    renderList();
    if (fresh) {
      fadeIn(el);
      el.scrollTop = 0;
    }
  } catch (e) {
    if (req === fixturesReq) failed(el, e, () => loadFixtures(true), '');
  }
}

const visibleFixtures = () => state.fixtures.filter((f) => f.sport === state.sport && (!state.filter || f.league === state.filter));

/// "Today, Tuesday 22 December"
function dayName(d) {
  const midnight = (x) => new Date(x).setHours(0, 0, 0, 0);
  const diff = Math.round((midnight(d) - midnight(Date.now())) / 864e5);
  return cap((Math.abs(diff) < 2 ? fmtRel.format(diff, 'day') + ', ' : '') + fmtDay.format(d));
}

function renderList() {
  const el = $id('fixtureList');
  const items = visibleFixtures();
  if (!items.length) {
    el.innerHTML = emptyKind() === 'fill' ? skFixtures(5) : `<p class="none">${t('list.none')}</p>`;
    if (emptyKind() === 'none' && state.range !== 'past') offerNext(el);
    return;
  }
  // Day → league → matches. Leagues follow the first match of the day of each one.
  const days = new Map();
  for (const f of items) {
    const d = dayName(dateOf(f.utc));
    const lg = `${f.league_name}${f.round ? `${MID}${t('hero.round', f.round)}` : ''}`;
    if (!days.has(d)) days.set(d, new Map());
    const byLeague = days.get(d);
    if (!byLeague.has(lg)) byLeague.set(lg, []);
    byLeague.get(lg).push(f);
  }
  const cols = state.sport === 'basket' ? '<b>1</b><b>2</b>' : '<b>1</b><b>X</b><b>2</b>';
  el.innerHTML = [...days].map(([d, byLeague]) => `<h3 class="day">${esc(d)}</h3>` + [...byLeague].map(([lg, fs]) => `<h4 class="lg-name"><span>${esc(lg)}</span>${cols}</h4>${fs.map(fixtureHtml).join('')}`).join('')).join('');
}

/// Empty range (winter breaks, rest days): offers the first day with matches, within two months.
async function offerNext(el) {
  const req = fixturesReq;
  const all = await invoke('fixtures', { backDays: 0, aheadDays: 60 }).catch(() => []);
  const next = all.find((f) => f.sport === state.sport && (!state.filter || f.league === state.filter) && f.status === 'sched' && f.utc * 1000 > Date.now());
  if (!next || req !== fixturesReq || visibleFixtures().length) return;
  el.insertAdjacentHTML('beforeend', `<button class="btn">${t('list.next', fmtShort.format(dateOf(next.utc)))}</button>`);
  $(':scope > .btn', el).onclick = async () => {
    const end = dateOf(next.utc).setHours(23, 59, 59, 999);
    RANGE_DAYS.next = [0, (end - Date.now()) / 864e5];
    setRange('next');
    await loadFixtures(true);
    if (state.selected == null) openMatch(visibleFixtures()[0]?.id ?? null);
  };
}

function fixtureHtml(f) {
  const bk = f.sport === 'basket';
  const ps = bk ? [f.p1, f.p2] : [f.p1, f.px, f.p2];
  const top = Math.max(...ps);
  const tone = bk ? ['h', 'a'] : ['h', 'x', 'a'];
  const done = f.status === 'ft';
  const info = [
    f.market && ['chart-no-axes-column', t('tag.odds')],
    f.lineup === 'standard' && ['users', t('tag.lineups')],
  ].filter(Boolean).map(([i, s]) => `<i title="${esc(s)}">${ic(i)}</i>`).join('');
  const [time, half] = f.status === 'live' ? [`<b class="live">${t('tag.live')}</b>`, ''] : clock(dateOf(f.utc));
  return `<button class="fx ${bk ? 'bk' : ''} ${state.selected === f.id ? 'on' : ''}" data-id="${f.id}">
      ${done ? `<span class="fx-t sc"><b>${f.hg}</b><b>${f.ag}</b></span>`
      : `<span class="fx-t">${time}<span>${half}${info}</span></span>`}
      <span class="fx-r"><span>${esc(f.home)}</span><span class="fx-p">${ps.map((p, i) => `<b class="${p === top ? 'fav ' + tone[i] : ''}">${pct(p, 0)}</b>`).join('')}</span></span>
      <span class="fx-r"><span>${esc(f.away)}</span><small>${bk ? `${t('fx.margin')} ${pts(f.margin)}${MID}${t('fx.total')} ${num(f.total, 0)}` : `${t('fx.over')} ${pct(f.over25, 0)}${MID}${t('fx.gg')} ${pct(f.gg, 0)}`}</small></span>
    </button>`;
}
$id('fixtureList').addEventListener('click', (e) => {
  const b = e.target.closest('.fx[data-id]');
  if (b) openMatch(Number(b.dataset.id));
});
arrows($id('fixtureList'), '.fx[data-id]');

/// Why there is nothing to show. If no match of the chosen leagues has arrived yet: "fill" during the download, "offline"
/// without a connection, "wait" if the pass ended like this (requests of the day used up, sources paused). Otherwise "none".
function emptyKind() {
  const on = activeLeagues();
  if (!on.length || on.some((l) => l.matches)) return 'none';
  if (state.sync?.offline) return 'offline';
  return state.sync?.next_run && !state.sync.running ? 'wait' : 'fill';
}
const EMPTY = {
  none: ['empty.title', 'empty.text'], fill: ['empty.fillTitle', 'empty.fillText'],
  offline: ['st.offline', 'empty.offlineText'], wait: ['empty.waitTitle', 'empty.waitText'],
};
/// Message on screen, with the time of the next attempt: written again if it changes.
const emptyKey = () => (emptyKind() === 'wait' ? `wait ${state.sync.next_run}` : emptyKind());
let emptyShown = null;
function renderEmpty(title, text, again = null) {
  emptyShown = title ? null : emptyKey();
  const kind = EMPTY[emptyKind()];
  title ??= t(kind[0]);
  text ??= t(kind[1], state.sync?.next_run ? fmtTime.format(dateOf(state.sync.next_run)) : '');
  $id('secTabs').hidden = true;
  $id('secBody').innerHTML = '';
  $id('head').innerHTML = `<section class="panel empty"><img src="icon.png" alt=""><h2>${esc(title)}</h2><p>${esc(text)}</p>${again ? retryBtn() : ''}</section>`;
  if (again) $('#head .btn').onclick = again;
}

// ---------- Analysis ----------
let analysisReq = 0;
async function openMatch(id, quiet = false) {
  const req = ++analysisReq;
  state.stale = false;
  if (!quiet) closePop();
  state.selected = id;
  $$('#fixtureList .fx').forEach((b) => b.classList.toggle('on', Number(b.dataset.id) === id));
  if (id == null) {
    state.analysis = null;
    return renderEmpty();
  }
  state.last[state.sport] = id;
  try {
    const task = invoke('analyze', { id });
    const a = quiet ? await task : await withSkeleton(skMatch, task, () => req === analysisReq);
    if (req !== analysisReq) return;
    // The pop-up opened in the meantime: the update waits until it closes.
    if (quiet && pop.el) {
      state.stale = true;
      return;
    }
    state.analysis = a;
    renderAnalysis();
    if (!quiet) {
      $id('detail').scrollTop = 0;
      fadeIn($id('detail'));
    }
  } catch (e) {
    if (req !== analysisReq) return;
    state.analysis = null;
    renderEmpty(t('analysis.na'), errText(e), () => openMatch(id));
  }
}
/// Reads the open analysis again without moving anything; while odds are being typed, it waits.
function refreshAnalysis() {
  if (!state.selected) return;
  if (pop.el || document.activeElement?.matches('input')) state.stale = true;
  else openMatch(state.selected, true);
}

const isBasket = (a) => a.sport === 'basket';
const secKey = (a) => (isBasket(a) ? 'bkSection' : 'section');

function renderAnalysis() {
  const a = state.analysis;
  // The tones of home and away follow the sport of the match on screen, not the one chosen in the list.
  $id('detail').dataset.sport = isBasket(a) ? 'basket' : 'football';
  $id('head').innerHTML = headHtml(a);
  renderSecTabs(a);
  renderSection(a);
}
function renderSection(a) {
  const s = state[secKey(a)];
  $id('secBody').innerHTML = s === 0 ? (isBasket(a) ? bkOverview(a) : overview(a)) : sectionHtml(a, s);
}

function renderSecTabs(a) {
  const nav = $id('secTabs');
  const sc = $('.sec-scroll', nav);
  const key = secKey(a);
  const [pre, n] = isBasket(a) ? ['bsec.', 6] : ['sec.', 8];
  state[key] = Math.min(state[key], n - 1);
  nav.hidden = false;
  if (nav.dataset.is !== pre + LANG) {
    nav.dataset.is = pre + LANG;
    sc.innerHTML = times(n, (i) => `<button data-s="${i}">${t(pre + i)}</button>`);
  }
  $$('button', sc).forEach((b) => {
    b.classList.toggle('on', Number(b.dataset.s) === state[key]);
    b.onclick = () => {
      state[key] = Number(b.dataset.s);
      store.set(key, state[key]);
      closePop();
      renderSecTabs(a);
      renderSection(a);
      // Starts again from the top of the section, with the tabs where they are (right below the header).
      const d = $id('detail');
      d.scrollTop = Math.min(d.scrollTop, $id('head').offsetHeight + parseFloat(getComputedStyle(nav).marginTop));
      fadeIn($id('secBody'));
    };
  });
  tabs(nav);
  revealTab();
}
// When the sections do not all fit: the wheel scrolls sideways, the chosen item stays in view, a fade marks the side
// where there are more.
function revealTab() {
  const sc = $('.sec-scroll');
  const on = $('button.on', sc);
  if (on) sc.scrollTo({ left: on.offsetLeft - (sc.clientWidth - on.offsetWidth) / 2, behavior: lessMotion.matches ? 'instant' : 'smooth' });
  tabEdges();
}
function tabEdges() {
  const sc = $('.sec-scroll');
  sc.classList.toggle('more-l', sc.scrollLeft > 2);
  sc.classList.toggle('more-r', sc.scrollLeft + sc.clientWidth < sc.scrollWidth - 2);
}
$('.sec-scroll').addEventListener('scroll', tabEdges, { passive: true });
$('.sec-scroll').addEventListener('wheel', (e) => {
  const sc = e.currentTarget;
  if (sc.scrollWidth <= sc.clientWidth || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
  e.preventDefault();
  sc.scrollLeft += e.deltaY;
}, { passive: false });
new ResizeObserver(revealTab).observe($('.sec-scroll'));

// ---------- Match header ----------
// Initials of win / draw / loss in the chosen language.
const FORM_LETTERS = { it: 'VNP', en: 'WDL', es: 'VED', fr: 'VND', de: 'SUN', pt: 'VED' };

/// Last five matches, oldest first. Solid = won, outlined = drawn, dim = lost. With the mouse every letter tells its own
/// match; from the keyboard the row is a single stop and tells them all.
function formHtml(form) {
  const letters = FORM_LETTERS[LANG] || FORM_LETTERS.en;
  const all = [];
  const row = form.slice(0, 5).reverse().map((f) => {
    const us = f.gf ?? f.pf, them = f.ga ?? f.pa;
    const r = us > them ? 0 : us === them ? 1 : 2;
    const xg = f.xgf != null ? ` (xG ${num(f.xgf, 1)}–${num(f.xga, 1)})` : '';
    all.push(`${t(f.home ? 'form.home' : 'form.away', f.opponent)} ${us}–${them}${xg}`);
    return `<i class="${'wdl'[r]}" data-tip="${esc(all.at(-1))}">${letters[r]}</i>`;
  }).join('');
  return row && `<span class="form" tabindex="0" data-tip="${esc(all.join('\n'))}">${row}</span>`;
}

// Warnings: "odds not available" depends on the source (football-data, ESPN).
function warnText(a, w) {
  if (w === 'no_market') {
    if (isBasket(a)) return t('warn.bk.no_market');
    if (state.leagues.find((l) => l.key === a.league)?.women) return t('warn.w.no_market');
  }
  return t('warn.' + w);
}

function headHtml(a) {
  const bk = isBasket(a);
  const f = a.methods.at(-1);
  const rank = (tm) => [
    bk ? t('hero.record', tm.wins, tm.losses) : '',
    tm.position ? (bk ? `${t('hero.pos', tm.position)}${tm.group ? ` ${tm.group}` : ''}` : t('hero.pts', tm.position, tm.points)) : '',
    tm.elo ? `Elo ${num(tm.elo, 0)}` : '',
  ].filter(Boolean).join(MID);
  const side = (tm, tone) => `<div class="side ${tone === 'a' ? 'away' : ''}"><h2>${dot(tone)}<span>${esc(tm.name)}</span></h2><p>${esc(rank(tm))}</p>${formHtml(tm.form)}</div>`;
  const d = bk ? 1 : 2;
  const exp = `${num(bk ? a.exp_home : a.lambda_home, d)} – ${num(bk ? a.exp_away : a.lambda_away, d)}`;
  const expName = t(bk ? 'hero.bkExp' : 'hero.lambda');
  const where = [cap(fmtFull.format(dateOf(a.utc))), a.league_name, a.round ? t('hero.round', a.round) : ''].filter(Boolean).join(MID);
  // Home, (draw,) away: the numbers lie above their part of the bar.
  const parts = bk ? [['1', f.p1, 'h'], ['2', f.p2, 'a']] : [['1', f.p1, 'h'], ['X', f.px, 'x'], ['2', f.p2, 'a']];
  // Without any lineup there is no point in saying that it is not official.
  const notes = a.warnings.filter((w) => w !== 'lineup_unofficial' || !a.warnings.includes('no_lineup'));
  return `<section class="panel score">
      <div class="duel">
        ${side(a.home, 'h')}
        <div class="vs"><span>${esc(where)}</span>${a.score ? `<strong>${a.score[0]} – ${a.score[1]}</strong><span>${t(a.status === 'ft' ? 'hero.final' : 'hero.live')}${a.ot ? `${MID}${t('hero.ots')}` : ''}</span><span>${expName} ${exp}</span>` : `<strong>${exp}</strong><span>${expName}</span>`}</div>
        ${side(a.away, 'a')}
      </div>
      <div class="split" style="--mid:${((f.p1 + (f.px ?? 0) / 2) * 100).toFixed(1)}%">
        <div class="split-n">${parts.map(([l, p, tone]) => `<span class="${tone}"><i>${l}</i><b>${pct(p)}</b></span>`).join('')}</div>
        <div class="split-b">${parts.map(([, p, tone]) => `<i class="${tone}" style="flex-grow:${p}"></i>`).join('')}</div>
      </div>
      ${notes.length ? `<ul class="notes">${notes.map((w) => `<li>${ic('triangle-alert')}${esc(warnText(a, w))}</li>`).join('')}</ul>` : ''}
    </section>`;
}

// ---------- Overview ----------
/// The two teams compared. rows: {label, h, a, th, ta, tip}. Where there are h and a (distance from the average, positive =
/// stronger, `null` if missing) the teams are two dots on the same line, with the average in the middle; otherwise only the
/// values stay. A row with neither says nothing and is left out.
function compare(a, rows) {
  rows = rows.filter((r) => r.h !== null || r.a !== null);
  const max = Math.max(...rows.flatMap((r) => [r.h, r.a]).filter((v) => !none(v)).map(Math.abs), isBasket(a) ? 6 : 0.2) * 1.08;
  const spot = (tone, v) => (none(v) ? '' : `<i class="${tone}" style="--x:${(50 + (v / max) * 50).toFixed(1)}%"></i>`);
  return `<div class="cmp">
      <span class="ch"></span><span class="ch ax">${t('ov.avg')}</span><span class="ch">${teamHead('h')}</span><span class="ch">${teamHead('a')}</span>
      ${rows.map((r) => `<span class="cl">${esc(r.label)}</span>${r.h === undefined ? '<span></span>' : `<span class="trk"${r.tip ? ` data-tip="${esc(r.tip)}"` : ''}>${spot('h', r.h)}${spot('a', r.a)}</span>`}<b>${esc(r.th)}</b><b>${esc(r.ta)}</b>`).join('')}
    </div>`;
}

const sub = (s) => `<small>${esc(s)}</small>`;
const panel = (title, body, cls = '', note = '', action = '') => {
  const h = `<h3>${esc(title)}${note ? sub(note) : ''}</h3>`;
  return `<section class="panel card ${cls}">${action ? `<div class="card-head">${h}${action}</div>` : h}${body}</section>`;
};
const muted = (s) => `<p class="note">${s}</p>`;

/// Table: head = headings, rows = rows of ready-made HTML cells.
const table = (head, rows, cls = '') => `<div class="tw"><table class="t ${cls}"><thead><tr>${head.map((h) => `<th>${h}</th>`).join('')}</tr></thead><tbody>${rows.map((r) => `<tr${r.cls ? ` class="${r.cls}"` : ''}>${(r.cells ?? r).map((c) => `<td>${c}</td>`).join('')}</tr>`).join('')}</tbody></table></div>`;
/// Name with its explanation next to it (on a new line if there is no room).
const named = (name, note) => `<span class="nm"><span>${esc(name)}</span>${note ? sub(note) : ''}</span>`;

const kv = (rows) => `<dl class="kv">${rows.filter(Boolean).map(([k, v]) => `<dt>${esc(k)}</dt><dd>${v}</dd>`).join('')}</dl>`;
/// Translation of a code of the source; if there is none, the original text.
const coded = (pre, s) => (t(pre + s) === pre + s ? s : t(pre + s));
const bodyPart = (s) => (t('body.' + s.toLowerCase()) === 'body.' + s.toLowerCase() ? s : t('body.' + s.toLowerCase()));

/// Expected return as the source writes it ("Mid January 2026", "About 1-2 weeks", a date), in the chosen language.
function returnText(s) {
  if (!s) return '–';
  const month = s.match(/^(Early|Mid|Late) (\w+ )(\d{4})$/);
  if (month) return t('ret.' + month[1].toLowerCase(), fmtMonth.format(new Date(`${month[2]}1, ${month[3]}`)));
  const weeks = s.match(/^About (\d+)-(\d+) weeks$/);
  if (weeks) return t('ret.weeks', `${weeks[1]}–${weeks[2]}`);
  return /^\d+\/\d+\/\d{4}/.test(s) ? fmtShort.format(new Date(s)) : coded('ret.', s);
}

/// Absent players by team, the ones who matter most first. cols: [[heading, cell]]; 'tx' columns are text.
function absentsHtml(items, weight, cols, none) {
  if (!items.length) return muted(none);
  const side = (tone) => {
    const xs = items.filter((x) => x.home === (tone === 'h')).sort((x, y) => weight(y) - weight(x));
    return table([teamHead(tone), ...cols.map(([h]) => h)], xs.length ? xs.map((x) => [esc(x.name), ...cols.map(([, f]) => f(x))]) : [[t('ov.nobody'), ...cols.map(() => '')]], 'abs');
  };
  return `<div class="two">${side('h')}${side('a')}</div>`;
}

const adjTable = (a, detail, fmt) => (a.adjustments.length
  ? table([t('th.factor'), teamHead('h'), teamHead('a')], a.adjustments.map((x) => [named(t('adj.' + x.id), detail(x)), fmt(x.home_att), fmt(x.away_att)]), 'teams')
  : muted(t('ov.noAdj')));

function methodNote(m) {
  const a = m.args;
  switch (m.id) {
    case 'goals': return t('method.goals.note', num(a[0], 3), num(a[1], 0));
    case 'xg': return t('method.xg.note', num(a[0], 0));
    case 'elo': return t('method.elo.note', pts(a[0], 0));
    case 'odds': return t('method.odds.note', num(a[0], 0));
    case 'context': return t('method.context.note', pct(a[0], 0), pct(a[1], 0));
    case 'market': return t('method.market.note', pct(a[0]));
    case 'final': return t('method.final.note', pct(a[0], 0));
    default: return '';
  }
}

function adjDetail(x) {
  const a = x.args;
  switch (x.id) {
    case 'absences': return t('adj.absences.d', pct(a[0], 0), pct(a[1], 0), pct(a[2], 0), pct(a[3], 0));
    case 'rest': return t('adj.rest.d', num(a[0], 1), num(a[1], 1));
    case 'weather': return t('adj.weather.d', num(a[0], 1), num(a[1], 0), num(a[2], 1));
    default: return t('adj.' + x.id + '.d');
  }
}

const LINEUPS = { standard: 'lineups.official', predicted: 'lineups.predicted', lastStarting11: 'lineups.last' };
function overview(a) {
  const { home: h, away: w, expect: e } = a;
  // Ratings: 1 = league average. Attack 1.12 = scores 12% more; defence 0.93 = concedes 7% less.
  const rate = (label, x, y, flip) => {
    const v = (r) => (none(r) ? null : flip ? 1 - r : r - 1);
    const text = (r) => (none(r) ? '–' : signed(v(r), 0));
    return { label, h: v(x), a: v(y), th: text(x), ta: text(y), tip: t(flip ? 'tape.def' : 'tape.att', num(x), num(y)) };
  };
  const both = (label, f) => ({ label, th: f(h, 'home'), ta: f(w, 'away') });
  const teams = compare(a, [
    rate(t('r.attG'), h.attack_goals, w.attack_goals), rate(t('r.defG'), h.defense_goals, w.defense_goals, true),
    rate(t('r.attX'), h.attack_xg, w.attack_xg), rate(t('r.defX'), h.defense_xg, w.defense_xg, true),
    rate(t('r.attO'), h.attack_odds, w.attack_odds), rate(t('r.defO'), h.defense_odds, w.defense_odds, true),
    both(t('e.corners'), (_, s) => num(e['corners_' + s], 1)), both(t('e.yellow'), (_, s) => num(e['yellow_' + s], 1)),
    both(t('kv.rest'), (x) => num(x.rest_days, 0)), both(t('kv.next'), (x) => num(x.next_days, 0)),
    both(t('r.weight'), (x) => num(x.data_weight, 0)),
  ]);

  const methods = table([t('th.method'), '1', 'X', '2', ouName('2.5', 'o'), t('th.gg'), t('th.lambda')], a.methods.map((m, i) => ({
    cls: i === a.methods.length - 1 ? 'hl' : '',
    cells: [named(m.id === 'market' ? t('method.market', t('src.' + m.source)) : t('method.' + m.id), methodNote(m)),
      pct(m.p1), pct(m.px), pct(m.p2), pct(m.over25), pct(m.gg), none(m.lh) ? '–' : `${num(m.lh)} – ${num(m.la)}`],
  })));

  const wt = a.weather, rs = a.referee_stats;
  const info = kv([
    [t('kv.stadium'), esc([a.stadium, a.city].filter(Boolean).map(placeName).join(', ') || '–')],
    [t('kv.referee'), esc(a.referee ?? t('kv.refNA')) + (rs ? sub(t('kv.refStats', num(rs.matches, 0), num(rs.yellow_pm, 1), num(rs.red_total, 0), num(rs.pen_total, 0))) : '')],
    rs && [t('e.refY'), signed(e.referee_factor_cards - 1, 0)],
    rs && [t('e.refR'), signed(e.referee_factor_red - 1, 0)],
    rs && [t('e.refP'), signed(e.referee_factor_pens - 1, 0)],
    [t('kv.weather'), wt ? esc(`${num(wt.temperature, 0)}°, ${t('kv.weatherFmt', num(wt.precipitation, 1), num(wt.windSpeed, 0))}`) : '–'],
    [t('kv.lineups'), LINEUPS[a.lineup_type] ? t(LINEUPS[a.lineup_type]) : '–'],
  ]);
  const model = kv([
    [t('e.red'), num(e.red_total)],
    [t('e.pens'), num(e.penalties)],
    [t('e.half'), pct(a.first_half_share)],
    [t('e.xgw'), pct(a.xg_weight, 0)],
    [t('e.ow'), pct(a.odds_weight, 0)],
    [t('e.mw'), pct(a.market_weight, 0)],
    [t('e.rho'), num(a.rho, 3)],
  ]);

  const re = a.groups.find((g) => g.id === 'ft-re');
  return `<div class="cards">
      ${re ? panel(t('g.re'), scoreMatrix(re), 'w2', t('ov.topSub')) : ''}
      ${panel(t('ov.compare'), teams, 'w2', t('ov.compareSub'))}
      ${panel(t('ov.methods'), methods, 'wide', t('ov.methodsSub'))}
      ${panel(t('ov.absents'), absentsHtml(a.absents, (x) => x.xg_share, [
        // Almost always an injury: the reason is written only when it is another one.
        [t('th.return'), (x) => esc([x.reason !== 'injury' && x.reason ? coded('reason.', x.reason) : '', returnText(x.expected_return)].filter(Boolean).join(', '))],
        [t('th.xgShare'), (x) => pct(x.xg_share)],
      ], t('ov.noAbs')), a.absents.length ? 'wide' : '')}
      ${panel(t('ov.adj'), adjTable(a, adjDetail, (x) => signed(x - 1)), a.adjustments.length ? 'wide' : '', a.adjustments.length ? t('ov.adjSub') : '')}
      ${panel(t('ov.match'), info)}
      ${panel(t('ov.expect'), model, 'num')}
    </div>`;
}

// ---------- Basketball overview ----------
function bkMethodNote(m) {
  const a = m.args;
  switch (m.id) {
    case 'ratings': return t('bm.ratings.note', num(a[0], 0), pts(a[1]));
    case 'recent': return t('bm.recent.note', num(a[0], 0));
    case 'elo': return t('method.elo.note', pts(a[0], 0));
    case 'espn': return t('bm.espn.note');
    case 'context': return t('bm.context.note');
    case 'market': return t('bm.market.note', pct(a[0]));
    case 'final': return t('method.final.note', pct(a[0], 0));
    default: return '';
  }
}

/// Curve of the margins: the bell of the model, split into the same margins as the markets. On the left the home team wins.
function marginCurve(a) {
  const g = a.groups.find((x) => x.id === 'bk-wm');
  if (!g) return '';
  const of = (s) => g.markets.filter((m) => m.key.includes(`|wm:${s}:`));
  const cols = [...of('1').reverse(), ...of('2')];
  const n = cols.length, half = n / 2, w = 80, height = 132;
  // Every column is worth 5 points, the last one on each side collects all the rest.
  const x = (margin) => (half - margin / 5) * w;
  const y = (margin) => Math.exp(-0.5 * ((margin - a.margin) / a.sigma_margin) ** 2);
  const slice = (i) => {
    const from = i * w + 1, to = (i + 1) * w - 1;
    let d = `M${from} ${height}`;
    for (let k = 0; k <= 10; k++) {
      const px = from + ((to - from) * k) / 10;
      d += `L${px.toFixed(1)} ${(height - y((half - px / w) * 5) * (height - 8)).toFixed(1)}`;
    }
    return `<path class="${i < half ? 'h' : 'a'}" d="${d}L${to} ${height}Z"/>`;
  };
  const mean = Math.max(2, Math.min(n * w - 2, x(a.margin)));
  return panel(t('ov.margin'), `<div class="mg" style="--n:${n}">
      <div class="mg-h"><span>${teamHead('h')}</span><b style="--x:${((mean / (n * w)) * 100).toFixed(1)}%">${esc(t('lbl.wm', a[a.margin < 0 ? 'away' : 'home'].name, num(Math.abs(a.margin), 1)))}</b><span>${teamHead('a')}</span></div>
      <svg viewBox="0 0 ${n * w} ${height}" preserveAspectRatio="none" aria-hidden="true">${times(n, slice)}<path class="mean" d="M${mean.toFixed(1)} 0V${height}"/></svg>
      <div class="board tight" style="--n:${n}">${cols.map((m) => `<span class="bh">${esc(m.key.split(':')[2].replace('-', '–'))}</span>`).join('')}${cols.map((m) => tile(m)).join('')}</div>
    </div>`, 'wide', t('ov.marginSub'));
}

function bkOverview(a) {
  const { home: h, away: w } = a;
  // Points above the average; defence is turned over, so positive always means "stronger".
  const rate = (label, k, flip) => {
    const v = (x) => (none(x[k]) ? null : flip ? -x[k] : x[k]);
    const text = (x) => (none(x[k]) ? '–' : pts(v(x)));
    return { label, h: v(h), a: v(w), th: text(h), ta: text(w) };
  };
  const both = (label, f) => ({ label, th: f(h), ta: f(w) });
  const teams = compare(a, [
    rate(t('r.off'), 'off'), rate(t('r.def'), 'def', true), rate(t('r.offR'), 'off_recent'), rate(t('r.defR'), 'def_recent', true),
    both(t('kv.rest'), (x) => num(x.rest_days, 0)), both(t('r.weight'), (x) => num(x.data_weight, 0)),
  ]);

  const methods = table([t('th.method'), '1', '2', t('th.margin'), t('th.total'), t('hero.bkExpCap')], a.methods.map((m, i) => ({
    cls: i === a.methods.length - 1 ? 'hl' : '',
    cells: [named(m.id === 'market' ? t('bm.market', m.source || 'ESPN') : m.id === 'final' ? t('method.final') : t('bm.' + m.id), bkMethodNote(m)),
      pct(m.p1), pct(m.p2), pts(m.margin), num(m.total, 1), none(m.home) ? '–' : `${num(m.home, 1)} – ${num(m.away, 1)}`],
  })));

  const q = a.quarters ? a.quarters[0].map((x, i) => `${i < 4 ? 'Q' + (i + 1) : 'OT' + (i - 3)} ${x}–${a.quarters[1][i]}`).join(MID) : null;
  const info = kv([
    [t('kv.venue'), esc(placeName(a.venue) ?? '–') + (a.neutral ? sub(t('kv.neutral')) : '')],
    q && [t('kv.quarters'), q],
    [t('e.total'), `${num(a.total, 1)}${sub(`± ${num(a.sigma_total, 1)}`)}`],
    [t('e.margin'), `${pts(a.margin)}${sub(`± ${num(a.sigma_margin, 1)}`)}`],
    [t('e.pot'), pct(a.p_ot)],
    [t('e.hfa'), pts(a.hfa)],
    [t('e.qshares'), a.shares.map((x) => pct(x, 0)).join(' / ')],
    [t('e.mw'), pct(a.market_weight, 0)],
  ]);
  const adjD = (x) => t(x.id === 'b2b' ? 'adj.b2b.d' : 'adj.injuries.d', num(x.args[0], 1), num(x.args[1], 1));

  return `<div class="cards">
      ${marginCurve(a)}
      ${panel(t('ov.compare'), teams, 'w2', t('ov.bkCompareSub'))}
      ${panel(t('ov.match'), info)}
      ${panel(t('ov.methods'), methods, 'wide', t('ov.methodsSub'))}
      ${panel(t('ov.injuries'), absentsHtml(a.injuries, (x) => x.impact, [
        [t('th.status'), (x) => esc([coded('inj.', String(x.status).toLowerCase()), x.detail && bodyPart(x.detail)].filter(Boolean).join(', '))],
        [t('th.ppg'), (x) => num(x.ppg, 1)],
        [t('th.impact'), (x) => (x.impact > 0.05 ? pts(-x.impact) : '–')],
      ], t('ov.noInj')), a.injuries.length ? 'wide' : '', a.injuries.length ? t('ov.injSub') : '')}
      ${panel(t('ov.adj'), adjTable(a, adjD, (x) => pts(x)), a.adjustments.length ? 'wide' : '', a.adjustments.length ? t('ov.bkAdjSub') : '')}
    </div>`;
}

// ---------- Slip ----------
const slipEl = $id('slip');
const slipOpen = () => !slipEl.hidden;
function toggleSlip(open = !slipOpen()) {
  slipEl.hidden = !open;
  document.body.classList.toggle('slip-open', open);
  $id('slipBtn').setAttribute('aria-expanded', open);
  if (!open) return;
  renderSlip();
  if (!lessMotion.matches) slipEl.animate([{ opacity: 0, transform: 'translateX(12px)' }, { opacity: 1, transform: 'none' }], { duration: 220, easing: EASE });
}
$id('slipBtn').onclick = () => toggleSlip();
$id('slipClose').onclick = () => toggleSlip(false);
$id('slipClear').onclick = () => dropLegs([...state.slip]);

function slipCount() {
  $id('slipCount').textContent = state.slip.length || '';
  $id('slipClear').hidden = !state.slip.length;
}
function saveSlip() {
  store.set('slip', state.slip);
  slipCount();
  if (slipOpen()) renderSlip();
}

// Takes outcomes off the slip together with the odds typed in: the cell of the market goes back to neutral (no value left
// standing out from a bet that is gone).
async function dropLegs(legs) {
  state.slip = state.slip.filter((l) => !legs.includes(l));
  saveSlip();
  const a = state.analysis;
  if (a) {
    a.user_odds = a.user_odds.filter(([k]) => !legs.some((l) => l.match_id === a.match_id && l.key === k));
    paintTiles();
  }
  await flushOdds();
  await Promise.all(legs.map((l) => invoke('set_odds', { id: l.match_id, market: l.key, odds: null })));
}

function toggleLeg(m) {
  const a = state.analysis;
  const leg = state.slip.find((l) => l.match_id === a.match_id && l.key === m.key);
  if (leg) return dropLegs([leg]);
  const odds = userOdds(m.key) ?? m.book ?? null;
  const market = groupFull(a.groups.find((g) => g.markets.includes(m)));
  state.slip.push({ match_id: a.match_id, key: m.key, label: mkLabel(m), market, event: `${a.home.name} – ${a.away.name}`, odds, utc: a.utc });
  paintTiles(m.key);
  toast(t(odds ? 'toast.added' : 'toast.addedNoOdds'));
  saveSlip();
}

let slipReq = 0;
async function renderSlip() {
  const req = ++slipReq;
  const body = $id('slipBody');
  if (!state.slip.length) {
    body.innerHTML = `<p class="note">${t('slip.empty')}</p>${legsGuide(0.7)}`;
    return;
  }
  body.innerHTML = state.slip.map((l, i) => `<div class="leg">
      <b>${esc(l.label)}</b><small>${esc(l.market ?? '')}</small>
      <small class="ev">${esc(l.event)}${MID}${esc(fmtShort.format(dateOf(l.utc)))}</small><span id="leg${i}"></span>
      <input inputmode="decimal" data-i="${i}" placeholder="${esc(t('slip.oddsPh'))}" aria-label="${esc(t('mk.oddsTitle'))}" value="${oddField(l.odds)}">
      <button class="ib" data-i="${i}" title="${esc(t('slip.remove'))}">${ic('x')}</button>
    </div>`).join('') + '<div id="slipSum"></div>';
  $$('.leg button', body).forEach((b) => (b.onclick = () => dropLegs([state.slip[Number(b.dataset.i)]])));
  $$('.leg input', body).forEach((inp) => (inp.onchange = () => {
    state.slip[Number(inp.dataset.i)].odds = readOdds(inp.value);
    saveSlip();
  }));
  const sum = $id('slipSum');
  if (state.slip.some((l) => !(l.odds > 1))) {
    sum.innerHTML = `<p class="note">${t('slip.needOdds')}</p>`;
    return;
  }
  try {
    const task = invoke('slip', { legs: state.slip.map((l) => ({ match_id: l.match_id, key: l.key, odds: l.odds })) });
    const r = await withSkeleton(() => (sum.innerHTML = skRows(5)), task, () => req === slipReq);
    if (req !== slipReq) return;
    r.legs.forEach((lg) => {
      const el = $id('leg' + state.slip.findIndex((l) => l.match_id === lg.match_id && l.key === lg.key));
      if (el) el.innerHTML = `${pct(lg.p)}${MID}${t('th.fair')} ${odd(1 / lg.p)}<em class="${evClass(lg.ev)}">${signed(lg.ev)}</em>`;
    });
    sum.innerHTML = `<dl class="total"><dt>${t('slip.odds')}</dt><dd>${odd(r.odds)}</dd><dt>${t('slip.ev')}</dt><dd><em class="${evClass(r.ev)}">${signed(r.ev)}</em></dd></dl>
      ${kv([[t('slip.p'), pct(r.p, 2)], [t('th.fair'), odd(1 / r.p)], [t('slip.kelly'), pct(r.kelly, 2)]])}
      ${r.legs.length > 3 ? `<p class="note warn">${ic('triangle-alert')}${t('slip.many')}</p>` : ''}
      ${r.correlated.length ? muted(t('slip.corr', esc(r.correlated.join(', ')), t(r.approx ? 'slip.corrApprox' : 'slip.corrExact'))) : ''}
      ${legsGuide(Math.pow(r.p_independent, 1 / r.legs.length), r.legs.length)}`;
  } catch (e) {
    if (req === slipReq) sum.innerHTML = `<p class="note">${esc(errText(e))}</p>`;
  }
}

/// How fast the chance of winning falls as events are added.
function legsGuide(p, now = 0) {
  const rows = [1, 2, 3, 4, 5, 6].map((n) => ({ cls: n === now ? 'hl' : '', cells: [n, pct(Math.pow(p, n)), pct(Math.pow(1.06, n) - 1, 0)] }));
  return `<div class="guide"><h3>${t('guide.title')}</h3>${muted(t('guide.sub', pct(p, 0)))}${table([t('guide.events'), t('guide.p'), t('guide.margin')], rows)}</div>`;
}

// ---------- Check on past matches ----------
$$('#btDays button').forEach((b) => (b.onclick = () => {
  state.btDays = Number(b.dataset.days);
  $$('#btDays button').forEach((x) => x.classList.toggle('on', x === b));
  tabs($id('btDays'));
  loadBacktest();
}));

/// Forecast against reality. On the diagonal the model is calibrated; a dot is as large as the matches it holds.
function calibration(bins) {
  const S = 320, L = 44, B = 32, max = Math.max(...bins.map((c) => c.n));
  const x = (p) => L + p * S, y = (p) => 8 + (1 - p) * S;
  const grid = [0, 0.25, 0.5, 0.75, 1].map((p) => `<path class="grid" d="M${L} ${y(p)}H${L + S}"/><text x="${L - 8}" y="${y(p) + 4}" text-anchor="end">${pct(p, 0)}</text><text x="${x(p)}" y="${S + 28}" text-anchor="middle">${pct(p, 0)}</text>`).join('');
  return `<div class="calib"><svg viewBox="0 0 ${L + S + 12} ${S + B + 24}" role="img" aria-label="${esc(t('bt.calib'))}">
      ${grid}<path class="diag" d="M${x(0)} ${y(0)}L${x(1)} ${y(1)}"/><path class="run" d="M${bins.map((c) => `${x(c.predicted).toFixed(1)} ${y(c.observed).toFixed(1)}`).join('L')}"/>
      ${bins.map((c) => `<circle tabindex="0" cx="${x(c.predicted).toFixed(1)}" cy="${y(c.observed).toFixed(1)}" r="${(4 + 8 * Math.sqrt(c.n / max)).toFixed(1)}" data-tip="${esc(t('bt.calibTip', pct(c.predicted, 0), pct(c.observed, 0), c.n))}"/>`).join('')}
      <text x="${L + S / 2}" y="${S + B + 18}" text-anchor="middle">${esc(t('bt.predicted'))}</text>
    </svg></div>`;
}

const stat = (label, value, note, cls = '') => `<div><span>${esc(label)}</span><b class="${cls}">${value}</b><small>${esc(note)}</small></div>`;

let btReq = 0;
async function loadBacktest() {
  const el = $id('btBody');
  if (!state.leagues.length) await loadLeagues();
  if (!state.btLeague) { el.innerHTML = `<p class="panel none">${t('out.none')}</p>`; return; }
  const req = ++btReq;
  try {
    const b = await withSkeleton(() => (el.innerHTML = `<section class="panel stats">${times(4, () => `<div>${sk('60%')}${sk('40%', 28)}${sk('70%')}</div>`)}</section>${skCards(2, 8)}`), invoke('backtest', { league: state.btLeague, days: state.btDays }), () => req === btReq);
    if (req !== btReq) return;
    el.innerHTML = backtestHtml(b);
    fadeIn(el);
  } catch (e) {
    if (req === btReq) failed(el, e, loadBacktest);
  }
}

function backtestHtml(b) {
  const bk = b.sport === 'basket';
  const model = b.scores.find((s) => s.id === 'model'), market = b.scores.find((s) => s.id === 'market');
  // Without bets there is no return to show: the note below the table explains it.
  const roi = (label, n, x) => (n ? stat(label, signed(x), t('bt.bets', num(n, 0))) : '');
  const stats = [
    model && stat(t('th.acc'), pct(model.accuracy), market ? t('bt.vsMarket', pct(market.accuracy)) : t('bt.calibN', num(model.n, 0))),
    model && stat(t(bk ? 'th.brierML' : 'th.brier'), num(model.brier, 3), market ? t('bt.vsMarket', num(market.brier, 3)) : t(bk ? 'bt.bk.chance' : 'bt.chance')),
    ...(bk ? [roi(t('bt.bk.ml'), b.value_bets, b.value_roi), roi(t('bt.bk.ats'), b.ats_bets, b.ats_roi), roi(t('bt.bk.ou'), b.ou_bets, b.ou_roi)]
      : [roi(t('bt.m'), b.value_bets, b.value_roi), roi(t('bt.b'), b.blend_bets, b.blend_roi)]),
  ];
  const head = bk ? [t('th.method'), t('th.matches'), t('th.brierML'), t('th.logloss'), t('th.acc'), t('th.maeM'), t('th.maeT')]
    : [t('th.method'), t('th.matches'), t('th.brier'), t('th.logloss'), t('th.acc'), t('th.brierOU')];
  const rows = b.scores.map((s) => [t(bk && s.id === 'model' ? 'score.bk.model' : 'score.' + s.id), num(s.n, 0), num(s.brier, 4), num(s.logloss, 4), pct(s.accuracy), ...(bk ? [num(s.mae_margin, 1), num(s.mae_total, 1)] : [num(s.brier_ou, 4)])]);
  const noOdds = bk && b.value_bets + b.ats_bets + b.ou_bets === 0;
  return `<section class="panel stats">${stats.filter(Boolean).join('')}</section>
    <div class="cards">
      ${panel(t('bt.calib'), calibration(b.calibration), 'cal', t('bt.calibSub'))}
      ${panel(b.league, table(head, rows, 'wrap')
        + kv([[t('bt.live'), num(b.live_predictions, 0)], b.live_brier != null && [t('bt.liveBrier'), num(b.live_brier, 3)]])
        + muted(t(bk ? 'bt.bk.note' : 'bt.note')) + muted(t(noOdds ? 'bt.bk.noOdds' : bk ? 'bt.bk.valueNote' : 'bt.valueNote')),
      'w3 num', t('bt.sub', fmtDate.format(dateOf(b.from)), fmtDate.format(dateOf(b.to))))}
    </div>`;
}

// ---------- Data ----------
const SOURCE_NAME = {
  fotmob: 'FotMob', fdcouk: 'football-data.co.uk', espn: 'ESPN', openligadb: 'OpenLigaDB', understat: 'Understat',
  fpl: 'Fantasy Premier League', openmeteo: 'Open-Meteo', euroleague: 'EuroLeague',
};
const megabytes = (b) => nf(b / 1048576, 0, { style: 'unit', unit: 'megabyte' });

/// What is going on. Months arrive as "202612": they are written in full.
function syncText(st) {
  const args = (st.args ?? []).map((x) => (st.step === 'month' && /^\d{6}$/.test(x) ? fmtMonth.format(new Date(x.slice(0, 4), x.slice(4) - 1)) : x));
  return t('sync.' + st.step, ...args);
}

/// "FotMob refuses requests (HTTP 403)". The technical detail stays in the tooltip.
function errorText({ source, why }) {
  const name = SOURCE_NAME[source];
  const code = why.match(/^HTTP (\d+)$/)?.[1];
  if (code) return t(code === '403' || code === '429' ? 'err.refused' : 'err.http', name, code);
  return why === 'invalid' ? `${name}: ${t('err.invalid')}` : t('err.down', name);
}

const pauseText = (b) => t('src.paused', fmtTime.format(dateOf(b.paused)), b.why === 'invalid' ? t('err.invalid') : b.why);
function budgetRow(b) {
  const pause = b.paused ? `<small class="warn">${ic('triangle-alert')}${esc(pauseText(b))}</small>` : '';
  return `<li><b>${SOURCE_NAME[b.source]}</b><span>${num(b.used, 0)} / ${num(b.limit, 0)}</span><i class="meter" style="--p:${Math.min(100, (b.used / b.limit) * 100).toFixed(1)}%"></i><small>${t('srcd.' + b.source)}</small>${pause}</li>`;
}

/// All the leagues in three groups, first the ones where the probabilities of the model get closest to the results
/// (`error`, lower is better). `on`: is it switched on?
function leaguesHtml(on) {
  const parts = [
    ['lg.men', (l) => l.sport === 'football' && !l.women],
    ['lg.women', (l) => l.sport === 'football' && l.women],
    ['lg.basket', (l) => l.sport === 'basket'],
  ];
  const row = (l) => {
    const info = [t('country.' + l.key), l.matches ? t(l.sport === 'basket' ? 'lg.bkMatches' : 'lg.matches', num(l.matches, 0), num(l.detailed, 0)) : l.enabled ? t('lg.empty') : ''];
    return `<label class="lg-row${l.suggested ? ' top' : ''}"><span><b>${esc(l.name)}${l.suggested ? `<em>${t('lg.suggested')}</em>` : ''}</b><small>${info.filter(Boolean).map(esc).join(MID)}</small></span>
      <i>${pct(l.winner)}</i>${l.over_under ? `<i>${pct(l.over_under)}</i>` : ''}<input type="checkbox" role="switch" class="switch" data-k="${l.key}" ${on(l) ? 'checked' : ''}></label>`;
  };
  return `<div class="leagues">${parts.map(([title, f]) => `<div><h4><span>${t(title)}</span>${title === 'lg.basket' ? `<span>${t('bsec.1')}</span>` : `<span>1X2</span><span title="${esc(`${t('g.ou')} ${num(2.5, 1)}`)}">${t('lg.ou', num(2.5, 1))}</span>`}</h4>${state.leagues.filter(f).sort((a, b) => a.error - b.error).map(row).join('')}</div>`).join('')}</div>${muted(t('lg.hitNote'))}`;
}

/// Panels on screen. During a download the page keeps changing: only the panel that changes is drawn again, and whoever
/// uses the keyboard stays where they were.
let dataParts = [];
async function loadData() {
  const el = $id('dataBody');
  const task = Promise.all([invoke('sync_status'), invoke('storage'), loadLeagues()]);
  const first = !dataParts.length;
  const [st, sto] = first ? await withSkeleton(() => (el.innerHTML = `<div class="cards">${skCard(9, 'wide')}</div>${skCards(3, 5)}`), task) : await task;
  const err = st.last_error;
  const rows = sto.tables.filter(([, n]) => n);
  const parts = [
    panel(t('lg.title'), leaguesHtml((l) => l.enabled), 'wide', t('lg.note')),
    panel(t('data.budget'), `<ul class="budget">${st.budgets.map(budgetRow).join('')}</ul>`, '', t('data.budgetSub')),
    `<div class="stack">
        ${panel(t('st.title'), kv([
          [t('st.activity'), esc(st.running && st.step ? syncText(st) : t(st.offline ? 'st.offline' : 'st.idle'))],
          [t('st.next'), st.next_run ? fmtTime.format(dateOf(st.next_run)) : '–'],
          [t('st.upcoming'), num(st.pending.upcoming, 0)], [t('st.season'), num(st.pending.season, 0)],
          [t('st.archive'), num(st.pending.archive, 0)], [t('st.closing'), num(st.pending.closing ?? 0, 0)],
        ]) + (err ? `<p class="note warn" tabindex="0" data-tip="${esc(`${err.source} ${err.key}: ${err.why}`)}">${ic('triangle-alert')}${esc(errorText(err))}</p>` : ''), 'num')}
        ${panel(t('mw.title'), `<input type="range" id="mw" aria-label="${esc(t('mw.title'))}" min="0" max="1" step="0.05" value="${sto.market_weight}" style="--p:${sto.market_weight * 100}%">
          <div class="ends"><span>${t('mw.model')}</span><b id="mwv">${pct(sto.market_weight, 0)}</b><span>${t('mw.market')}</span></div>`, '', t('mw.sub'))}
      </div>`,
    panel(t('storage.title'), (rows.length ? kv(rows.map(([tb, n]) => [t('tbl.' + tb), num(n, 0)])) : `<p>${t('storage.empty')}</p>`) + muted(esc(sto.path)), 'num', megabytes(sto.bytes),
      `<button class="btn sm" id="clearBtn" ${rows.some(([tb]) => tb !== 'predictions') ? '' : 'disabled'}>${ic('trash-2')}${t('clear.btn')}</button>`),
  ];
  if (first) {
    el.innerHTML = `<div class="cards">${parts.join('')}</div>`;
    fadeIn(el);
  } else {
    const { id, dataset } = document.activeElement ?? {};
    parts.forEach((h, i) => h !== dataParts[i] && (el.firstElementChild.children[i].outerHTML = h));
    const again = dataset?.k ? `[data-k="${dataset.k}"]` : id && `#${id}`;
    if (again && document.activeElement === document.body) el.querySelector(again)?.focus({ preventScroll: true });
  }
  dataParts = parts;
  $id('clearBtn').onclick = () => askClear(sto.bytes);
  $$('.switch', el).forEach((s) => (s.onchange = async () => {
    await invoke('set_leagues', { keys: $$('.switch:checked', el).map((x) => x.dataset.k) });
    await loadLeagues();
    loadFixtures(true);
    toast(t('toast.leagues'));
  }));
  const mw = $id('mw');
  mw.oninput = () => {
    $id('mwv').textContent = pct(Number(mw.value), 0);
    mw.style.setProperty('--p', `${mw.value * 100}%`);
  };
  mw.onchange = async () => {
    await invoke('set_market_weight', { weight: Number(mw.value) });
    mw.blur();
    loadFixtures();
    refreshAnalysis();
  };
}
$id('syncNow').onclick = async () => { await invoke('sync_now'); toast(t('toast.sync')); };

// ---------- Emptying the archive ----------
const clearDlg = $id('clearDlg');
let clearing = false;
function askClear(bytes) {
  $id('clearText').textContent = t('clear.text', megabytes(bytes));
  clearDlg.showModal();
  glassNow(clearDlg);
}
$id('clearNo').onclick = () => clearDlg.close();
// Once it has started there is no way back: Esc and a click outside do not close it.
clearDlg.addEventListener('cancel', (e) => clearing && e.preventDefault());
$id('clearYes').onclick = async () => {
  const yes = $id('clearYes');
  clearing = $id('clearNo').disabled = yes.disabled = true;
  yes.setAttribute('aria-busy', 'true');
  yes.innerHTML = ic('loader-circle') + t('clear.busy');
  let msg = t('toast.cleared');
  try {
    await invoke('clear_archive');
    // The open matches are gone: starts again from an empty list.
    state.fixtures = [];
    state.last = {};
    await loadLeagues();
    openMatch(null);
    renderList();
  } catch (e) {
    msg = errText(e);
  }
  clearing = $id('clearNo').disabled = yes.disabled = false;
  yes.removeAttribute('aria-busy');
  yes.textContent = t('clear.yes');
  clearDlg.close();
  toast(msg);
  loadData();
};

// ---------- First start ----------
// The suggested ones are already on. The choice lives here until the button is pressed.
let picked = null;
async function loadSetup() {
  const el = $id('setupBody');
  if (!state.leagues.length) await withSkeleton(() => (el.innerHTML = `<div class="leagues">${times(3, () => `<div>${skRows(7)}</div>`)}</div>`), loadLeagues());
  picked ??= new Set(state.leagues.filter((l) => l.suggested).map((l) => l.key));
  el.innerHTML = leaguesHtml((l) => picked.has(l.key));
  const count = () => {
    $id('setupCount').textContent = t('setup.count', picked.size, state.leagues.length);
    $id('setupStart').disabled = !picked.size;
  };
  $$('.switch', el).forEach((s) => (s.onchange = () => {
    picked[s.checked ? 'add' : 'delete'](s.dataset.k);
    count();
  }));
  count();
}
$id('setupStart').onclick = async () => {
  await invoke('set_leagues', { keys: [...picked] });
  await loadLeagues();
  document.body.classList.remove('setup');
  showSync(await invoke('sync_status'));
  showView('matches');
  // Only basketball or only football: starts from the chosen one.
  if (!activeLeagues().length) await setSport(state.sport === 'basket' ? 'football' : 'basket');
  else openMatch(null);
  loadFixtures(true);
};
$id('syncPill').onclick = () => showView('data');

// ---------- Synchronization ----------
function showSync(st) {
  state.sync = st;
  // A paused source is not an alarm: the others stand in for it. It reads in the tooltip and in Data.
  const mode = st.running ? 'busy' : st.offline ? 'err' : 'ok';
  const pill = $id('syncPill');
  if (pill.dataset.mode !== mode) {
    pill.dataset.mode = mode;
    $id('syncIcon').innerHTML = ic({ busy: 'loader-circle', err: 'triangle-alert', ok: 'circle-check' }[mode]);
  }
  const sum = (k) => num(st.budgets.reduce((s, b) => s + b[k], 0), 0);
  $id('syncText').textContent = !st.running ? t(st.offline ? 'st.offline' : 'sync.ok') : st.step ? syncText(st) : t('sync.start');
  pill.title = [st.running && st.step ? syncText(st) : '', t('sync.today', sum('used'), sum('limit')), ...st.budgets.filter((b) => b.paused).map((b) => `${SOURCE_NAME[b.source]}: ${pauseText(b)}`)].filter(Boolean).join('\n');
  // List and panel still empty: they say whether matches are on their way or the connection is missing.
  if (state.view === 'matches' && emptyShown && emptyShown !== emptyKey()) {
    renderEmpty();
    renderList();
  }
}

let refreshTimer;
listen('sync', (e) => {
  showSync(e.payload);
  // News can arrive several times a second: Data is read again every second and a half at most.
  if (state.view === 'data') {
    refreshTimer ??= setTimeout(() => {
      refreshTimer = null;
      if (state.view === 'data' && document.activeElement?.type !== 'range') loadData();
    }, 1500);
  }
});
listen('data-changed', async () => {
  if (state.view === 'setup') return;
  await loadLeagues();
  await loadFixtures();
  // First start: as soon as matches arrive the next one opens.
  if (state.selected == null && visibleFixtures().length) openMatch(visibleFixtures()[0].id);
  else refreshAnalysis();
});

// ---------- Start ----------
(async () => {
  $$('[data-ic]').forEach((el) => (el.outerHTML = ic(el.dataset.ic)));
  applyTexts();
  setRange(state.range);
  $$('.lg').forEach(glass);
  [$id('nav'), $id('btDays')].forEach(tabs);
  paintOrder();
  renderPicks();
  $id('syncText').textContent = t('sync.start');
  slipCount();
  requestAnimationFrame(() => document.body.classList.remove('preload'));
  const st = await invoke('sync_status');
  if (st.setup) {
    document.body.classList.add('setup');
    return showView('setup');
  }
  // If news arrived in the meantime, that one counts.
  if (!state.sync) showSync(st);
  await withSkeleton(() => {
    $id('fixtureList').innerHTML ||= skFixtures();
    skMatch();
  }, loadLeagues().then(() => loadFixtures()));
  // Starts from the next match, not from an empty screen.
  openMatch(visibleFixtures()[0]?.id ?? null);
})();
