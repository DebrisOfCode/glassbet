'use strict';
// Outrights: the table as it stands next to the forecast for the end of the season.
//
// Every row starts from what the team already has (points or wins) and adds what the simulations expect from the matches
// left. The leader is not always the favourite: the text above the table says why.

/// What changes between the two sports. `lucky`: from how many points (wins) above what the play deserved a lead looks
/// like good fortune. `even`: two teams expected to do the same, per match. `bets`: [heading, field] of every
/// probability.
const SEASON = {
  football: {
    key: '', lucky: 3, even: 0.05,
    now: (x) => x.points, played: (x) => x.played, worth: (x) => x.xg_points, end: (x) => x.exp_points, win: (x) => x.p_title,
    pace: (v) => num(v),
    cols: () => [[t('th.pts'), (x) => x.points], [t('th.played'), (x) => x.played], [t('th.gd'), (x) => pts(x.goal_diff, 0)]],
    expected: () => t('th.expPts'),
    bets: (o) => [[t('th.title'), 'p_title'], [t('th.top4'), 'p_top4'], [t('th.top6'), 'p_top6'], ...(o.relegation_spots ? [[t('th.releg'), 'p_relegation']] : [])],
    cuts: (o, n) => (o.relegation_spots ? [n - o.relegation_spots] : []),
    facts: (o) => [
      o.remaining && t('out.sub', num(o.sims, 0), num(o.remaining, 0)),
      o.relegation_spots && t(o.relegation_spots > 1 ? 'out.down' : 'out.down.1', o.relegation_spots),
      o.relegation_play_off && t('out.playOff'),
      o.knockout && t('out.knockout', o.knockout),
    ],
  },
  basket: {
    key: 'bk.', lucky: 2, even: 0.015,
    now: (x) => x.wins, played: (x) => x.wins + x.losses, worth: (x) => x.worth, end: (x) => x.exp_wins, win: (x) => x.p_first,
    pace: (v) => pct(v, 0),
    cols: () => [[t('th.w'), (x) => x.wins], [t('th.l'), (x) => x.losses]],
    expected: () => t('th.expW'),
    // With one table only, first place and best record are the same bet.
    bets: (o) => [[t('th.first'), 'p_first'], ...(o.teams.some((x) => x.group) ? [[t('th.best'), 'p_best']] : []), [t('th.topN', o.spots), 'p_top'], ...(o.playin > o.spots ? [[t('th.playin'), 'p_playin']] : [])],
    cuts: (o) => [o.spots, o.playin].filter(Boolean),
    facts: (o) => [o.remaining && t('out.bk.sub', num(o.sims, 0), num(o.remaining, 0)), t('out.top', o.spots)],
  },
};

let outReq = 0;
async function loadOutrights() {
  const el = $id('outBody');
  if (!state.leagues.length) await loadLeagues();
  if (!state.outLeague) { el.innerHTML = `<p class="panel none">${t('out.none')}</p>`; return; }
  const req = ++outReq;
  try {
    const o = await withSkeleton(() => (el.innerHTML = `<div class="cards">${skCard(18, 'wide')}</div>`), invoke('outrights', { league: state.outLeague }), () => req === outReq);
    if (req !== outReq) return;
    el.innerHTML = o.teams.length ? `<div class="cards">${outlookHtml(o)}</div>` : `<p class="panel none">${t('out.wait')}</p>`;
    paintOrder();
    sortRows();
    fadeIn(el);
  } catch (e) {
    if (req === outReq) failed(el, e, loadOutrights);
  }
}

/// One panel per table: the whole league, or a conference.
function outlookHtml(o) {
  const v = SEASON[o.sport === 'basket' ? 'basket' : 'football'];
  const groups = [...new Set(o.teams.map((x) => x.group ?? ''))];
  return groups.map((g, i) => {
    const teams = o.teams.filter((x) => (x.group ?? '') === g);
    return panel(`${o.league} ${o.season}${g ? `, ${g}` : ''}`, whyHtml(o, teams, v) + seasonTable(o, teams, v), 'wide', i ? '' : v.facts(o).filter(Boolean).join(MID));
  }).join('') + (o.scorers ? scorersHtml(o.scorers) : '');
}

// ---------- Leader and favourite ----------
const likeliest = (teams, v) => teams.reduce((a, b) => (v.win(b) > v.win(a) ? b : a));

/// Who leads and who is the favourite, side by side with the reason in words. When they are the same team, the comparison
/// is with the closest rival.
function whyHtml(o, teams, v) {
  const box = (title, text, table = '') => `<div class="why"><div><h2>${esc(title)}</h2><p>${esc(text)}</p></div>${table}</div>`;
  const say = (k, ...args) => t(`why.${v.key}${k}`, ...args);
  const first = teams[0], best = likeliest(teams, v);
  if (!teams.some(v.played)) return box(t('why.fresh', best.name), t('why.freshNote'));
  if (!teams.some((x) => x.left)) return box(t('why.over', first.name), t('why.overNote'));

  const split = best !== first;
  const rival = split ? best : likeliest(teams.slice(1), v);
  const gap = v.now(first) - v.now(rival);
  const luck = (x) => v.now(x) - (v.worth(x) ?? v.now(x));
  const pace = (first.rate ?? 0) - (rival.rate ?? 0);
  const reason = () => {
    if (!split) return Math.abs(pace) < v.even ? t('why.even') : pace > 0 ? t('why.ahead', first.name) : t('why.holds', first.name, rival.name);
    if (pace >= 0) return t('why.hand', rival.name);
    if (luck(first) > Math.max(0, luck(rival)) + v.lucky) return say('luck', first.name, num(v.worth(first), 0), v.now(first), rival.name);
    return t('why.strong', rival.name);
  };
  // In basketball the leader can have fewer wins, with fewer games played.
  const lead = gap >= 0 ? say(gap > 1 ? 'gap' : `gap.${gap}`, first.name, gap, rival.name) : '';

  const both = [first, rival];
  const cols = [
    [say('now'), v.now, (n) => n],
    [say('pace'), (x) => v.now(x) / Math.max(1, v.played(x)), v.pace],
    both.every((x) => v.worth(x) != null) && [say('worth'), v.worth, (n) => num(n, 0)],
    [say('rate'), (x) => x.rate ?? 0, v.pace],
    [t('out.end'), v.end, (n, x) => `${num(n, 0)}<small>${x.low}–${x.high}</small>`],
    [v.bets(o)[0][0], v.win, pctMin],
  ].filter(Boolean);
  // The better of the two in every column stands out: at a glance, where the leader is ahead and where it is not.
  const cell = (x, other) => ([, f, show]) => (f(x) >= f(other) ? `<b>${show(f(x), x)}</b>` : show(f(x), x));
  return box(t(split ? 'why.split' : 'why.same', first.name, rival.name), `${lead} ${reason()}`,
    table(['', ...cols.map(([h]) => esc(h))], both.map((x, i) => [esc(x.name), ...cols.map(cell(x, both[1 - i]))]), 'pair'));
}

// ---------- Table and forecast ----------
/// Probability, written and drawn, with its fair odds. No odds where the outcome is almost certain or almost impossible.
const chance = (p) => (p < 0.001 ? `<span class="heat nil">${p > 0 ? pctMin(p) : '–'}</span>`
  : `<span class="heat" style="--p:${(p * 100).toFixed(1)}%"><b>${pct(p)}</b><small>${p >= 0.005 && p < 0.995 ? odd(1 / p) : ''}</small></span>`);

/// One bar from zero: what there is now, what is expected on top of it and, as a line, where it ends 8 times out of 10.
function runBar(max, now, end, { low, high, tip } = {}) {
  const x = (n) => `${((n / max) * 100).toFixed(1)}%`;
  return `<span class="run" style="--now:${x(now)};--end:${x(end)};--low:${x(low ?? 0)};--high:${x(high ?? 0)}"${tip ? ` role="img" data-tip="${esc(tip)}" aria-label="${esc(tip)}"` : ''}><i></i><i></i>${high > low ? '<u></u>' : ''}</span>`;
}
const marks = (range) => `<span class="marks"><span><i></i>${t('out.key.now')}</span><span><i class="end"></i>${t('out.key.end')}</span>${range ? `<span><u></u>${t('out.key.range')}</span>` : ''}</span>`;
/// Headings: probabilities (`b`) start where the numbers do, inside the cell.
const heads = (list, cls = '') => list.map(([h], i) => `<th class="${cls}${i ? '' : ' g'}">${h}</th>`).join('');

function seasonTable(o, teams, v) {
  const max = Math.max(1, ...teams.map((x) => x.high));
  const fresh = !teams.some(v.played), over = !teams.some((x) => x.left);
  const cols = v.cols(), bets = over ? [] : v.bets(o);
  const tip = (x) => {
    const say = (k, ...args) => t(`out.${v.key}tip.${k}`, ...args);
    return [
      v.played(x) && say('now', v.now(x), v.played(x), v.pace(v.now(x) / v.played(x))),
      v.played(x) && v.worth(x) != null && say('worth', num(v.worth(x), 0)),
      x.left && say('left', v.pace(x.rate), x.left),
      x.left && say('end', x.low, x.high),
      x.left && t('out.tip.pos', num(x.avg_position, 1)),
    ].filter(Boolean).join('\n');
  };
  const row = (x) => `<tr data-now="${x.position}" data-end="${x.avg_position}">
      <td class="pos">${fresh ? '–' : x.position}</td><td class="l">${named(x.name, x.deducted ? t('out.deducted', pts(-x.deducted, 0)) : '')}</td>
      ${cols.map(([, f]) => `<td>${f(x)}</td>`).join('')}
      <td>${runBar(max, v.now(x), v.end(x), { low: x.low, high: x.high, tip: tip(x) })}</td>${over ? '' : `<td>${num(v.end(x), 0)}</td>`}
      ${bets.map(([, k], i) => `<td${i ? '' : ' class="g"'}>${chance(x[k])}</td>`).join('')}
    </tr>`;
  const groups = `<tr class="over"><th colspan="${cols.length + 2}">${t('out.now')}</th><th colspan="2">${t('out.end')}</th><th class="b g" colspan="${bets.length}">${t('out.odds')}</th></tr>`;
  return `<div class="tw"><table class="t season" data-still="${fresh ? 'end' : over ? 'now' : ''}">
      <thead>
        ${over ? '' : groups}
        <tr><th aria-label="${t('th.pos')}">#</th><th class="l">${t('th.team')}</th>${cols.map(([h]) => `<th>${h}</th>`).join('')}
          ${over ? '<th></th>' : `<th>${marks(true)}</th><th>${v.expected()}</th>${heads(bets, 'b')}`}</tr>
      </thead>
      <tbody data-cuts="${v.cuts(o, teams.length).join(' ')}">${teams.map(row).join('')}</tbody>
    </table></div>`;
}

function scorersHtml(list) {
  if (!list.length) return panel(t('out.scorers'), muted(t('out.noScorers')), 'wide');
  const max = Math.max(1, ...list.map((s) => s.exp_goals));
  const row = (s) => `<tr><td>${named(s.name, s.team)}</td><td>${s.goals}</td><td>${runBar(max, s.goals, s.exp_goals)}</td><td>${num(s.exp_goals, 1)}</td><td class="g">${chance(s.p_top)}</td></tr>`;
  return panel(t('out.scorers'), `<div class="tw"><table class="t season">
      <thead><tr><th>${t('th.player')}</th><th>${t('th.goals')}</th><th>${marks(false)}</th><th>${t('th.expected')}</th>${heads([[t('out.odds')]], 'b')}</tr></thead>
      <tbody>${list.map(row).join('')}</tbody>
    </table></div>`, 'wide', t('out.scorersSub'));
}

// ---------- Order ----------
$$('#outOrder button').forEach((b) => (b.onclick = () => {
  if (state.outOrder === b.dataset.order) return;
  state.outOrder = b.dataset.order;
  store.set('outOrder', state.outOrder);
  paintOrder();
  sortRows(true);
}));
/// Before the first match and after the last one the two orders are the same: nothing to choose.
function paintOrder() {
  const nav = $id('outOrder');
  $$('button', nav).forEach((b) => b.classList.toggle('on', b.dataset.order === state.outOrder));
  nav.hidden = !$('#outBody .season[data-still=""]');
  tabs(nav);
}
/// Rows in the order of the table or of the forecast. They slide to their new place: the jump is the gap between the two.
function sortRows(animate = false) {
  $$('#outBody tbody[data-cuts]').forEach((body) => {
    const by = body.parentElement.dataset.still || state.outOrder;
    const rows = [...body.rows];
    const from = new Map(rows.map((r) => [r, r.offsetTop]));
    body.append(...rows.sort((a, b) => a.dataset[by] - b.dataset[by]));
    const cuts = body.dataset.cuts.split(' ');
    rows.forEach((r, i) => {
      r.classList.toggle('cut', cuts.includes(String(i)));
      const jump = from.get(r) - r.offsetTop;
      if (animate && jump && !lessMotion.matches) r.animate([{ transform: `translateY(${jump}px)` }, { transform: 'none' }], { duration: 420, easing: EASE });
    });
  });
}
