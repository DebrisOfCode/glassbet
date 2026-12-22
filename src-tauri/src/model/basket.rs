//! Basketball: offensive and defensive ratings in points (least squares, recent games count more), Elo with the margin of
//! victory, joint distribution of the two scores (discrete bivariate normal: both teams share the pace of the game),
//! overtime, halves and quarters, market odds and context (rest, injuries). As in football every bet is a condition on the
//! score: the same matrix gives the chance of one outcome and of several of the same game together.

use super::analysis::{fair, Adjust};
use super::bets::{attach, bet, Group, Market};
use super::Quick;
use crate::leagues::League;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Half-life of the weight of past games (days): whole season and recent form.
pub const HALF_LIFE: f64 = 110.0;
pub const HALF_LIFE_RECENT: f64 = 25.0;
/// Weight of the recent form in the model.
const RECENT: f64 = 0.25;
/// Elo points for one point of margin (FiveThirtyEight's scale).
const ELO_PER_POINT: f64 = 28.0;
/// How far Elo moves the final margin towards its own.
const ELO_WEIGHT: f64 = 0.15;

#[derive(Clone)]
pub struct Game {
    pub id: i64,
    pub t: i64,
    pub h: i64,
    pub a: i64,
    /// Points in regulation time.
    pub rh: f64,
    pub ra: f64,
    /// Final points (overtime included).
    pub fh: i64,
    pub fa: i64,
    pub quarters: Option<[Vec<i64>; 2]>,
    pub neutral: bool,
    pub season: String,
    /// Regular season: it counts for the standings.
    pub table: bool,
}

#[derive(Clone, Default)]
pub struct Ratings {
    pub mu: f64,
    pub hfa: f64,
    pub off: HashMap<i64, f64>,
    pub def: HashMap<i64, f64>,
    pub weight: HashMap<i64, f64>,
}

impl Ratings {
    /// Points expected in regulation time (home, away).
    pub fn points(&self, h: i64, a: i64, neutral: bool) -> (f64, f64) {
        let o = |t| self.off.get(&t).copied().unwrap_or(0.0);
        let d = |t| self.def.get(&t).copied().unwrap_or(0.0);
        let hfa = if neutral { 0.0 } else { self.hfa };
        (self.mu + hfa / 2.0 + o(h) + d(a), self.mu - hfa / 2.0 + o(a) + d(h))
    }
}

/// Weighted least squares on the games before `at`, pulled towards zero. `games` is in order of time.
pub fn fit(games: &[Game], at: i64, half_life: f64) -> Ratings {
    struct Seen {
        h: usize,
        a: usize,
        rh: f64,
        ra: f64,
        w: f64,
        /// 1 on the floor of the home team, 0 on neutral ground.
        court: f64,
    }
    // Games that would weigh less than 0.2% are left out.
    let oldest = at - (half_life * 500f64.log2() * 86400.0) as i64;
    let games = &games[games.partition_point(|g| g.t <= oldest)..games.partition_point(|g| g.t < at)];
    let mut index: HashMap<i64, usize> = HashMap::new();
    let mut of = |t: i64| {
        let next = index.len();
        *index.entry(t).or_insert(next)
    };
    let seen: Vec<Seen> = games
        .iter()
        .map(|g| Seen {
            h: of(g.h), a: of(g.a), rh: g.rh, ra: g.ra, w: 0.5f64.powf((at - g.t) as f64 / 86400.0 / half_life), court: !g.neutral as i32 as f64,
        })
        .collect();
    if seen.is_empty() {
        return Ratings { mu: 100.0, ..Ratings::default() };
    }
    let n = index.len();
    let total: f64 = seen.iter().map(|g| g.w).sum();
    let at_home: f64 = seen.iter().map(|g| g.w * g.court).sum();
    let mut weight = vec![0.0; n];
    for g in &seen {
        weight[g.h] += g.w;
        weight[g.a] += g.w;
    }
    // As many games as this, played by an average team, are added to each one.
    let prior = 2.5;
    let (mut off, mut def) = (vec![0.0; n], vec![0.0; n]);
    let (mut mu, mut hfa) = (0.0, 0.0);
    for round in 0..=40 {
        // Average and home advantage with the ratings so far, then the ratings with those.
        let (mut points, mut gap) = (0.0, 0.0);
        for g in &seen {
            let (x, y) = (g.rh - off[g.h] - def[g.a], g.ra - off[g.a] - def[g.h]);
            points += g.w * (x + y) / 2.0;
            gap += g.w * g.court * (x - y);
        }
        mu = points / total;
        hfa = if at_home > 0.0 { gap / at_home } else { 0.0 };
        if round == 40 {
            break;
        }
        let (mut no, mut nd) = (vec![0.0; n], vec![0.0; n]);
        for g in &seen {
            let (x, y) = (g.rh - mu - hfa / 2.0 * g.court, g.ra - mu + hfa / 2.0 * g.court);
            no[g.h] += g.w * (x - def[g.a]);
            no[g.a] += g.w * (y - def[g.h]);
            nd[g.a] += g.w * (x - off[g.h]);
            nd[g.h] += g.w * (y - off[g.a]);
        }
        for i in 0..n {
            off[i] = no[i] / (weight[i] + prior);
            def[i] = nd[i] / (weight[i] + prior);
        }
    }
    let by_team = |v: &[f64]| index.iter().map(|(t, i)| (*t, v[*i])).collect();
    Ratings { mu, hfa, off: by_team(&off), def: by_team(&def), weight: by_team(&weight) }
}

// ---------------------------------------------------------------- Elo

#[derive(Default)]
pub struct Elo {
    pub rating: HashMap<i64, f64>,
    hfa: f64,
    /// Ratings of the two teams before each game.
    pre: HashMap<i64, (f64, f64)>,
}

impl Elo {
    pub fn build(games: &[Game]) -> Elo {
        let mut e = Elo { hfa: 100.0, ..Default::default() };
        let mut last_season: HashMap<i64, &str> = HashMap::new();
        for g in games {
            for t in [g.h, g.a] {
                let r = e.rating.entry(t).or_insert(1500.0);
                // New season: a quarter of the way back to the average.
                if last_season.insert(t, &g.season).is_some_and(|s| s != g.season) {
                    *r = 0.75 * *r + 0.25 * 1505.0;
                }
            }
            let before = (e.rating[&g.h], e.rating[&g.a]);
            let gap = e.gap(before, g.neutral);
            e.pre.insert(g.id, before);
            let won = g.fh > g.fa;
            let margin = (g.fh - g.fa).abs() as f64;
            let factor = (margin + 3.0).powf(0.8) / (7.5 + 0.006 * if won { gap } else { -gap });
            let delta = 20.0 * factor * (won as i32 as f64 - elo_p(gap));
            *e.rating.get_mut(&g.h).unwrap() += delta;
            *e.rating.get_mut(&g.a).unwrap() -= delta;
        }
        e
    }

    /// Ratings of the two teams as of today.
    fn today(&self, h: i64, a: i64) -> Option<(f64, f64)> {
        Some((*self.rating.get(&h)?, *self.rating.get(&a)?))
    }

    /// How far the home team is ahead, home advantage included.
    fn gap(&self, (h, a): (f64, f64), neutral: bool) -> f64 {
        h - a + if neutral { 0.0 } else { self.hfa }
    }
}

fn elo_p(gap: f64) -> f64 {
    1.0 / (1.0 + 10f64.powf(-gap / 400.0))
}

// ---------------------------------------------------------------- League model

pub struct BkModel {
    pub league: &'static League,
    pub version: String,
    /// Games played, in order of time.
    pub games: Vec<Game>,
    pub names: HashMap<i64, String>,
    pub long: Ratings,
    pub recent: Ratings,
    pub elo: Elo,
    /// Spread of the points of each team on its own, and of the pace the two share (regulation time).
    pub sigma_e: f64,
    pub sigma_p: f64,
    /// Share of the points in each quarter.
    pub shares: [f64; 4],
    pub ot_rate: f64,
    minutes: f64,
}

pub fn version(conn: &Connection, l: &League) -> String {
    conn.query_row(
        "SELECT COUNT(*) || '-' || IFNULL(SUM(hs),0) || '-' || IFNULL(MAX(utc*(status='ft')),0) || '-' ||
                (SELECT COUNT(*) || '-' || IFNULL(MAX(o.fetched_at),0) FROM bk_odds o JOIN bk_games g ON g.id=o.game_id WHERE g.league=?1)
         FROM bk_games WHERE league=?1",
        params![l.key],
        |r| r.get(0),
    )
    .unwrap_or_default()
}

/// "[[28,25,30,27],[22,31,24,26]]" → points by quarter (and overtime) of the two teams.
fn quarters(s: Option<String>) -> Option<[Vec<i64>; 2]> {
    serde_json::from_str::<[Vec<i64>; 2]>(&s?).ok().filter(|q| q.iter().all(|t| t.len() >= 4))
}

pub fn build(conn: &Connection, l: &'static League) -> BkModel {
    let version = version(conn, l);
    let now = crate::db::now();
    let mut names = HashMap::new();
    let mut games: Vec<Game> = Vec::new();
    {
        let mut st = conn
            .prepare(
                "SELECT id, utc, home_id, away_id, home, away, CASE status WHEN 'ft' THEN hs END, as_, quarters, neutral, season, ot, phase='reg'
                 FROM bk_games WHERE league=?1 AND phase<>'pre' ORDER BY utc",
            )
            .unwrap();
        let rows = st.query_map(params![l.key], |r| {
            let (id, t, h, a): (i64, i64, i64, i64) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            names.insert(h, r.get::<_, String>(4)?);
            names.insert(a, r.get::<_, String>(5)?);
            let (Some(fh), Some(fa)) = (r.get::<_, Option<i64>>(6)?, r.get::<_, Option<i64>>(7)?) else { return Ok(None) };
            let quarters = quarters(r.get(8)?);
            // Regulation time is the first four quarters; without them the final score will do, if there was no overtime.
            let (rh, ra) = match &quarters {
                Some([qh, qa]) => (qh[..4].iter().sum::<i64>() as f64, qa[..4].iter().sum::<i64>() as f64),
                None if r.get::<_, i64>(11)? == 0 => (fh as f64, fa as f64),
                None => return Ok(None),
            };
            Ok(Some(Game { id, t, h, a, rh, ra, fh, fa, quarters, neutral: r.get(9)?, season: r.get(10)?, table: r.get(12)? }))
        });
        games.extend(rows.unwrap().flatten().flatten().filter(|g| g.t <= now));
    }
    let long = fit(&games, now, HALF_LIFE);
    let recent = fit(&games, now, HALF_LIFE_RECENT);
    let elo = Elo::build(&games);

    // How far recent games ended from the model. The model has already seen them: 5% more.
    let (mut var, mut cov, mut n) = (0.0, 0.0, 0.0);
    for g in games.iter().filter(|g| now - g.t < 400 * 86400) {
        let (ph, pa) = long.points(g.h, g.a, g.neutral);
        let (eh, ea) = (g.rh - ph, g.ra - pa);
        var += (eh * eh + ea * ea) / 2.0;
        cov += eh * ea;
        n += 1.0;
    }
    let (sigma_e, sigma_p) = if n > 80.0 {
        let shared = (cov / n).max(4.0) * 1.05;
        ((var / n * 1.05 - shared).max(30.0).sqrt(), shared.sqrt())
    } else {
        let scale = (l.minutes as f64 / 48.0).sqrt();
        (9.3 * scale, 6.5 * scale)
    };

    let with_quarters: Vec<(&[Vec<i64>; 2], f64)> = games.iter().filter_map(|g| Some((g.quarters.as_ref()?, g.rh + g.ra))).filter(|q| q.1 > 0.0).collect();
    let shares = if with_quarters.len() > 30 {
        std::array::from_fn(|i| with_quarters.iter().map(|([h, a], all)| (h[i] + a[i]) as f64 / all).sum::<f64>() / with_quarters.len() as f64)
    } else {
        [0.25; 4]
    };
    let ot_rate = if games.len() > 50 { games.iter().filter(|g| g.rh == g.ra).count() as f64 / games.len() as f64 } else { 0.06 };
    BkModel { league: l, version, games, names, long, recent, elo, sigma_e, sigma_p, shares, ot_rate, minutes: l.minutes as f64 }
}

impl BkModel {
    /// Points expected in regulation time: the season and, in part, the recent form.
    pub fn base(&self, long: &Ratings, recent: &Ratings, h: i64, a: i64, neutral: bool) -> (f64, f64) {
        let (lh, la) = long.points(h, a, neutral);
        let (rh, ra) = recent.points(h, a, neutral);
        let seen = |t| (recent.weight.get(&t).copied().unwrap_or(0.0) / 6.0).clamp(0.0, 1.0);
        let w = seen(h).min(seen(a)) * RECENT;
        (lh * (1.0 - w) + rh * w, la * (1.0 - w) + ra * w)
    }

    pub fn sigma_margin(&self) -> f64 {
        self.sigma_e * 2f64.sqrt()
    }

    pub fn sigma_total(&self) -> f64 {
        (2.0 * self.sigma_e.powi(2) + 4.0 * self.sigma_p.powi(2)).sqrt()
    }

    /// Average points of each team in one overtime.
    fn ot_points(&self, mh: f64, ma: f64) -> (f64, f64) {
        (mh * 5.0 / self.minutes, ma * 5.0 / self.minutes)
    }

    /// Points in regulation time and in one overtime.
    fn points(&self, mh: f64, ma: f64) -> (Points, Points) {
        let (oh, oa) = self.ot_points(mh, ma);
        let f = (5.0 / self.minutes).sqrt();
        (Points::new(mh, ma, self.sigma_e, self.sigma_p), Points::new(oh, oa, self.sigma_e * f, self.sigma_p * f))
    }

    /// Home win and average points, overtime included.
    fn outcome(&self, (mh, ma): (f64, f64)) -> Outcome {
        let (reg, ot) = self.points(mh, ma);
        reg.result().with_overtime(&ot.result())
    }

    /// The two halves and the four quarters (regulation time).
    fn periods(&self, mh: f64, ma: f64) -> Vec<(&'static str, Dist)> {
        let s = self.shares;
        [("h1", s[0] + s[1]), ("h2", s[2] + s[3]), ("q1", s[0]), ("q2", s[1]), ("q3", s[2]), ("q4", s[3])]
            .map(|(name, share)| (name, Points::new(mh * share, ma * share, self.sigma_e * share.sqrt(), self.sigma_p * share.sqrt()).matrix()))
            .into()
    }

    /// Points in regulation time the odds imply: the total also counts the overtimes to be expected.
    fn implied(&self, spread: f64, total: f64) -> (f64, f64) {
        let (oh, oa) = self.ot_points(total / 2.0, total / 2.0);
        let regulation = total - self.ot_rate * (oh + oa);
        ((regulation - spread) / 2.0, (regulation + spread) / 2.0)
    }
}

// ---------------------------------------------------------------- Distributions

fn erf(x: f64) -> f64 {
    // Abramowitz and Stegun 7.1.26 (error < 1.5e-7).
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-x * x).exp();
    x.signum() * y
}

/// Standard normal cumulative distribution.
pub fn phi(z: f64) -> f64 {
    0.5 * (1.0 + erf(z / std::f64::consts::SQRT_2))
}

/// Score matrix: `p[h * n + a]`, with both scores counted from `lo`.
struct Dist {
    lo: i64,
    n: usize,
    p: Vec<f64>,
}

impl Dist {
    fn cells(&self) -> impl Iterator<Item = (i64, i64, f64)> + '_ {
        let (lo, rows) = (self.lo, self.p.chunks(self.n));
        (lo..).zip(rows).flat_map(move |(h, row)| (lo..).zip(row).map(move |(a, v)| (h, a, *v))).filter(|c| c.2 > 0.0)
    }

    fn chance(&self, wins: impl Fn(i64, i64) -> bool) -> f64 {
        self.cells().filter(|&(h, a, _)| wins(h, a)).map(|c| c.2).sum()
    }

    fn prob(&self, key: &str) -> f64 {
        bet(key).map_or(0.0, |wins| self.chance(wins))
    }

    fn mean(&self) -> (f64, f64) {
        self.cells().fold((0.0, 0.0), |s, (h, a, v)| (s.0 + h as f64 * v, s.1 + a as f64 * v))
    }
}

/// Discrete bivariate normal: points = average + shared pace (`sp`) + own part (`se`). Both scores are counted from `lo`.
struct Points {
    lo: i64,
    n: usize,
    mh: f64,
    ma: f64,
    se: f64,
    sp: f64,
}

impl Points {
    fn new(mh: f64, ma: f64, se: f64, sp: f64) -> Points {
        let s = (se * se + sp * sp).sqrt();
        let lo = (mh.min(ma) - 6.0 * s).floor().max(0.0) as i64;
        let hi = (mh.max(ma) + 6.0 * s).ceil() as i64;
        Points { lo, n: (hi - lo + 1).max(1) as usize, mh, ma, se, sp }
    }

    /// Calls `f` for every pace with its weight and the distributions of the two scores, which given the pace are independent.
    fn by_pace(&self, mut f: impl FnMut(f64, &[f64], &[f64])) {
        let mut edge = vec![0.0; self.n + 1];
        let mut points = |mu: f64| -> Vec<f64> {
            edge.iter_mut().enumerate().for_each(|(i, e)| *e = phi(((self.lo + i as i64) as f64 - 0.5 - mu) / self.se));
            edge.windows(2).map(|w| w[1] - w[0]).collect()
        };
        let nodes = 33;
        for k in 0..nodes {
            let z = -4.0 + 8.0 * k as f64 / (nodes - 1) as f64;
            f((-0.5 * z * z).exp(), &points(self.mh + z * self.sp), &points(self.ma + z * self.sp));
        }
    }

    fn matrix(&self) -> Dist {
        let n = self.n;
        let mut p = vec![0.0; n * n];
        self.by_pace(|w, ph, pa| {
            for (row, h) in p.chunks_mut(n).zip(ph).filter(|(_, h)| **h >= 1e-9) {
                row.iter_mut().zip(pa).for_each(|(v, a)| *v += w * h * a);
            }
        });
        let total: f64 = p.iter().sum::<f64>().max(1e-12);
        p.iter_mut().for_each(|v| *v /= total);
        Dist { lo: self.lo, n, p }
    }

    /// Same numbers as in the matrix, without building it.
    fn result(&self) -> Outcome {
        let (mut o, mut total) = (Outcome::default(), 0.0);
        self.by_pace(|w, ph, pa| {
            // A team wins when the other one has scored less.
            let (mut win, mut tie, mut h, mut a, mut all_h, mut all_a) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
            for ((points, x), y) in (self.lo..).zip(ph).zip(pa) {
                win += x * all_a;
                tie += x * y;
                h += points as f64 * x;
                a += points as f64 * y;
                all_h += x;
                all_a += y;
            }
            total += w * all_h * all_a;
            o.win += w * win;
            o.tie += w * tie;
            o.home += w * h * all_a;
            o.away += w * a * all_h;
        });
        let total = total.max(1e-12);
        Outcome { win: o.win / total, tie: o.tie / total, home: o.home / total, away: o.away / total }
    }
}

/// Home win, tie and average points.
#[derive(Default)]
struct Outcome {
    win: f64,
    tie: f64,
    home: f64,
    away: f64,
}

impl Outcome {
    /// With overtime included: a tie goes on for one overtime or two, after that either team wins by one. `tie` stays the
    /// chance of going to overtime.
    fn with_overtime(&self, ot: &Outcome) -> Outcome {
        let twice = |first: f64| first + ot.tie * (first + ot.tie / 2.0);
        let add = |x: f64, more: f64| x + self.tie * twice(more);
        Outcome { win: add(self.win, ot.win), tie: self.tie, home: add(self.home, ot.home), away: add(self.away, ot.away) }
    }
}

/// Final score: a tie goes on for one overtime or two; after that either team wins by one, half and half.
fn with_overtime(reg: &Dist, ot: &Dist) -> Dist {
    let m = (2 * (ot.lo + ot.n as i64) + 2) as usize;
    // What the overtimes add to a tie, whatever its score.
    let mut extra = vec![0.0; m * m];
    let mut add = |h: i64, a: i64, v: f64| extra[h as usize * m + a as usize] += v;
    for (x, y, v) in ot.cells() {
        if x != y {
            add(x, y, v);
            continue;
        }
        for (x2, y2, w) in ot.cells() {
            if x2 != y2 {
                add(x + x2, y + y2, v * w);
            } else {
                add(x + x2 + 1, y + y2, v * w / 2.0);
                add(x + x2, y + y2 + 1, v * w / 2.0);
            }
        }
    }
    let n = reg.n + m;
    let mut p = vec![0.0; n * n];
    for (i, row) in reg.p.chunks(reg.n).enumerate() {
        p[i * n..i * n + reg.n].copy_from_slice(row);
    }
    for i in 0..reg.n {
        let tie = std::mem::take(&mut p[i * n + i]);
        for (k, row) in extra.chunks(m).enumerate() {
            let from = (i + k) * n + i;
            p[from..from + m].iter_mut().zip(row).for_each(|(v, e)| *v += tie * e);
        }
    }
    Dist { lo: reg.lo, n, p }
}

// ---------------------------------------------------------------- Markets

fn market(d: &Dist, prefix: &str, key: &str) -> Market {
    let m = Market::new(format!("{prefix}|{key}"), d.prob(key));
    // On a whole line the stake comes back when the score lands right on it.
    match key.split(':').collect::<Vec<_>>().as_slice() {
        ["hcp", line, _] if !line.contains('.') => m.refund(d.prob(&format!("hcp:{line}:X"))),
        ["ou", line, _] if !line.contains('.') => m.refund(1.0 - d.prob(&format!("ou:{line}:o")) - d.prob(&format!("ou:{line}:u"))),
        _ => m,
    }
}

fn markets(d: &Dist, prefix: &str, keys: &[&str]) -> Vec<Market> {
    keys.iter().map(|k| market(d, prefix, k)).collect()
}

/// `k` half-point lines on each side of `center`, `step` apart, plus the line of the bookmaker.
fn lines(center: f64, step: f64, k: i32, book: Option<f64>) -> Vec<f64> {
    let mut v: Vec<f64> = (-k..=k).map(|i| (center + i as f64 * step).floor() + 0.5).chain(book).collect();
    v.sort_by(|a, b| a.total_cmp(b));
    v.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    v
}

fn over_under(d: &Dist, prefix: &str, key: &str, lines: &[f64]) -> Vec<Market> {
    lines.iter().flat_map(|l| ["o", "u"].map(|s| market(d, prefix, &format!("{key}:{l}:{s}")))).collect()
}

fn handicap(d: &Dist, prefix: &str, lines: &[f64]) -> Vec<Market> {
    lines.iter().flat_map(|l| ["1", "2"].map(|s| market(d, prefix, &format!("hcp:{l}:{s}")))).collect()
}

/// Every market of a game. `reg`: regulation time; `fin`: overtime included; `spread` and `total`: lines of the bookmaker.
fn groups(reg: &Dist, fin: &Dist, periods: &[(&str, Dist)], spread: Option<f64>, total: Option<f64>) -> Vec<Group> {
    let (eh, ea) = fin.mean();
    let margins: Vec<String> = ["1", "2"].iter().flat_map(|s| ["1-5", "6-10", "11-15", "16-20", "21-25", "26+"].map(|b| format!("wm:{s}:{b}"))).collect();
    let margins: Vec<&str> = margins.iter().map(String::as_str).collect();
    let result = ["1x2:1", "1x2:X", "1x2:2"];
    let mut g = vec![
        Group::new("bk-ml", 1, markets(fin, "ot", &["ml:1", "ml:2"])),
        Group::new("bk-1x2", 1, markets(reg, "ft", &result)),
        Group::new("bk-dc", 1, markets(reg, "ft", &["dc:1X", "dc:X2", "dc:12"])),
        Group::new("bk-ot", 1, markets(reg, "ft", &["tie:y", "tie:n"])),
        Group::new("bk-wm", 1, markets(fin, "ot", &margins)),
        Group::new("bk-hcp", 2, handicap(fin, "ot", &lines(ea - eh, 2.0, 4, spread))),
        Group::new("bk-hcp-ft", 2, handicap(reg, "ft", &lines(ea - eh, 3.0, 2, None))),
        Group::new("bk-ou", 3, over_under(fin, "ot", "ou", &lines(eh + ea, 3.0, 4, total))),
        Group::new("bk-touh", 3, over_under(fin, "ot", "tou:h", &lines(eh, 3.0, 2, None))),
        Group::new("bk-toua", 3, over_under(fin, "ot", "tou:a", &lines(ea, 3.0, 2, None))),
        Group::new("bk-pd", 3, markets(fin, "ot", &["pd:even", "pd:odd"])),
    ];
    for (p, d) in periods {
        let (h, a) = d.mean();
        let (section, total_step, margin_step) = if p.starts_with('h') { (4, 2.5, 2.0) } else { (5, 2.0, 1.5) };
        g.push(Group::new(format!("{p}-bk-1x2"), section, markets(d, p, &result)));
        g.push(Group::new(format!("{p}-bk-hcp"), section, handicap(d, p, &lines(a - h, margin_step, 2, None))));
        g.push(Group::new(format!("{p}-bk-ou"), section, over_under(d, p, "ou", &lines(h + a, total_step, 2, None))));
    }
    g
}

// ---------------------------------------------------------------- Analysis

#[derive(Serialize, Clone)]
pub struct BkMethod {
    /// "ratings", "recent", "elo", "espn", "context", "market", "final".
    pub id: &'static str,
    pub args: Vec<f64>,
    pub source: Option<String>,
    pub p1: f64,
    pub p2: f64,
    pub margin: Option<f64>,
    pub total: Option<f64>,
    pub home: Option<f64>,
    pub away: Option<f64>,
}

impl BkMethod {
    fn new(id: &'static str, args: Vec<f64>, p1: f64) -> BkMethod {
        BkMethod { id, args, source: None, p1, p2: 1.0 - p1, margin: None, total: None, home: None, away: None }
    }
}

#[derive(Serialize, Clone)]
pub struct BkForm {
    pub utc: i64,
    pub opponent: String,
    pub home: bool,
    pub pf: i64,
    pub pa: i64,
}

#[derive(Serialize, Clone)]
pub struct BkTeam {
    pub id: i64,
    pub name: String,
    pub off: f64,
    pub def: f64,
    pub off_recent: Option<f64>,
    pub def_recent: Option<f64>,
    pub elo: Option<f64>,
    pub rest_days: Option<f64>,
    pub wins: i64,
    pub losses: i64,
    pub position: Option<usize>,
    pub group: Option<String>,
    pub form: Vec<BkForm>,
    pub data_weight: f64,
}

#[derive(Serialize, Clone)]
pub struct BkInjury {
    pub name: String,
    pub home: bool,
    pub status: String,
    pub detail: String,
    pub ppg: Option<f64>,
    pub impact: f64,
}

#[derive(Serialize, Clone)]
pub struct BkAnalysis {
    pub sport: &'static str,
    pub match_id: i64,
    pub league: String,
    pub league_name: &'static str,
    pub season: String,
    pub round: Option<String>,
    pub utc: i64,
    pub status: String,
    pub score: Option<(i64, i64)>,
    pub quarters: Option<[Vec<i64>; 2]>,
    pub ot: i64,
    pub venue: Option<String>,
    pub neutral: bool,
    pub home: BkTeam,
    pub away: BkTeam,
    pub methods: Vec<BkMethod>,
    pub adjustments: Vec<Adjust>,
    pub injuries: Vec<BkInjury>,
    /// Expected points (overtime included), margin and total.
    pub exp_home: f64,
    pub exp_away: f64,
    pub margin: f64,
    pub total: f64,
    pub p_ot: f64,
    pub sigma_margin: f64,
    pub sigma_total: f64,
    pub hfa: f64,
    pub shares: [f64; 4],
    pub market_weight: f64,
    pub groups: Vec<Group>,
    pub user_odds: Vec<(String, f64)>,
    pub warnings: Vec<&'static str>,
    /// Points in regulation time the matrices are made with (`joint_prob` needs them).
    #[serde(skip)]
    regulation: (f64, f64),
}

struct Book {
    provider: String,
    spread: Option<f64>,
    total: Option<f64>,
    /// Decimal odds: winner, handicap, total.
    ml: Option<[f64; 2]>,
    sp: Option<[f64; 2]>,
    ou: Option<[f64; 2]>,
}

/// Odds of a game: the closing ones if it has been played, otherwise the last reading.
fn book(conn: &Connection, id: i64, past: bool) -> Option<Book> {
    let first = if past { "close" } else { "cur" };
    conn.query_row(
        "SELECT provider, spread, total, ml_h, ml_a, sp_h, sp_a, ov, un FROM bk_odds WHERE game_id=?1 AND kind<>'open' ORDER BY kind=?2 DESC LIMIT 1",
        params![id, first],
        |r| {
            let pair = |i: usize| -> rusqlite::Result<Option<[f64; 2]>> {
                let odds = r.get::<_, Option<f64>>(i)?.zip(r.get::<_, Option<f64>>(i + 1)?);
                Ok(odds.filter(|(a, b)| *a > 1.0 && *b > 1.0).map(|(a, b)| [a, b]))
            };
            Ok(Book { provider: r.get::<_, Option<String>>(0)?.unwrap_or_default(), spread: r.get(1)?, total: r.get(2)?, ml: pair(3)?, sp: pair(5)?, ou: pair(7)? })
        },
    )
    .optional()
    .ok()
    .flatten()
}

struct Row {
    league: String,
    season: String,
    round: Option<String>,
    utc: i64,
    h: i64,
    home: String,
    a: i64,
    away: String,
    status: String,
    hs: Option<i64>,
    as_: Option<i64>,
    quarters: Option<String>,
    ot: i64,
    neutral: bool,
    venue: Option<String>,
}

fn load(conn: &Connection, id: i64) -> Option<Row> {
    conn.query_row(
        "SELECT league, season, round, utc, home_id, home, away_id, away, status, hs, as_, quarters, ot, neutral, venue FROM bk_games WHERE id=?1",
        params![id],
        |r| {
            Ok(Row {
                league: r.get(0)?, season: r.get(1)?, round: r.get(2)?, utc: r.get(3)?, h: r.get(4)?, home: r.get(5)?, a: r.get(6)?,
                away: r.get(7)?, status: r.get(8)?, hs: r.get(9)?, as_: r.get(10)?, quarters: r.get(11)?, ot: r.get(12)?,
                neutral: r.get(13)?, venue: r.get(14)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

/// Days since the last game.
fn rest(conn: &Connection, team: i64, utc: i64) -> Option<f64> {
    let last = |side: &str| -> Option<i64> {
        let sql = format!("SELECT utc FROM bk_games WHERE {side}=?1 AND utc < ?2 - 3600 AND status<>'canc' ORDER BY utc DESC LIMIT 1");
        conn.prepare_cached(&sql).and_then(|mut st| st.query_row(params![team, utc], |r| r.get(0))).ok()
    };
    last("home_id").max(last("away_id")).map(|p| (utc - p) as f64 / 86400.0)
}

fn form(conn: &Connection, team: i64, before: i64) -> Vec<BkForm> {
    let mut st = conn
        .prepare(
            "SELECT utc, home_id, home, away, hs, as_ FROM bk_games WHERE (home_id=?1 OR away_id=?1) AND status='ft' AND utc<?2 AND hs IS NOT NULL
             ORDER BY utc DESC LIMIT 6",
        )
        .unwrap();
    st.query_map(params![team, before], |r| {
        let home = r.get::<_, i64>(1)? == team;
        let (hs, as_): (i64, i64) = (r.get(4)?, r.get(5)?);
        let (pf, pa) = if home { (hs, as_) } else { (as_, hs) };
        Ok(BkForm { utc: r.get(0)?, opponent: r.get(if home { 3 } else { 2 })?, home, pf, pa })
    })
    .unwrap()
    .flatten()
    .collect()
}

/// Regular-season standings as they were before a moment: (team, wins, losses), best share of wins first.
pub fn standings(conn: &Connection, league: &str, season: &str, before: i64) -> Vec<(i64, i64, i64)> {
    let mut st = conn
        .prepare(
            "SELECT team, SUM(won), SUM(1-won) FROM (
               SELECT home_id team, hs>as_ won FROM bk_games WHERE league=?1 AND season=?2 AND status='ft' AND phase='reg' AND hs IS NOT NULL AND utc<?3
               UNION ALL
               SELECT away_id, as_>hs FROM bk_games WHERE league=?1 AND season=?2 AND status='ft' AND phase='reg' AND hs IS NOT NULL AND utc<?3)
             GROUP BY team ORDER BY 1.0*SUM(won)/COUNT(*) DESC, SUM(won) DESC, team",
        )
        .unwrap();
    st.query_map(params![league, season, before], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().flatten().collect()
}

/// Conference of each team, where the play-offs are decided by conference.
pub fn groups_of(conn: &Connection, l: &League) -> HashMap<i64, String> {
    if !l.conferences {
        return HashMap::new();
    }
    let mut st = conn.prepare("SELECT team_id, grp FROM bk_groups WHERE league=?1").unwrap();
    st.query_map(params![l.key], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
}

/// Points lost to injuries: a quarter of what a player scores (team-mates make up for the rest: a starter with 20 points a
/// game is worth about 5 points of margin), less if he has played few games (the ratings already know how the team does
/// without him) and by how likely he is to miss this one. `games`: played by the team this season.
fn injuries(conn: &Connection, g: &Row, id: i64, games: impl Fn(i64) -> f64) -> (Vec<BkInjury>, f64, f64) {
    let mut st = conn
        .prepare(
            "SELECT i.team_id, IFNULL(i.name,''), IFNULL(i.status,''), IFNULL(i.detail,''), p.gp, p.ppg, p.career_ppg
             FROM bk_injuries i LEFT JOIN bk_players p ON p.player_id=i.player_id AND p.league=?2 WHERE i.game_id=?1",
        )
        .unwrap();
    type Line = (i64, String, String, String, Option<f64>, Option<f64>, Option<f64>);
    let rows: Vec<Line> = st
        .query_map(params![id, g.league], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
        .unwrap()
        .flatten()
        .collect();
    let mut out: Vec<BkInjury> = rows
        .into_iter()
        .map(|(team, name, status, detail, played, ppg, career)| {
            let misses = match status.to_lowercase().as_str() {
                "out" | "injured reserve" | "suspension" => 1.0,
                "doubtful" => 0.75,
                "questionable" => 0.4,
                "day-to-day" => 0.3,
                "probable" => 0.1,
                _ => 0.5,
            };
            // With fewer than five games this season, the career average says more.
            let ppg = if played.is_some_and(|n| n >= 5.0) { ppg } else { career.or(ppg) };
            let present = played.map_or(0.5, |n| (n / games(team).max(1.0)).clamp(0.0, 1.0));
            BkInjury { name, home: team == g.h, status, detail, ppg, impact: 0.25 * ppg.unwrap_or(0.0) * present * misses }
        })
        .collect();
    out.sort_by(|a, b| b.impact.total_cmp(&a.impact));
    let lost = |home: bool| out.iter().filter(|i| i.home == home).map(|i| i.impact).sum::<f64>().min(10.0);
    let (h, a) = (lost(true), lost(false));
    (out, h, a)
}

/// How things stood before a game: ratings of the season and recent ones (`None`: today's), and standings.
struct Moment {
    ratings: Option<(Ratings, Ratings)>,
    table: Vec<(i64, i64, i64)>,
}

impl Moment {
    /// Games won and lost.
    fn record(&self, team: i64) -> (i64, i64) {
        self.table.iter().find(|r| r.0 == team).map_or((0, 0), |r| (r.1, r.2))
    }
}

/// Makes the forecasts of a league. Games of the same day share ratings and standings, so a whole list costs little more
/// than one game.
pub struct Desk<'a> {
    conn: &'a Connection,
    m: &'a BkModel,
    market_weight: f64,
    moments: RefCell<HashMap<(String, i64), Rc<Moment>>>,
}

/// Points of a game in regulation time and every step that leads there.
struct Forecast {
    g: Row,
    past: bool,
    moment: Rc<Moment>,
    /// Days since the game before.
    rest: [Option<f64>; 2],
    injuries: Vec<BkInjury>,
    adjustments: Vec<Adjust>,
    /// Points after the context.
    context: (f64, f64),
    /// Elo of the two teams.
    elo: Option<(f64, f64)>,
    book: Option<Book>,
    /// Points the lines of the bookmaker imply.
    implied: Option<(f64, f64)>,
    market_weight: f64,
    points: (f64, f64),
}

impl<'a> Desk<'a> {
    pub fn new(conn: &'a Connection, m: &'a BkModel, market_weight: f64) -> Desk<'a> {
        Desk { conn, m, market_weight, moments: RefCell::default() }
    }

    /// Ratings and standings as of today for games to come, as the day began for past ones: the same rule as the check on
    /// past games.
    fn moment(&self, g: &Row, past: bool) -> Rc<Moment> {
        let at = if past { g.utc / 86400 * 86400 } else { i64::MAX };
        let games = &self.m.games;
        let make = || {
            Rc::new(Moment {
                ratings: past.then(|| (fit(games, at, HALF_LIFE), fit(games, at, HALF_LIFE_RECENT))),
                table: standings(self.conn, &g.league, &g.season, at),
            })
        };
        self.moments.borrow_mut().entry((g.season.clone(), at)).or_insert_with(make).clone()
    }

    fn ratings<'b>(&'b self, moment: &'b Moment) -> (&'b Ratings, &'b Ratings) {
        moment.ratings.as_ref().map_or((&self.m.long, &self.m.recent), |r| (&r.0, &r.1))
    }

    fn forecast(&self, id: i64) -> Option<Forecast> {
        let (conn, m) = (self.conn, self.m);
        let g = load(conn, id)?;

        // --- 1. Ratings.
        let past = super::is_past(&g.status, g.utc);
        let moment = self.moment(&g, past);
        let (long, recent) = self.ratings(&moment);
        let (mut mh, mut ma) = m.base(long, recent, g.h, g.a, g.neutral);

        // --- 2. Context: rest and injuries.
        let mut adjustments = Vec::new();
        let rest = [g.h, g.a].map(|t| rest(conn, t, g.utc));
        // Second night in a row: about a point and a half of margin in studies on the NBA.
        let [th, ta] = rest.map(|days| if days.is_some_and(|d| d < 1.4) { -1.0 } else { 0.0 });
        if th + ta < 0.0 {
            let (fh, fa) = (th - ta * 0.5, ta - th * 0.5);
            adjustments.push(Adjust { id: "b2b", args: rest.map(|r| r.unwrap_or(f64::NAN)).into(), home_att: fh, away_att: fa });
            mh += fh;
            ma += fa;
        }
        let (injuries, lost_h, lost_a) = injuries(conn, &g, id, |t| (moment.record(t).0 + moment.record(t).1) as f64);
        if lost_h > 0.05 || lost_a > 0.05 {
            adjustments.push(Adjust { id: "injuries", args: vec![lost_h, lost_a], home_att: -lost_h, away_att: -lost_a });
            mh -= lost_h;
            ma -= lost_a;
        }
        let context = (mh, ma);

        // --- 3. Market: spread and total.
        let book = book(conn, id, past);
        let implied = book.as_ref().and_then(|b| Some(m.implied(b.spread?, b.total?)));

        // --- 4. Final points: average with the market, then Elo moves the margin a little.
        let mw = if implied.is_some() { self.market_weight } else { 0.0 };
        if let Some((xh, xa)) = implied {
            mh = mh * (1.0 - mw) + xh * mw;
            ma = ma * (1.0 - mw) + xa * mw;
        }
        let elo = if past { m.elo.pre.get(&id).copied() } else { m.elo.today(g.h, g.a) };
        if let Some(gap) = elo.map(|e| m.elo.gap(e, g.neutral)) {
            let (total, margin) = (mh + ma, (mh - ma) * (1.0 - ELO_WEIGHT) + gap / ELO_PER_POINT * ELO_WEIGHT);
            (mh, ma) = ((total + margin) / 2.0, (total - margin) / 2.0);
        }
        Some(Forecast { g, past, moment, rest, injuries, adjustments, context, elo, book, implied, market_weight: mw, points: (mh, ma) })
    }

    /// The main numbers only: the same ones the full analysis ends with.
    pub fn quick(&self, id: i64) -> Option<Quick> {
        let f = self.forecast(id)?;
        let o = self.m.outcome(f.points);
        let (margin, total) = (Some(o.home - o.away), Some(o.home + o.away));
        Some(Quick { p1: o.win, px: o.tie, p2: 1.0 - o.win, margin, total, market: f.implied.is_some(), ..Quick::default() })
    }
}

pub fn analyze(conn: &Connection, m: &BkModel, id: i64, market_weight: f64) -> Option<BkAnalysis> {
    let desk = Desk::new(conn, m, market_weight);
    let Forecast { g, past, moment, rest, injuries, adjustments, context, elo, book, implied, market_weight: mw, points: (mh, ma) } = desk.forecast(id)?;
    let (long, recent) = desk.ratings(&moment);
    let mut warnings = Vec::new();
    let seen = |t: i64| long.weight.get(&t).copied().unwrap_or(0.0);
    if seen(g.h) < 5.0 || seen(g.a) < 5.0 {
        warnings.push("few_data");
    }
    if injuries.is_empty() && m.league.espn.is_none() {
        warnings.push("no_injuries");
    }
    if implied.is_none() {
        warnings.push("no_market");
    }

    // The methods side by side.
    let row = |id: &'static str, args: Vec<f64>, o: &Outcome| -> BkMethod {
        BkMethod { margin: Some(o.home - o.away), total: Some(o.home + o.away), home: Some(o.home), away: Some(o.away), ..BkMethod::new(id, args, o.win) }
    };
    let mut methods = vec![
        row("ratings", vec![HALF_LIFE, long.hfa], &m.outcome(long.points(g.h, g.a, g.neutral))),
        row("recent", vec![HALF_LIFE_RECENT], &m.outcome(recent.points(g.h, g.a, g.neutral))),
    ];
    if let Some(gap) = elo.map(|e| m.elo.gap(e, g.neutral)) {
        methods.push(BkMethod { margin: Some(gap / ELO_PER_POINT), ..BkMethod::new("elo", vec![gap], elo_p(gap)) });
    }
    let espn: Option<f64> = conn.query_row("SELECT predictor_home FROM bk_info WHERE game_id=?1", params![id], |r| r.get(0)).optional().ok().flatten().flatten();
    methods.extend(espn.map(|p| BkMethod::new("espn", vec![], p)));
    methods.push(row("context", vec![], &m.outcome(context)));
    if let Some(b) = &book {
        let winner = b.ml.and_then(|o| fair(&o)).map(|p| p[0]);
        let from_lines = implied.map(|x| row("market", vec![], &m.outcome(x)));
        if let Some(p1) = winner.or(from_lines.as_ref().map(|r| r.p1)) {
            let margin = b.ml.map_or(f64::NAN, |o| 1.0 / o[0] + 1.0 / o[1] - 1.0);
            let lines = from_lines.map(|r| (r.margin, r.total)).unwrap_or_default();
            methods.push(BkMethod { source: Some(b.provider.clone()), margin: lines.0, total: lines.1, ..BkMethod::new("market", vec![margin], p1) });
        }
    }

    // Markets.
    let last = m.outcome((mh, ma));
    methods.push(row("final", vec![mw], &last));
    let Outcome { win: p1, tie: p_ot, home: eh, away: ea } = last;
    let (reg, ot) = m.points(mh, ma);
    let reg = reg.matrix();
    let fin = with_overtime(&reg, &ot.matrix());
    let with_lines = book.as_ref().filter(|_| implied.is_some());
    let mut groups = groups(&reg, &fin, &m.periods(mh, ma), with_lines.and_then(|b| b.spread), with_lines.and_then(|b| b.total));
    if let Some(b) = &book {
        let mut put = |odds: Option<[f64; 2]>, keys: [String; 2]| {
            let Some((odds, p)) = odds.and_then(|o| Some((o, fair(&o)?))) else { return };
            (0..2).for_each(|i| attach(&mut groups, &keys[i], odds[i], p[i]));
        };
        put(b.ml, ["ot|ml:1".into(), "ot|ml:2".into()]);
        if let Some(l) = b.spread {
            put(b.sp, ["1", "2"].map(|s| format!("ot|hcp:{l}:{s}")));
        }
        if let Some(l) = b.total {
            put(b.ou, ["o", "u"].map(|s| format!("ot|ou:{l}:{s}")));
        }
    }

    let mut st = conn.prepare("SELECT market, odds FROM user_odds WHERE match_id=?1").unwrap();
    let user_odds = st.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
    let conference = groups_of(conn, m.league);
    let team = |t: i64, name: &str, rest_days: Option<f64>, elo: Option<f64>| -> BkTeam {
        let group = conference.get(&t);
        let (wins, losses) = moment.record(t);
        BkTeam {
            id: t, name: name.into(), off: long.off.get(&t).copied().unwrap_or(0.0), def: long.def.get(&t).copied().unwrap_or(0.0),
            off_recent: recent.off.get(&t).copied(), def_recent: recent.def.get(&t).copied(), elo, rest_days, wins, losses,
            position: moment.table.iter().filter(|r| conference.get(&r.0) == group).position(|r| r.0 == t).map(|p| p + 1),
            group: group.cloned(), form: form(conn, t, g.utc), data_weight: seen(t),
        }
    };
    let (home, away) = (team(g.h, &g.home, rest[0], elo.map(|e| e.0)), team(g.a, &g.away, rest[1], elo.map(|e| e.1)));
    // Forecasts made before the game are kept, to check them against the result.
    if !past {
        let hour = crate::db::now() / 3600 * 3600;
        let _ = conn.execute("INSERT OR REPLACE INTO predictions(match_id,made_at,p_home,p_draw,p_away) VALUES(?1,?2,?3,?4,?5)", params![id, hour, p1, p_ot, 1.0 - p1]);
    }
    Some(BkAnalysis {
        sport: "basket", match_id: id, league_name: m.league.name, league: g.league, season: g.season, round: g.round, utc: g.utc, status: g.status,
        score: g.hs.zip(g.as_), quarters: quarters(g.quarters), ot: g.ot, venue: g.venue, neutral: g.neutral, home, away, methods, adjustments, injuries,
        exp_home: eh, exp_away: ea, margin: eh - ea, total: eh + ea, p_ot, sigma_margin: m.sigma_margin(), sigma_total: m.sigma_total(), hfa: long.hfa,
        shares: m.shares, market_weight: mw, groups, user_odds, warnings, regulation: (mh, ma),
    })
}

/// Joint probability of several outcomes of the same game: exact among those on the same period (same matrix), as if they
/// were independent among different ones; then the second value is true.
pub fn joint_prob(m: &BkModel, a: &BkAnalysis, keys: &[String]) -> (f64, bool) {
    let (mh, ma) = a.regulation;
    let (reg, ot) = m.points(mh, ma);
    let mut by_period: HashMap<&str, Vec<&str>> = HashMap::new();
    for (period, key) in keys.iter().filter_map(|k| k.split_once('|')) {
        by_period.entry(period).or_default().push(key);
    }
    let mut p = 1.0;
    for (period, keys) in &by_period {
        let of = |d: &Dist| {
            let bets: Vec<_> = keys.iter().map(|k| bet(k)).collect();
            d.chance(|h, a| bets.iter().all(|b| b.as_ref().is_some_and(|wins| wins(h, a))))
        };
        p *= match *period {
            "ft" => of(&reg.matrix()),
            "ot" => of(&with_overtime(&reg.matrix(), &ot.matrix())),
            other => m.periods(mh, ma).iter().find(|x| x.0 == other).map_or(1.0, |x| of(&x.1)),
        };
    }
    (p, by_period.len() > 1)
}

// ---------------------------------------------------------------- Check on past games

#[derive(Serialize, Default, Clone)]
pub struct BkScore {
    pub id: String,
    pub n: usize,
    pub brier: f64,
    pub logloss: f64,
    pub accuracy: f64,
    pub mae_margin: Option<f64>,
    pub mae_total: Option<f64>,
}

#[derive(Serialize)]
pub struct BkCalib {
    pub bin: f64,
    pub predicted: f64,
    pub observed: f64,
    pub n: usize,
}

#[derive(Serialize)]
pub struct BkBacktest {
    pub sport: &'static str,
    pub league: String,
    pub from: i64,
    pub to: i64,
    pub scores: Vec<BkScore>,
    pub calibration: Vec<BkCalib>,
    /// Winner: at least 5% of value on the closing odds.
    pub value_bets: usize,
    pub value_roi: f64,
    /// Handicap: the model at least 2 points away from the closing line.
    pub ats_bets: usize,
    pub ats_roi: f64,
    /// Total: the model at least 3 points away from the closing line.
    pub ou_bets: usize,
    pub ou_roi: f64,
    pub live_predictions: usize,
    pub live_brier: Option<f64>,
}

#[derive(Default)]
struct Acc {
    n: usize,
    brier: f64,
    ll: f64,
    hit: usize,
    /// Distance from the real margin and total: sum and number of games.
    margin: (f64, usize),
    total: (f64, usize),
}

impl Acc {
    fn add(&mut self, p: f64, margin: Option<f64>, total: Option<f64>, g: &Game) {
        let won = g.fh > g.fa;
        self.n += 1;
        self.brier += (p - won as i32 as f64).powi(2);
        self.ll -= (if won { p } else { 1.0 - p }).max(1e-6).ln();
        self.hit += ((p > 0.5) == won) as usize;
        for (sum, forecast, real) in [(&mut self.margin, margin, g.fh - g.fa), (&mut self.total, total, g.fh + g.fa)] {
            if let Some(x) = forecast {
                *sum = (sum.0 + (x - real as f64).abs(), sum.1 + 1);
            }
        }
    }
    fn score(&self, id: &str) -> BkScore {
        let n = self.n.max(1) as f64;
        let mean = |(sum, n): (f64, usize)| (n > 0).then(|| sum / n as f64);
        BkScore {
            id: id.into(), n: self.n, brier: self.brier / n, logloss: self.ll / n, accuracy: self.hit as f64 / n, mae_margin: mean(self.margin),
            mae_total: mean(self.total),
        }
    }
}

#[derive(Default)]
struct Bets {
    n: usize,
    profit: f64,
}

impl Bets {
    fn add(&mut self, won: bool, odds: f64) {
        self.n += 1;
        self.profit += if won { odds - 1.0 } else { -1.0 };
    }
    fn roi(&self) -> f64 {
        self.profit / self.n.max(1) as f64
    }
}

/// For every game of the last `days` the model is fitted only on what came before, then compared with the result and with
/// the closing odds.
pub fn backtest(conn: &Connection, m: &BkModel, days: i64) -> BkBacktest {
    let now = crate::db::now();
    let from = now - days * 86400;
    let games = &m.games[m.games.partition_point(|g| g.t < from)..];
    // Games of the same day share the fit: margin and total expected from each.
    let by_day: Vec<&[Game]> = games.chunk_by(|a, b| a.t / 86400 == b.t / 86400).collect();
    let forecasts = super::parallel(&by_day, |day| {
        let at = day[0].t / 86400 * 86400;
        let (long, recent) = (fit(&m.games, at, HALF_LIFE), fit(&m.games, at, HALF_LIFE_RECENT));
        let of = |g: &Game| {
            let (mh, ma) = m.base(&long, &recent, g.h, g.a, g.neutral);
            let (oh, oa) = m.ot_points(mh, ma);
            (mh - ma, mh + ma + m.ot_rate * (oh + oa))
        };
        day.iter().map(of).collect::<Vec<(f64, f64)>>()
    });

    let (mut model, mut market, mut blend, mut elo) = (Acc::default(), Acc::default(), Acc::default(), Acc::default());
    let (mut winner, mut handicap, mut points) = (Bets::default(), Bets::default(), Bets::default());
    let mut bins = [(0.0, 0.0, 0usize); 10];
    let win = |margin: f64| phi(margin / m.sigma_margin());
    let half = |x: f64, y: f64| 0.5 * x + 0.5 * y;
    for (g, (margin, total)) in games.iter().zip(forecasts.into_iter().flatten()) {
        let p = win(margin);
        let won = g.fh > g.fa;
        model.add(p, Some(margin), Some(total), g);
        let b = &mut bins[((p * 10.0) as usize).min(9)];
        *b = (b.0 + p, b.1 + won as i32 as f64, b.2 + 1);
        if let Some(gap) = m.elo.pre.get(&g.id).map(|e| m.elo.gap(*e, g.neutral)) {
            elo.add(elo_p(gap), Some(gap / ELO_PER_POINT), None, g);
        }
        let Some(bk) = book(conn, g.id, true) else { continue };
        let line = bk.spread.map(|s| -s);
        if let Some(k) = bk.ml.and_then(|o| fair(&o)).map(|p| p[0]).or(line.map(win)) {
            market.add(k, line, bk.total, g);
            blend.add(half(p, k), line.map(|x| half(x, margin)), bk.total.map(|x| half(x, total)), g);
        }
        for (p, i, won) in [(p, 0, won), (1.0 - p, 1, !won)] {
            if let Some(o) = bk.ml.filter(|o| p * o[i] > 1.05) {
                winner.add(won, o[i]);
            }
        }
        // Handicap and total: the side of the line the model is on. Right on the line the stake comes back.
        let sides = [(&mut handicap, line, margin, (g.fh - g.fa) as f64, 2.0, bk.sp), (&mut points, bk.total, total, (g.fh + g.fa) as f64, 3.0, bk.ou)];
        for (bets, line, forecast, real, least, odds) in sides {
            let Some(line) = line.filter(|l| (forecast - l).abs() >= least && real != *l) else { continue };
            let above = forecast > line;
            bets.add((real > line) == above, odds.unwrap_or([1.91; 2])[!above as usize]);
        }
    }
    let (live, live_brier): (i64, Option<f64>) = conn
        .query_row(
            "SELECT COUNT(*), AVG((p.p_home - (g.hs>g.as_))*(p.p_home - (g.hs>g.as_)))
             FROM predictions p JOIN bk_games g ON g.id=p.match_id
             WHERE g.league=?1 AND g.status='ft' AND p.made_at=(SELECT MAX(made_at) FROM predictions q WHERE q.match_id=p.match_id AND q.made_at<g.utc)",
            params![m.league.key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, None));
    let scores = [(&model, "model"), (&market, "market"), (&blend, "blend"), (&elo, "elo")];
    let bins = bins.iter().enumerate().filter(|(_, b)| b.2 > 0);
    BkBacktest {
        sport: "basket",
        league: m.league.name.into(),
        from: games.first().map_or(from, |g| g.t),
        to: games.last().map_or(now, |g| g.t),
        scores: scores.iter().filter(|(s, id)| s.n > 0 || *id == "model").map(|(s, id)| s.score(id)).collect(),
        calibration: bins.map(|(i, b)| BkCalib { bin: i as f64 / 10.0, predicted: b.0 / b.2 as f64, observed: b.1 / b.2 as f64, n: b.2 }).collect(),
        value_bets: winner.n,
        value_roi: winner.roi(),
        ats_bets: handicap.n,
        ats_roi: handicap.roi(),
        ou_bets: points.n,
        ou_roi: points.roi(),
        live_predictions: live as usize,
        live_brier,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overtime_adds_up() {
        let (quarters, more) = (Points::new(84.0, 80.0, 8.5, 6.0), Points::new(10.5, 10.0, 3.0, 2.1));
        let reg = quarters.matrix();
        let fin = with_overtime(&reg, &more.matrix());
        assert!((fin.p.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert_eq!(fin.prob("tie:y"), 0.0);
        // The quick way gives the numbers of the matrix.
        let o = quarters.result().with_overtime(&more.result());
        let (mh, ma) = fin.mean();
        let far = [o.win - fin.prob("ml:1"), o.tie - reg.prob("tie:y"), o.home - mh, o.away - ma].map(f64::abs);
        assert!(far.iter().all(|d| *d < 1e-6), "{far:?}");
        assert!((reg.mean().0 - 84.0).abs() < 0.01 && (reg.mean().1 - 80.0).abs() < 0.01);
    }

    #[test]
    fn whole_lines_give_the_stake_back() {
        let d = Points::new(84.0, 80.0, 8.5, 6.0).matrix();
        for (a, b) in [("hcp:-4:1", "hcp:-4:2"), ("ou:164:o", "ou:164:u")] {
            let (x, y) = (market(&d, "ot", a), market(&d, "ot", b));
            assert_eq!(x.push, y.push);
            assert!((x.p + y.p + x.push.unwrap() - 1.0).abs() < 1e-9 && x.push.unwrap() > 0.01);
        }
        assert_eq!(market(&d, "ot", "hcp:-4.5:1").push, None);
        assert_eq!(lines(-3.2, 2.0, 1, Some(-4.0)), [-5.5, -4.0, -3.5, -1.5]);
    }

    #[test]
    fn ratings_find_the_strong_team() {
        let game = |i: i64, h: i64, a: i64, rh: f64, ra: f64| Game {
            id: i, t: i * 86400, h, a, rh, ra, fh: rh as i64, fa: ra as i64, quarters: None, neutral: false, season: "2026".into(), table: true,
        };
        // Team 1 beats the others by ten, on top of the four points of playing at home.
        let games: Vec<Game> = (0..120).map(|i| match i % 6 {
            0 => game(i, 1, 2, 90.0, 76.0),
            1 => game(i, 2, 1, 82.0, 88.0),
            2 => game(i, 1, 3, 90.0, 76.0),
            3 => game(i, 3, 1, 82.0, 88.0),
            4 => game(i, 2, 3, 84.0, 80.0),
            _ => game(i, 3, 2, 84.0, 80.0),
        }).collect();
        let r = fit(&games, 120 * 86400, 110.0);
        assert!((r.hfa - 4.0).abs() < 0.2, "{}", r.hfa);
        let (h, a) = r.points(1, 2, true);
        assert!((h - a - 10.0).abs() < 1.0, "{}", h - a);
        // Nothing before the first game: average teams.
        assert_eq!(fit(&games, 0, 110.0).points(1, 2, true), (100.0, 100.0));
        let elo = Elo::build(&games);
        assert!(elo.gap(elo.today(1, 2).unwrap(), true) > 100.0);
    }
}
