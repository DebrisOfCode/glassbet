'use strict';
// Markets: labels, outcome cells, tables of every section and the pop-up for the odds.
//
// Every outcome is a cell: the probability above, the fair odds below. Cells sit in row × column tables (lines ×
// Under/Over, handicap × 1X2, players × kind of scorer…) built from the keys of the markets.

// ---------- Labels (from the key, so they can be translated) ----------
// Labels read on their own, outside the table (pop-up, slip): they name the team, not "home" or "1".
const sideName = (s) => state.analysis[s === 'h' ? 'home' : 'away'].name;
const signName = (x) => (x === '1' || x === '2' ? `${x}, ${sideName(x === '1' ? 'h' : 'a')}` : x);
const yesNo = (x) => t(x === 'y' ? 'w.yes' : 'w.no');
/// Both teams to score: on its own in the headings ("Yes" / "No" in some languages), in full in the labels.
const ggName = (g) => t(g === 'y' ? 'w.goal' : 'w.nogoal');
const ggLabel = (g) => t('lbl.gg.' + g);
/// Line in the format of the language: "2.5" → "2,5", with the sign for handicaps.
const line = (l, sign = false) => num(Number(l), l.includes('.') ? 1 : 0).replace(/^(?=\d)/, sign && Number(l) > 0 ? '+' : '');
const ouName = (l, o) => t(o === 'o' ? 'lbl.over' : 'lbl.under', line(l));
const ouCols = () => [t('w.under'), t('w.over')];
/// Even or odd: in football 0-0 counts as even, in basketball it cannot happen.
const evenOdd = (x) => t(x === 'odd' ? 'w.odd' : state.analysis.sport === 'basket' ? 'w.evenPts' : 'w.even');

function predLabel(p) {
  const [k, ...a] = p.split(':');
  switch (k) {
    case '1x2': case 'dc': case 'ml': return signName(a[0]);
    case 'tie': return yesNo(a[0]);
    case 'wm': return t('lbl.wm', sideName(a[0] === '1' ? 'h' : 'a'), a[1].replace('-', '–'));
    case 'ou': return ouName(a[0], a[1]);
    case 'gg': return ggLabel(a[0]);
    case 'hcp':
      // Basketball: each team with its own line. Football: three-way handicap, always on the home team.
      if (state.analysis.sport === 'basket') return a[1] === '1' ? `${sideName('h')} ${line(a[0], true)}` : `${sideName('a')} ${line(String(-a[0]), true)}`;
      return `${signName(a[1])} (${line(a[0], true)})`;
    case 'dnb': return t('lbl.dnb', signName(a[0]));
    case 'tou': return `${sideName(a[0])} ${ouName(a[1], a[2])}`;
    case 'sc': return t('lbl.scores', sideName(a[0]), yesNo(a[1]));
    case 'cs': return t('lbl.cs', sideName(a[0]));
    case 'mg': return a[0] === 'x' ? t('w.draw') : t('lbl.mg', sideName(a[0][0]), a[0].slice(1));
    case 're': return a[0] === 'other' ? t('lbl.re.other') : a[0];
    case 'rem': return a[0].split(',').join(', ');
    case 'sum': return a[0];
    case 'pd': return evenOdd(a[0]);
    case 'c1ou': case 'cdou': return `${a[0]} + ${ouName(a[1], a[2])}`;
    case 'c1gg': case 'cdgg': return `${a[0]} + ${ggLabel(a[1])}`;
    case 'cggou': return `${ggLabel(a[0])} + ${ouName(a[1], a[2])}`;
    default: return null;
  }
}

const playerOf = (id) => state.analysis.players.find((p) => String(p.id) === id);

function mkLabel(m) {
  const [prefix, rest = ''] = m.key.split('|');
  const pr = rest.split(':');
  let s = null;
  switch (prefix) {
    case 'ft': case 'et': case 'h1': case 'h2': case 'ot': case 'q1': case 'q2': case 'q3': case 'q4': s = predLabel(rest); break;
    case 'htft': s = rest; break;
    case 'bh': s = `${sideName(pr[0])}: ${yesNo(pr[1])}`; break;
    case 'wb': s = sideName(pr[0]); break;
    case 'h1tou': case 'h2tou': s = `${sideName(pr[0])} ${t('half.s' + prefix[1])} ${ouName(pr[1], pr[2])}`; break;
    case 'hsc': s = t('lbl.hsc', sideName(pr[1]), t('half.in' + pr[0])); break;
    case 'corners': case 'corners1h': case 'cards': case 'cardpts': s = ouName(pr[0], pr[1]); break;
    case 'cornersh': case 'cornersa': s = `${sideName(prefix.slice(-1))} ${ouName(pr[0], pr[1])}`; break;
    case 'corners1x2': s = signName(rest); break;
    case 'red': case 'pen': s = yesNo(rest); break;
    case 'firstteam': case 'lastteam': s = rest === 'none' ? t('w.none') : sideName(rest); break;
    case 'fgmin': s = rest === 'none' ? t('w.none') : MINUTES[rest]; break;
    case 'scorer': case 'firstscorer': case 'lastscorer': {
      const p = playerOf(rest);
      s = p ? `${p.name} (${p.team})` : null;
      break;
    }
    case 'brace': case 'hattrick': {
      const p = playerOf(rest);
      s = p ? t(prefix === 'brace' ? 'lbl.brace' : 'lbl.hattrick', p.name) : null;
      break;
    }
    case 'scorerwin': {
      const p = playerOf(rest);
      s = p ? t('lbl.scorerwin', p.name, p.team) : null;
      break;
    }
  }
  return s ?? m.key;
}

/// Quarter-hours of the first goal, the same in every language.
const MINUTES = ["1–15'", "16–30'", "31–45+'", "46–60'", "61–75'", "76–90+'"];

function groupTitle(g) {
  const bk = g.id.match(/^(h|q)(\d)-(bk-.*)$/);
  if (bk) return t('gp.' + bk[3]);
  const half = g.id.match(/^(h1|h2)-(.*)$/);
  return t('g.' + (half ? half[2] : g.id.replace(/^ft-/, '')));
}
/// Full title of a half or quarter, for the odds pop-up.
function groupFull(g) {
  const p = g.id.match(/^(h|q)(\d)-/);
  return groupTitle(g) + (p ? `, ${t((p[1] === 'h' ? 'half.' : 'quarter.') + p[2])}` : '');
}

/// Explanation of a group, for the few that need one.
function groupNote(g) {
  const k = 'note.' + (/bk-hcp/.test(g.id) ? 'bkhcp' : /-hcp$/.test(g.id) ? 'hcp' : g.id);
  return I18N.en[k] ? t(k) : '';
}

// ---------- Odds and value ----------
function findMarket(key) {
  for (const g of state.analysis.groups) for (const m of g.markets) if (m.key === key) return m;
  return null;
}
function userOdds(key) {
  return state.analysis.user_odds.find(([k]) => k === key)?.[1] ?? null;
}
const inSlip = (key) => state.slip.some((l) => l.match_id === state.analysis.match_id && l.key === key);
/// Expected value. Draw No Bet: on a draw the stake comes back (m.push).
const evOf = (m, o) => m.p * o + (m.push || 0) - 1;
const kellyOf = (ev, o) => Math.max(0, ev / (o - 1)) / 4;
/// Above 2% there is value, below zero there is none: in between nothing stands out.
const evClass = (ev) => (ev > 0.02 ? 'good' : ev < 0 ? 'bad' : 'even');
/// Odds typed by hand: both the comma and the point are fine.
function readOdds(s) {
  const v = parseFloat(s.replace(',', '.'));
  return v > 1 ? v : null;
}

// ---------- Cells ----------
/// Team an outcome belongs to: it decides the colour of the cell (h = home, a = away).
function toneOf(key) {
  if (/^fgmin|\|sum:/.test(key)) return '';
  const score = key.match(/\|rem?:(\d)-(\d)/);
  if (score) return score[1] > score[2] ? 'h' : score[1] < score[2] ? 'a' : '';
  const player = key.match(/^(?:scorer|firstscorer|lastscorer|brace|hattrick|scorerwin)\|(\d+)/);
  if (player) return playerOf(player[1])?.home ? 'h' : 'a';
  const final = key.match(/^htft\|.\/(.)$|\|c1(?:ou|gg):(.)/);
  if (final) return { 1: 'h', 2: 'a' }[final[1] ?? final[2]] ?? '';
  if (/\|(cd|cgg)/.test(key)) return '';
  if (/[|:]1$|[|:]h\b|:h\d|^cornersh|\|wm:1:/.test(key)) return 'h';
  if (/[|:]2$|[|:]a\b|:a\d|^cornersa|\|wm:2:/.test(key)) return 'a';
  return '';
}

function tileBody(m) {
  const u = userOdds(m.key);
  const ev = u ? evOf(m, u) : null;
  return `<b>${pct(m.p)}</b><span>${odd(m.fair)}</span>`
    + (u ? `<em class="${evClass(ev)}">${signed(ev)}</em><u>${odd(u)}</u>` : '')
    + (m.book ? `<small>${t('mk.market', odd(m.book))}</small>` : '');
}
const tileState = (m) => `${inSlip(m.key) ? ' in' : ''}${userOdds(m.key) ? ' has' : ''}`;
const tileName = (m) => `${mkLabel(m)}: ${pct(m.p)}, ${t('th.fair')} ${odd(m.fair)}`;

function tile(m, style = '') {
  if (!m) return '<span class="no"></span>';
  return `<button class="oc ${toneOf(m.key)}${tileState(m)}" data-k="${esc(m.key)}" style="--p:${(m.p * 100).toFixed(1)}%;${style}" aria-label="${esc(tileName(m))}">${tileBody(m)}</button>`;
}

/// Redraws the cells after a change in the odds or in the slip, without building the section again.
function paintTiles(only) {
  $$('#secBody .oc').forEach((el) => {
    if (only && el.dataset.k !== only) return;
    const m = findMarket(el.dataset.k);
    el.innerHTML = tileBody(m);
    el.classList.toggle('in', inSlip(m.key));
    el.classList.toggle('has', !!userOdds(m.key));
  });
}

// ---------- Tables ----------
/// cols: headings; rows: [{label, cells}], {html} or {sep: title}; heads: group headings [[text, columns, tone]];
/// corner: what the rows are, written above their labels.
function board({ cols, rows, heads, corner = '', cls = '' }) {
  const lab = rows.some((r) => r.label != null);
  const gap = lab ? '<span></span>' : '';
  let h = '';
  if (heads) h += gap + heads.map(([s, n, tone]) => `<span class="bg" style="grid-column:span ${n}" title="${esc(s)}">${tone ? dot(tone) : ''}${esc(s)}</span>`).join('');
  if (cols.some(Boolean)) h += (lab ? `<span class="bc">${esc(corner)}</span>` : '') + cols.map((c) => `<span class="bh">${c}</span>`).join('');
  for (const r of rows) {
    h += r.sep ? `<span class="bs">${esc(r.sep)}</span>`
      : (lab ? `<span class="bl">${r.label ?? ''}</span>` : '') + (r.html ?? r.cells.map((m) => tile(m)).join(''));
  }
  // With three or more columns cells are narrow: value and fair odds take turns (style.css).
  return `<div class="board ${lab ? 'lab' : ''} ${cols.length > 2 ? 'tight' : ''} ${cls}" style="--n:${cols.length}">${h}</div>`;
}

const dot = (tone) => `<i class="dot ${tone}"></i>`;
/// Name of a team with its colour, for the headings.
const teamHead = (tone) => `${dot(tone)}${esc(state.analysis[tone === 'h' ? 'home' : 'away'].name)}`;

/// Rows and columns from the keys: at(parts, key) → [row, column].
function pivot(markets, cols, at, label = (r) => r) {
  const rows = new Map();
  for (const m of markets) {
    const [r, c] = at(m.key.split('|')[1].split(':'), m.key);
    if (!rows.has(r)) rows.set(r, {});
    rows.get(r)[c] = m;
  }
  return [...rows].map(([r, by]) => ({ label: label(r), cells: cols.map((c) => by[c]) }));
}

const rowBoard = (g, name) => board({ cols: g.markets.map((m) => esc(name(m.key.split(/[|:]/).pop(), m))), rows: [{ cells: g.markets }] });
const same = (x) => x;
const ouBoard = (ms) => board({ cols: ouCols(), rows: pivot(ms, ['u', 'o'], (k) => [k.at(-2), k.at(-1)], (l) => line(l)), cls: 'ln' });
const hcpBoard = (g, sides, cols = sides) => board({ cols, rows: pivot(g.markets, sides, (k) => [k.at(-2), k.at(-1)], (l) => line(l, true)), cls: 'ln' });
const TEAM_OU = ['hu', 'ho', 'au', 'ao'];
const teamHeads = () => [[state.analysis.home.name, 2, 'h'], [state.analysis.away.name, 2, 'a']];

const blk = (title, body, note = '', cls = '') => `<div class="blk ${cls}">${title ? `<h4>${esc(title)}</h4>` : ''}${body}${note ? `<p class="note">${esc(note)}</p>` : ''}</div>`;
const card = (title, body, cls = '') => `<section class="panel card ${cls}"><h3>${esc(title)}</h3>${body}</section>`;
const blocks = (...b) => `<div class="blks">${b.filter(Boolean).join('')}</div>`;
/// Block or panel of a group: nothing if this match does not have the group. The note on handicaps covers the whole
/// section and sits at the top (sectionHtml).
const isHcp = (g) => /hcp/.test(g.id);
const gb = (g, make, cls) => (g ? blk(groupTitle(g), make(g), isHcp(g) ? '' : groupNote(g), cls) : '');
const gc = (g, make, cls) => (g ? card(groupTitle(g), make(g), cls) : '');
const list = (...g) => g.filter(Boolean).flatMap((x) => x.markets);

/// Correct scores: home goals down, away goals across. The colour says who wins, its strength how likely it is.
function scoreMatrix(g) {
  const at = {};
  let n = 0, top = 0;
  for (const m of g.markets) {
    const s = m.key.split(':')[1];
    at[s] = m;
    if (s !== 'other') {
      n = Math.max(n, Number(s[0]) + 1);
      top = Math.max(top, m.p);
    }
  }
  const { home, away } = state.analysis;
  const goals = [...Array(n).keys()];
  const tint = (m) => `--i:${((m?.p ?? 0) / top).toFixed(3)}`;
  return `<div class="mx" style="--n:${n}">
      <span class="mx-a">${dot('a')}${esc(away.name)}</span><span class="mx-h"><span>${dot('h')}${esc(home.name)}</span></span>
      <span class="mx-0"></span>${goals.map((x) => `<span class="bh">${x}</span>`).join('')}
      ${goals.map((y) => `<span class="bl">${y}</span>` + goals.map((x) => tile(at[`${y}-${x}`], tint(at[`${y}-${x}`]))).join('')).join('')}
      ${at.other ? `<span class="mx-o">${esc(t('lbl.re.other'))}</span>${tile(at.other, tint(at.other))}` : ''}
    </div>`;
}

/// One half of a football match: all of its markets in one panel.
function halfCard(g, h) {
  const id = (x) => g(`h${h}-${x}`);
  return card(t('half.' + h), blocks(
    gb(id('1x2'), (x) => rowBoard(x, same)), gb(id('dc'), (x) => rowBoard(x, same)),
    gb(id('dnb'), (x) => rowBoard(x, same)), gb(id('gg'), (x) => rowBoard(x, ggName)),
    gb(id('ou'), (x) => ouBoard(x.markets)), gb(id('hcp'), (x) => hcpBoard(x, ['1', 'X', '2'])),
  ), 'half');
}
/// A half or a quarter in basketball.
function periodCard(g, p, title) {
  const id = (x) => g(`${p}-bk-${x}`);
  return card(title, blocks(
    gb(id('1x2'), (x) => rowBoard(x, same), 'full'),
    gb(id('hcp'), (x) => hcpBoard(x, ['1', '2'])), gb(id('ou'), (x) => ouBoard(x.markets)),
  ), 'half');
}

const LAYOUT = {
  football: {
    1: (g) => [
      card(t('c.result'), blocks(
        gb(g('ft-1x2'), (x) => rowBoard(x, same)), gb(g('ft-dc'), (x) => rowBoard(x, same)),
        gb(g('ft-dnb'), (x) => rowBoard(x, same)), gb(g('ft-gg'), (x) => rowBoard(x, ggName)),
      )),
      gc(g('ft-ou'), (x) => ouBoard(x.markets)),
      gc(g('ft-hcp'), (x) => hcpBoard(x, ['1', 'X', '2'])),
    ],
    2: (g) => [halfCard(g, 1), halfCard(g, 2)],
    3: (g) => {
      const sides = [...ouCols(), ...ouCols()];
      const tou = list(g('ft-tou-h'), g('ft-tou-a'));
      const half = g('team-half-ou');
      const scores = list(g('ft-sc'), g('both-halves'), g('team-half-sc'));
      const wins = list(g('ft-cs'), g('win-both'));
      const mg = g('ft-mg');
      const yn = [t('w.yes'), t('w.no'), t('w.yes'), t('w.no')];
      const where = { sc: t('row.match'), bh: t('row.both'), hsc1: cap(t('half.in1')), hsc2: cap(t('half.in2')) };
      return [
        tou.length && card(t('c.tou'), board({ cols: sides, heads: teamHeads(), rows: pivot(tou, TEAM_OU, (k) => [k.at(-2), k.at(-3) + k.at(-1)], (l) => line(l)), cls: 'ln' }), 'w2'),
        scores.length && card(t('c.scores'), board({ cols: yn, heads: teamHeads(), rows: pivot(scores, ['hy', 'hn', 'ay', 'an'],
          (k, key) => (key.startsWith('hsc') ? ['hsc' + k[0], k[1] + 'y'] : [key.startsWith('bh') ? 'bh' : 'sc', k.at(-2) + k.at(-1)]), (r) => where[r]) }), 'w2'),
        half && card(groupTitle(half), board({ cols: sides, heads: teamHeads(), rows: pivot(half.markets, TEAM_OU,
          (k, key) => [key[1] + k.at(-2), k.at(-3) + k.at(-1)], (r) => `<small>${t('half.s' + r[0])}</small> ${line(r.slice(1))}`), cls: 'ln' }), 'w2'),
        (wins.length || mg) && card(t('c.wins'), board({ cols: [teamHead('h'), teamHead('a')], rows: [
          ...pivot(wins, ['h', 'a'], (k, key) => [key.split(/[|:]/)[1] === 'cs' ? 'cs' : 'wb', k.at(-1)], (r) => t('row.' + r)),
          ...(mg ? [{ sep: groupTitle(mg) }, ...pivot(mg.markets.filter((m) => !m.key.endsWith(':x')), ['h', 'a'], (k) => [k[1].slice(1), k[1][0]], (r) => t('lbl.goals', r)),
            ...mg.markets.filter((m) => m.key.endsWith(':x')).map((m) => ({ label: t('w.draw'), html: tile(m, 'grid-column: span 2') }))] : []),
        ] }), 'w2'),
      ];
    },
    4: (g) => {
      const ou3 = ['1.5', '2.5', '3.5'].flatMap((l) => [l + 'u', l + 'o']);
      const combo = (id, row) => pivot(list(...id.map((i) => g(i))), [...ou3, 'ggy', 'ggn'], (k) => [k[1], k.length > 3 ? k[2] + k[3] : 'gg' + k[2]], row);
      const c1 = combo(['ft-c1ou', 'ft-c1gg'], same), cd = combo(['ft-cd'], same), cg = combo(['ft-cggou'], ggName);
      const rem = g('ft-rem');
      const ht = g('htft');
      // Groups of scores: home wins, draws, away wins, one column each.
      const groups = ['h', '', 'a'].map((tone) => rem?.markets.filter((m) => toneOf(m.key) === tone) ?? []);
      const remRows = [...Array(Math.max(...groups.map((x) => x.length))).keys()].map((i) => groups.map((x) => x[i]))
        .flatMap((ms) => [{ html: ms.map((m) => `<span class="bh">${m ? esc(mkLabel(m)) : ''}</span>`).join('') }, { cells: ms }]);
      return [
        gc(g('ft-re'), scoreMatrix, 'w2'),
        blocks0(
          ht && card(groupTitle(ht), board({ cols: ['1', 'X', '2'], heads: [[t('row.ft'), 3]], corner: t('half.1'), rows: pivot(ht.markets, ['1', 'X', '2'], (k) => k[0].split('/')) })),
          rem && card(groupTitle(rem), board({ cols: ['', '', ''], rows: remRows, cls: 'narrow' })),
        ),
        (c1.length || cd.length || cg.length) && card(t('c.combo'), board({
          cols: [...ouCols(), ...ouCols(), ...ouCols(), ggName('y'), ggName('n')],
          heads: [...['1.5', '2.5', '3.5'].map((l) => [line(l), 2]), [t('g.gg'), 2]],
          rows: [{ sep: '1X2' }, ...c1, { sep: t('g.dc') }, ...cd, { sep: t('g.gg') }, ...cg],
          cls: 'gaps',
        }), 'wide'),
        ...['1', '2'].map((h) => g(`h${h}-re`) && card(`${t('g.re')}, ${t('half.' + h)}`, scoreMatrix(g(`h${h}-re`)))),
      ];
    },
    5: (g) => {
      const goals = ['first-team', 'last-team'].map((i) => g(i));
      const corners = [g('corners-team')?.markets.filter((m) => m.key.startsWith('cornersh')), g('corners-team')?.markets.filter((m) => m.key.startsWith('cornersa'))];
      return [
        card(t('c.goals'), blocks(
          gb(g('ft-sum'), (x) => rowBoard(x, same), 'big'),
          gb(g('first-goal-min'), (x) => rowBoard(x, (k) => (k === 'none' ? t('w.never') : MINUTES[k])), 'big'),
          list(...goals).length && blk(t('row.team'), board({ cols: [teamHead('h'), esc(t('w.none')), teamHead('a')], rows: pivot(list(...goals), ['h', 'none', 'a'], (k, key) => [key.startsWith('first') ? 'first' : 'last', k[0]], (r) => t('row.' + r)) }), '', 'big'),
          gb(g('ft-pd'), (x) => rowBoard(x, evenOdd), 'big'),
        ), 'wide'),
        card(t('c.corners'), blocks(
          gb(g('corners-1x2'), (x) => rowBoard(x, same), 'full'),
          gb(g('corners-ou'), (x) => ouBoard(x.markets)), gb(g('corners-1h'), (x) => ouBoard(x.markets)),
        )),
        corners[0]?.length && card(t('g.corners-team'), blocks(...corners.map((ms, i) => `<div class="blk"><h4>${teamHead('ha'[i])}</h4>${ouBoard(ms)}</div>`))),
        card(t('c.cards'), blocks(
          gb(g('cards-ou'), (x) => ouBoard(x.markets)), gb(g('cards-pts'), (x) => ouBoard(x.markets)),
          gb(g('red'), (x) => rowBoard(x, yesNo), 'yn'), gb(g('penalty'), (x) => rowBoard(x, yesNo), 'yn'),
        )),
      ];
    },
    6: (g) => {
      const kinds = ['scorer', 'firstscorer', 'lastscorer', 'brace', 'hattrick', 'scorerwin'];
      const all = list(...['scorer', 'first-scorer', 'last-scorer', 'multi', 'scorer-win'].map((i) => g(i)));
      if (!all.length) return [];
      const rows = pivot(all, kinds, (k, key) => [k[0], key.split('|')[0]], (id) => {
        const p = playerOf(id);
        return p ? `${dot(p.home ? 'h' : 'a')}${esc(p.name)}` : esc(id);
      });
      return [card(t('c.scorers'), `<p class="note key"><span>${teamHead('h')}</span><span>${teamHead('a')}</span></p>` + board({ cols: kinds.map((k) => t('sc.' + k)), rows, cls: 'names' }), 'wide')];
    },
    7: (g) => {
      const et = g('et'), ko = g('knockout');
      return [
        et && card(groupTitle(et), blocks(
          blk('1X2', board({ cols: ['1', 'X', '2'], rows: [{ cells: et.markets.filter((m) => m.key.includes('1x2')) }] })),
          blk(t('g.ou'), ouBoard(et.markets.filter((m) => m.key.includes('|ou:')))),
        ) + `<p class="note">${esc(groupNote(et))}</p>`),
        ko && card(groupTitle(ko), `<p class="note">${esc(groupNote(ko))}</p><button class="btn go" data-go="outrights">${esc(t('out.open'))}${ic('arrow-right')}</button>`),
      ];
    },
  },
  basket: {
    1: (g) => [
      card(t('c.winner'), blocks(
        gb(g('bk-ml'), (x) => rowBoard(x, same)), gb(g('bk-1x2'), (x) => rowBoard(x, same)),
        gb(g('bk-dc'), (x) => rowBoard(x, same)), gb(g('bk-ot'), (x) => rowBoard(x, yesNo)),
      )),
      gc(g('bk-wm'), (x) => board({ cols: [teamHead('h'), teamHead('a')], rows: pivot(x.markets, ['1', '2'], (k) => [k[2], k[1]], (r) => r.replace('-', '–')) })),
    ],
    2: (g) => ['bk-hcp', 'bk-hcp-ft'].map((i) => gc(g(i), (x) => hcpBoard(x, ['1', '2'], [teamHead('h'), teamHead('a')]))),
    3: (g) => [
      gc(g('bk-ou'), (x) => ouBoard(x.markets)),
      card(t('c.teamPts'), blocks(...['h', 'a'].map((s) => {
        const x = g(s === 'h' ? 'bk-touh' : 'bk-toua');
        return x && `<div class="blk"><h4>${teamHead(s)}</h4>${ouBoard(x.markets)}</div>`;
      }), gb(g('bk-pd'), (x) => rowBoard(x, evenOdd)))),
    ],
    4: (g) => ['1', '2'].map((h) => periodCard(g, 'h' + h, t('half.' + h))),
    5: (g) => ['1', '2', '3', '4'].map((q) => periodCard(g, 'q' + q, t('quarter.' + q))),
  },
};
/// Panels one below the other in the same column.
const blocks0 = (...c) => `<div class="stack">${c.filter(Boolean).join('')}</div>`;

function sectionHtml(a, s) {
  const groups = new Map(a.groups.filter((g) => g.section === s).map((g) => [g.id, g]));
  if (!groups.size) return `<p class="panel none">${t('sec.none')}</p>`;
  const used = new Set();
  const get = (id) => {
    used.add(id);
    return groups.get(id);
  };
  const cards = LAYOUT[a.sport === 'basket' ? 'basket' : 'football'][s](get);
  // A new market of the engine, not laid out here yet, shows anyway: as a list.
  const rest = [...groups.values()].filter((g) => !used.has(g.id))
    .map((g) => card(groupTitle(g), board({ cols: [''], rows: g.markets.map((m) => ({ label: esc(mkLabel(m)), cells: [m] })) })));
  const tips = [t('mk.legend'), t('mk.basis'), ...new Set([...groups.values()].filter(isHcp).map(groupNote))];
  return `<div class="legend">${tips.map((x) => `<p>${esc(x)}</p>`).join('')}</div><div class="cards">${[...cards, ...rest].filter(Boolean).join('')}</div>`;
}

// ---------- Odds pop-up ----------
// It opens on the cell. Enter adds to the slip, Tab moves to the next outcome: many odds can be typed in a row without
// touching the mouse.
const pop = { el: null, m: null };
const popEl = $id('pop');

function popStats(o) {
  const m = pop.m;
  const ev = o ? evOf(m, o) : null;
  return `<dt>${t('th.prob')}</dt><dd>${pct(m.p)}</dd>
    <dt>${t('th.fair')}</dt><dd>${odd(m.fair)}</dd>
    ${m.book ? `<dt>${t('pop.book')}</dt><dd><small>${pct(m.book_p)}</small>${odd(m.book)}</dd>` : ''}
    <dt>${t('slip.ev')}</dt><dd>${ev == null ? '–' : `<em class="${evClass(ev)}">${signed(ev)}</em>`}</dd>
    <dt>${t('pop.kelly')}</dt><dd>${ev == null ? '–' : pct(kellyOf(ev, o))}</dd>`;
}

function openPop(el) {
  const m = findMarket(el.dataset.k);
  if (!m) return;
  const g = state.analysis.groups.find((x) => x.markets.includes(m));
  pop.el?.classList.remove('open');
  const moved = !!pop.el;
  pop.el = el;
  pop.m = m;
  el.classList.add('open');
  el.scrollIntoView({ block: 'nearest' });
  const u = userOdds(m.key);
  popEl.innerHTML = `<h4>${esc(mkLabel(m))}</h4><p>${esc(groupFull(g))}</p>
    <label class="in-odds"><span>${t('mk.oddsTitle')}</span><input inputmode="decimal" autocomplete="off" placeholder="${odd(m.book ?? m.fair)}" value="${oddField(u)}"></label>
    <dl>${popStats(u)}</dl>
    <button class="btn main">${popAction()}</button>
    <p class="keys"><kbd>${t('key.enter')}</kbd>${t('pop.enter')}<kbd>Tab</kbd>${t('pop.tab')}</p>`;
  popEl.setAttribute('aria-label', mkLabel(m));
  popEl.hidden = false;
  glassNow(popEl);
  placePop();
  if (!moved && !lessMotion.matches) {
    popEl.animate([{ opacity: 0, transform: `translateY(${pop.up ? 6 : -6}px) scale(.98)` }, { opacity: 1, transform: 'none' }], { duration: 180, easing: EASE });
  }
  const input = $('input', popEl);
  input.focus({ preventScroll: true });
  input.select();
  input.oninput = () => {
    const o = readOdds(input.value);
    $('dl', popEl).innerHTML = popStats(o);
    setOdds(m, o);
  };
  $('.main', popEl).onclick = () => {
    toggleLeg(m);
    closePop(true);
  };
}
const popAction = () => (inSlip(pop.m.key) ? t('pop.remove') : `${ic('plus')}${t('mk.add')}`);

function placePop() {
  const r = pop.el.getBoundingClientRect();
  const w = popEl.offsetWidth, h = popEl.offsetHeight;
  const top = 60, gap = 8;
  if (r.bottom < top || r.top > innerHeight) return closePop();
  // Stays inside the contents: it does not cover the list of matches.
  const left = $id('detail').getBoundingClientRect().left + gap;
  const x = Math.max(left, Math.min(innerWidth - w - gap, r.left + r.width / 2 - w / 2));
  pop.up = r.bottom + gap + h > innerHeight - gap && r.top - gap - h > top;
  const y = pop.up ? r.top - gap - h : Math.min(r.bottom + gap, innerHeight - gap - h);
  popEl.style.translate = `${Math.round(x)}px ${Math.round(y)}px`;
}

function closePop(focus = false) {
  if (!pop.el) return;
  pop.el.classList.remove('open');
  if (focus) pop.el.focus({ preventScroll: true });
  pop.el = pop.m = null;
  popEl.hidden = true;
  // Data arrived while typing: the analysis is updated now, after the odds have been saved.
  flushOdds().then(() => {
    if (state.stale && !pop.el) refreshAnalysis();
  });
}

popEl.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    e.stopPropagation();
    closePop(true);
  } else if (e.key === 'Enter') {
    e.preventDefault();
    if (!inSlip(pop.m.key)) toggleLeg(pop.m);
    closePop(true);
  } else if (e.key === 'Tab') {
    e.preventDefault();
    const all = $$('#secBody .oc');
    const next = all[all.indexOf(pop.el) + (e.shiftKey ? -1 : 1)];
    if (next) openPop(next);
    else closePop(true);
  }
});
document.addEventListener('pointerdown', (e) => {
  if (pop.el && !popEl.contains(e.target) && !e.target.closest?.('.oc')) closePop();
});
$id('secBody').addEventListener('click', (e) => {
  const el = e.target.closest('.oc');
  if (el) el === pop.el ? closePop(true) : openPop(el);
  const go = e.target.closest('[data-go]');
  if (go) showView(go.dataset.go);
});
let popFrame;
const followPop = () => {
  cancelAnimationFrame(popFrame);
  popFrame = requestAnimationFrame(() => pop.el && placePop());
};
$id('detail').addEventListener('scroll', followPop, { passive: true });
addEventListener('resize', followPop);

// The cell changes while typing; saving starts when typing stops.
const saving = new Map();
function setOdds(m, odds) {
  const a = state.analysis;
  a.user_odds = a.user_odds.filter(([k]) => k !== m.key);
  if (odds) a.user_odds.push([m.key, odds]);
  paintTiles(m.key);
  const id = `${a.match_id} ${m.key}`;
  clearTimeout(saving.get(id)?.timer);
  const run = async () => {
    saving.delete(id);
    const leg = state.slip.find((l) => l.match_id === a.match_id && l.key === m.key);
    if (leg && odds) {
      leg.odds = odds;
      saveSlip();
    }
    try {
      await invoke('set_odds', { id: a.match_id, market: m.key, odds });
    } catch (e) {
      toast(errText(e));
    }
  };
  saving.set(id, { run, timer: setTimeout(run, 350) });
}
function flushOdds() {
  const all = [...saving.values()];
  all.forEach((s) => clearTimeout(s.timer));
  return Promise.all(all.map((s) => s.run()));
}
