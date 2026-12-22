//! Outrights. `Season` is the table as it stands, with the rules of its league; `simulate` plays what is left of it
//! thousands of times with the goals the model expects.

use super::goals::outcome;
use super::ratings::RHO;
use super::{scorers, LeagueModel};
use crate::leagues::{Finish, League, Tie};
use crate::sources::fotmob::SeasonInfo;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;

/// How uncertain the attack and the defence of each team are: one draw for each simulated season. Without it seasons look
/// more decided than they are.
const SPREAD: f64 = 0.08;
/// Ratings lean towards the average because single matches are noisy: over a season teams end up this much further apart.
const STRETCH: f64 = 0.05;
/// How much of the points per match made above (or below) what the ratings expected lasts until the end, and how many
/// matches without any it is averaged with.
///
/// The four values come from 45 finished men's seasons, each stopped at five moments: log-loss on the champion from 0.677
/// to 0.601, and 8 final totals out of 10 inside the range shown.
const FORM: f64 = 0.15;
const FORM_PRIOR: f64 = 5.0;

/// Points can go below zero with a deduction.
const LOWEST: i32 = -40;
const TOTALS: usize = 168;

#[derive(Serialize)]
pub struct TeamOutlook {
    pub id: i64,
    pub name: String,
    /// Today's table.
    pub position: usize,
    pub points: i32,
    pub played: i32,
    pub goal_diff: i32,
    pub deducted: i32,
    /// Points the chances of the matches played were worth (xG).
    pub xg_points: Option<f64>,
    /// Matches left in the regular season, and points expected from each.
    pub left: usize,
    pub rate: Option<f64>,
    /// Points at the end of the regular season: average, and the range that holds 8 outcomes out of 10.
    pub exp_points: f64,
    pub low: i32,
    pub high: i32,
    pub avg_position: f64,
    pub p_title: f64,
    pub p_top4: f64,
    pub p_top6: f64,
    pub p_relegation: f64,
}

#[derive(Serialize)]
pub struct Outlook {
    pub league: String,
    pub season: String,
    pub sims: usize,
    /// Matches left in the regular season.
    pub remaining: usize,
    pub relegation_spots: usize,
    /// The team above the relegation places plays to stay up.
    pub relegation_play_off: bool,
    /// The title goes to the winner of the knock-out matches among the first ones.
    pub knockout: Option<u8>,
    pub teams: Vec<TeamOutlook>,
    pub scorers: Vec<scorers::ScorerOutlook>,
}

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Standard normal (Box-Muller).
    pub fn normal(&mut self) -> f64 {
        let u = self.next().max(1e-12);
        let v = self.next();
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
    }
    pub fn poisson(&mut self, l: f64) -> i32 {
        let (lim, mut k, mut p) = ((-l).exp(), 0, 1.0);
        loop {
            p *= self.next();
            if p <= lim {
                return k;
            }
            k += 1;
        }
    }
}

/// Runs `work(share, seed)` on every core and returns the results: `n` simulations split evenly.
pub fn spread<T: Send>(n: usize, work: impl Fn(usize, u64) -> T + Sync) -> Vec<T> {
    let cores = std::thread::available_parallelism().map_or(4, |c| c.get()).min(8);
    let seeds: Vec<u64> = (1..=cores as u64).map(|i| i.wrapping_mul(0x9E37_79B9_7F4A_7C15)).collect();
    super::parallel(&seeds, |seed| work(n.div_ceil(cores), *seed))
}

#[derive(Clone, Copy)]
struct Match {
    utc: i64,
    h: usize,
    a: usize,
    gh: i32,
    ga: i32,
}

#[derive(Clone, Copy, Default)]
struct Row {
    points: i32,
    diff: i32,
    goals: i32,
    played: i32,
}

/// Points, goals and, for the leagues that look at head-to-head, points and goal difference of each team against each other.
#[derive(Clone)]
struct Table {
    rows: Vec<Row>,
    versus: Vec<(i16, i16)>,
}

impl Table {
    fn add(&mut self, h: usize, a: usize, gh: i32, ga: i32) {
        let n = self.rows.len();
        let (ph, pa) = match gh.cmp(&ga) {
            std::cmp::Ordering::Greater => (3, 0),
            std::cmp::Ordering::Equal => (1, 1),
            std::cmp::Ordering::Less => (0, 3),
        };
        for (t, u, p, f, s) in [(h, a, ph, gh, ga), (a, h, pa, ga, gh)] {
            let r = &mut self.rows[t];
            r.points += p;
            r.diff += f - s;
            r.goals += f;
            r.played += 1;
            let v = &mut self.versus[t * n + u];
            v.0 += p as i16;
            v.1 += (f - s) as i16;
        }
    }

    /// Sorts `teams` by points, then head-to-head among all those level if the league uses it, then `rest`.
    fn sort<K: PartialOrd + Copy>(&self, teams: &mut [usize], head_to_head: bool, rest: impl Fn(usize) -> K) {
        let n = self.rows.len();
        let points = |t: usize| self.rows[t].points;
        let mut keys: Vec<(i32, i32, i32, K, Reverse<usize>)> = teams
            .iter()
            .map(|&t| {
                let (mut p, mut d) = (0, 0);
                if head_to_head {
                    for &u in teams.iter().filter(|&&u| u != t && points(u) == points(t)) {
                        let v = self.versus[t * n + u];
                        p += v.0 as i32;
                        d += v.1 as i32;
                    }
                }
                (points(t), p, d, rest(t), Reverse(t))
            })
            .collect();
        keys.sort_unstable_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        teams.iter_mut().zip(keys).for_each(|(t, k)| *t = k.4 .0);
    }
}

#[derive(Clone)]
pub struct Season {
    league: &'static League,
    pub name: String,
    pub ids: Vec<i64>,
    names: Vec<String>,
    deducted: Vec<i32>,
    played: Vec<Match>,
    /// Pairs (home, away) that still have to meet.
    left: Vec<(usize, usize)>,
    /// Greece: matches of the final groups already played.
    groups: HashMap<(usize, usize), (i32, i32)>,
    /// Teams knocked out of the matches for the title.
    out: Vec<bool>,
    /// Teams going straight down.
    pub down: usize,
}

impl Season {
    /// Every league here is a double round-robin, so what is left are the pairs that have not met: postponed matches, which
    /// have no date yet, count too. Knock-out rounds have names instead of numbers and stay out of the table.
    pub fn load(conn: &Connection, league: &'static League, season: &str) -> Season {
        let info: SeasonInfo = conn
            .query_row("SELECT body FROM season_info WHERE league=?1 AND season=?2", params![league.key, season], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut st = conn
            .prepare(
                "SELECT home_id, home, away_id, away, CASE status WHEN 'ft' THEN hg END, CASE status WHEN 'ft' THEN ag END, utc,
                        IFNULL(round GLOB '*[^0-9]*',0), round='bronze'
                 FROM matches WHERE league=?1 AND season=?2 AND status<>'canc' ORDER BY utc",
            )
            .unwrap();
        type Line = (i64, String, i64, String, Option<i32>, Option<i32>, i64, bool, Option<bool>);
        let rows: Vec<Line> = st
            .query_map(params![league.key, season], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)))
            .unwrap()
            .flatten()
            .collect();

        // By name, which is how teams level on everything are listed.
        let teams: HashMap<i64, &str> = rows.iter().filter(|r| !r.7).flat_map(|r| [(r.0, r.1.as_str()), (r.2, r.3.as_str())]).collect();
        let mut teams: Vec<(i64, &str)> = teams.into_iter().collect();
        teams.sort_unstable_by_key(|t| (t.1, t.0));
        let (ids, names): (Vec<i64>, Vec<String>) = teams.into_iter().map(|(id, name)| (id, name.to_string())).unzip();
        let n = ids.len();
        let index = |id: i64| ids.iter().position(|x| *x == id);
        let mut met = vec![false; n * n];
        let (mut played, mut groups, mut out) = (Vec::new(), HashMap::new(), vec![false; n]);
        for r in &rows {
            let (Some(h), Some(a), Some(gh), Some(ga)) = (index(r.0), index(r.2), r.4, r.5) else { continue };
            if r.7 {
                if gh != ga && r.8 != Some(true) {
                    out[if gh > ga { a } else { h }] = true;
                }
            } else if !std::mem::replace(&mut met[h * n + a], true) {
                played.push(Match { utc: r.6, h, a, gh, ga });
            } else {
                groups.insert((h, a), (gh, ga));
            }
        }
        for t in &info.out {
            if let Some(i) = index(*t) {
                out[i] = true;
            }
        }
        let over = rows.iter().filter(|r| !r.7).map(|r| r.6).max().unwrap_or(0) < crate::db::now() - 3 * 86400;
        let left = pairs(n).filter(|(h, a)| !over && !met[h * n + a]).collect();
        let deducted = ids.iter().map(|t| info.deductions.get(t).copied().unwrap_or(0)).collect();
        let down = info.down.filter(|_| league.finish != Finish::Groups).unwrap_or(league.spots as usize);
        Season { league, name: season.into(), ids, names, deducted, played, left, groups, out, down }
    }

    /// The same season as it was at a past moment.
    pub fn at(mut self, t: i64) -> Season {
        let (before, after): (Vec<Match>, Vec<Match>) = self.played.iter().partition(|m| m.utc < t);
        self.left.extend(after.iter().map(|m| (m.h, m.a)));
        self.played = before;
        if !after.is_empty() {
            self.groups.clear();
            self.out.fill(false);
        }
        self
    }

    fn table(&self) -> Table {
        let n = self.ids.len();
        let mut t = Table { rows: self.deducted.iter().map(|d| Row { points: *d, ..Row::default() }).collect(), versus: vec![(0, 0); n * n] };
        self.played.iter().for_each(|m| t.add(m.h, m.a, m.gh, m.ga));
        t
    }

    /// Order at the end of the regular season. While it lasts goal difference comes first everywhere, since most pairs have
    /// not met twice.
    fn sort(&self, t: &Table, order: &mut [usize], finished: bool, lots: &[f64]) {
        let head_to_head = finished && self.league.tie != Tie::GoalDifference;
        t.sort(order, head_to_head, |i| (t.rows[i].diff, t.rows[i].goals, lots.get(i).copied().unwrap_or(0.0)));
    }

    /// Serie A: level on points for the title or for the last safe place means one more match.
    fn play_offs(&self, t: &Table, order: &mut [usize], rng: &mut Rng) {
        let first_down = order.len().saturating_sub(self.down);
        for j in [1, first_down] {
            if j > 0 && j < order.len() && t.rows[order[j - 1]].points == t.rows[order[j]].points && rng.next() < 0.5 {
                order.swap(j - 1, j);
            }
        }
    }

    /// Greece: groups of four, four and six teams (the middle one with half of the points) play each other twice more.
    /// `play` gives the score of a match, `None` if it has not been played.
    fn groups(&self, t: &mut Table, order: &mut [usize], mut play: impl FnMut(usize, usize) -> Option<(i32, i32)>) {
        let mut place = vec![0i32; order.len()];
        order.iter().enumerate().for_each(|(p, &i)| place[i] = p as i32);
        for (from, to) in [(0, 4), (4, 8), (8, order.len())] {
            let group = &mut order[from.min(place.len())..to.min(place.len())];
            if from == 4 {
                group.iter().for_each(|&i| t.rows[i].points = (t.rows[i].points + 1).div_euclid(2));
            }
            for (i, j) in pairs(group.len()) {
                if let Some((gh, ga)) = play(group[i], group[j]) {
                    t.add(group[i], group[j], gh, ga);
                }
            }
            t.sort(group, true, |i| -place[i]);
        }
    }

    /// Today's table, first to last.
    fn standing(&self) -> (Table, Vec<usize>) {
        let mut t = self.table();
        let mut order: Vec<usize> = (0..self.ids.len()).collect();
        self.sort(&t, &mut order, self.left.is_empty(), &[]);
        if self.league.finish == Finish::Groups && !self.groups.is_empty() {
            self.groups(&mut t, &mut order, |h, a| self.groups.get(&(h, a)).copied());
        }
        (t, order)
    }

    /// Team, points and matches played, first to last.
    pub fn positions(&self) -> Vec<(i64, i32, i32)> {
        let (t, order) = self.standing();
        order.iter().map(|&i| (self.ids[i], t.rows[i].points, t.rows[i].played)).collect()
    }

    /// Expected goals of every possible match (home team by row): what the ratings say, stretched around the average, plus
    /// what is left of the form shown so far.
    fn expected(&self, base: impl Fn(i64, i64) -> (f64, f64)) -> Vec<(f64, f64)> {
        let n = self.ids.len();
        let mut l = vec![(0.0, 0.0); n * n];
        let (mut mh, mut ma) = (0.0, 0.0);
        for (h, a) in pairs(n) {
            let (x, y) = base(self.ids[h], self.ids[a]);
            l[h * n + a] = (x.ln(), y.ln());
            mh += x.ln();
            ma += y.ln();
        }
        let c = (n * n.saturating_sub(1)).max(1) as f64;
        let stretch = |x: f64, m: f64| m / c + (x - m / c) * (1.0 + STRETCH);
        l.iter_mut().for_each(|v| *v = (stretch(v.0, mh), stretch(v.1, ma)));

        let mut extra = vec![0.0; n];
        let mut count = vec![0.0; n];
        for m in &self.played {
            let (x, y) = l[m.h * n + m.a];
            let (ph, pa) = outcome(x.exp(), y.exp(), RHO).points();
            let (sh, sa) = if m.gh > m.ga { (3.0, 0.0) } else if m.gh == m.ga { (1.0, 1.0) } else { (0.0, 3.0) };
            extra[m.h] += sh - ph;
            extra[m.a] += sa - pa;
            count[m.h] += 1.0;
            count[m.a] += 1.0;
        }
        let mut form: Vec<f64> = extra.iter().zip(&count).map(|(e, c)| FORM * e / (c + FORM_PRIOR)).collect();
        let mean = form.iter().sum::<f64>() / n.max(1) as f64;
        form.iter_mut().for_each(|f| *f -= mean);
        for (h, a) in pairs(n) {
            let v = &mut l[h * n + a];
            *v = ((v.0 + form[h] - form[a]).exp(), (v.1 + form[a] - form[h]).exp());
        }
        l
    }

    fn simulate(&self, expected: &[(f64, f64)], sims: usize) -> Tally {
        let n = self.ids.len();
        let start = self.table();
        let seeds = match self.league.finish {
            Finish::Knockout(k) => bracket(k as usize),
            _ => Vec::new(),
        };
        let shares = spread(sims, |share, seed| {
            let mut rng = Rng(seed);
            let mut tally = Tally::new(n);
            let (mut att, mut def, mut lots) = (vec![1.0; n], vec![1.0; n], vec![0.0; n]);
            let mut place = vec![0usize; n];
            for _ in 0..share {
                for i in 0..n {
                    att[i] = (SPREAD * rng.normal()).exp();
                    def[i] = (SPREAD * rng.normal()).exp();
                    lots[i] = rng.next();
                }
                let goals = |h: usize, a: usize| {
                    let (l, m) = expected[h * n + a];
                    (l * att[h] * def[a], m * att[a] * def[h])
                };
                let mut t = start.clone();
                for &(h, a) in &self.left {
                    let (l, m) = goals(h, a);
                    t.add(h, a, rng.poisson(l), rng.poisson(m));
                }
                for (sum, r) in tally.totals.iter_mut().zip(&t.rows) {
                    sum[(r.points - LOWEST).clamp(0, TOTALS as i32 - 1) as usize] += 1;
                }
                let mut order: Vec<usize> = (0..n).collect();
                self.sort(&t, &mut order, true, &lots);
                if self.league.tie == Tie::PlayOff {
                    self.play_offs(&t, &mut order, &mut rng);
                }
                if self.league.finish == Finish::Groups {
                    self.groups(&mut t, &mut order, |h, a| {
                        Some(self.groups.get(&(h, a)).copied().unwrap_or_else(|| {
                            let (l, m) = goals(h, a);
                            (rng.poisson(l), rng.poisson(m))
                        }))
                    });
                }
                order.iter().enumerate().for_each(|(p, &i)| {
                    place[i] = p;
                    tally.places[i * n + p] += 1;
                });

                let mut round: Vec<usize> = seeds.iter().filter_map(|&s| order.get(s).copied()).collect();
                while round.len() > 1 {
                    let last = round.len() == 2;
                    round = round
                        .chunks(2)
                        .map(|p| {
                            let &[x, y] = p else { return p[0] };
                            if self.out[x] != self.out[y] {
                                return if self.out[x] { y } else { x };
                            }
                            // The better placed team plays at home, the final is on neutral ground.
                            let (h, a) = if place[x] < place[y] { (x, y) } else { (y, x) };
                            let ((l, m), (m2, l2)) = (goals(h, a), goals(a, h));
                            let (l, m) = if last { ((l * l2).sqrt(), (m * m2).sqrt()) } else { (l, m) };
                            let (mut gh, mut ga) = (rng.poisson(l), rng.poisson(m));
                            if gh == ga {
                                gh += rng.poisson(l / 3.0);
                                ga += rng.poisson(m / 3.0);
                            }
                            if gh > ga || (gh == ga && rng.next() < 0.5) { h } else { a }
                        })
                        .collect();
                }
                if let Some(&w) = round.first().or(order.first()) {
                    tally.title[w] += 1;
                }
            }
            tally
        });
        shares.into_iter().fold(Tally::new(n), Tally::merge)
    }
}

/// Every ordered pair of `n` teams.
fn pairs(n: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..n * n).map(move |i| (i / n, i % n)).filter(|(h, a)| h != a)
}

/// Places of a knock-out draw where the best two can only meet in the final: 1-8, 4-5, 2-7, 3-6.
fn bracket(n: usize) -> Vec<usize> {
    let mut v = vec![0];
    while v.len() < n {
        let m = v.len() * 2;
        v = v.iter().flat_map(|&s| [s, m - 1 - s]).collect();
    }
    v
}

struct Tally {
    title: Vec<u32>,
    /// How many times team `i` finished in place `p`: `places[i * n + p]`.
    places: Vec<u32>,
    /// How many times each team ended the regular season on each total of points.
    totals: Vec<[u32; TOTALS]>,
}

impl Tally {
    fn new(n: usize) -> Tally {
        Tally { title: vec![0; n], places: vec![0; n * n], totals: vec![[0; TOTALS]; n] }
    }
    fn merge(mut self, o: Tally) -> Tally {
        let add = |a: &mut [u32], b: &[u32]| a.iter_mut().zip(b).for_each(|(x, y)| *x += y);
        add(&mut self.title, &o.title);
        add(&mut self.places, &o.places);
        self.totals.iter_mut().zip(&o.totals).for_each(|(a, b)| add(a, b));
        self
    }
    fn sims(&self) -> f64 {
        self.title.iter().sum::<u32>().max(1) as f64
    }
    fn title(&self, i: usize) -> f64 {
        self.title[i] as f64 / self.sims()
    }
    /// How often team `i` finishes in one of the places `from..to`.
    fn within(&self, i: usize, from: usize, to: usize) -> f64 {
        let n = self.title.len();
        let row = &self.places[i * n..(i + 1) * n];
        row[from.min(n)..to.min(n)].iter().sum::<u32>() as f64 / self.sims()
    }
    fn place(&self, i: usize) -> f64 {
        let n = self.title.len();
        self.places[i * n..(i + 1) * n].iter().enumerate().map(|(p, c)| (p + 1) as f64 * *c as f64).sum::<f64>() / self.sims()
    }
    fn relegation(&self, i: usize, down: usize, play_off: f64) -> f64 {
        let safe = self.title.len().saturating_sub(down);
        self.within(i, safe, safe + down) + play_off * self.within(i, safe.saturating_sub(1), safe)
    }
    fn points(&self, i: usize) -> f64 {
        self.totals[i].iter().enumerate().map(|(k, c)| (k as i32 + LOWEST) as f64 * *c as f64).sum::<f64>() / self.sims()
    }
    /// Total of points reached or missed with probability `q`.
    fn quantile(&self, i: usize, q: f64) -> i32 {
        let mut c = 0;
        let k = self.totals[i].iter().position(|n| {
            c += n;
            c as f64 >= q * self.sims()
        });
        k.unwrap_or(0) as i32 + LOWEST
    }
}

/// What the simulation needs, read from the archive in one go: the simulation itself then runs without holding it.
pub struct Plan<'a> {
    lm: &'a LeagueModel,
    season: Season,
    scorers: Vec<scorers::Candidate>,
}

impl<'a> Plan<'a> {
    pub fn load(conn: &Connection, lm: &'a LeagueModel) -> Plan<'a> {
        let name = conn
            .query_row("SELECT season FROM matches WHERE league=?1 ORDER BY utc DESC LIMIT 1", params![lm.league.key], |r| r.get::<_, String>(0))
            .unwrap_or_else(|_| crate::leagues::season_for(lm.league));
        let scorers = scorers::candidates(conn, lm.league, &name);
        Plan { lm, season: Season::load(conn, lm.league, &name), scorers }
    }

    pub fn run(self, sims: usize) -> Outlook {
        let (s, lm) = (&self.season, self.lm);
        let n = s.ids.len();
        let expected = s.expected(|h, a| {
            let b = lm.base(&lm.now, h, a);
            (b.home, b.away)
        });
        let tally = s.simulate(&expected, sims);
        let (table, order) = s.standing();
        let mut left = vec![0; n];
        for &(h, a) in &s.left {
            left[h] += 1;
            left[a] += 1;
        }
        let worth = s.xg_points(lm);
        let team = |(p, &i): (usize, &usize)| {
            let row = table.rows[i];
            let exp = tally.points(i);
            TeamOutlook {
                id: s.ids[i], name: s.names[i].clone(), position: p + 1, points: row.points, played: row.played, goal_diff: row.diff,
                deducted: -s.deducted[i], xg_points: worth[i], left: left[i],
                rate: (left[i] > 0).then(|| (exp - row.points as f64) / left[i] as f64),
                exp_points: exp, low: tally.quantile(i, 0.1), high: tally.quantile(i, 0.9), avg_position: tally.place(i),
                p_title: tally.title(i), p_top4: tally.within(i, 0, 4), p_top6: tally.within(i, 0, 6),
                p_relegation: tally.relegation(i, s.down, lm.league.play_off_loss),
            }
        };
        let left_of = |id: i64| s.ids.iter().position(|t| *t == id).map_or(0, |i| left[i]);
        Outlook {
            league: lm.league.name.into(), season: s.name.clone(), sims, remaining: s.left.len(), relegation_spots: s.down,
            relegation_play_off: lm.league.play_off_loss > 0.0,
            knockout: match lm.league.finish { Finish::Knockout(k) => Some(k), _ => None },
            teams: order.iter().enumerate().map(team).collect(),
            scorers: scorers::forecast(&self.scorers, left_of),
        }
    }
}

impl Season {
    /// Points the chances of the matches played were worth: average points of a match with those expected goals. Only where
    /// most matches have xG, scaled up to all of them.
    fn xg_points(&self, lm: &LeagueModel) -> Vec<Option<f64>> {
        let xg: HashMap<(i64, i64), (f64, f64)> = lm.xg.iter().map(|o| ((o.t, o.h), (o.gh, o.ga))).collect();
        let mut sum = vec![(0.0, 0.0, 0.0); self.ids.len()];
        for m in &self.played {
            sum[m.h].2 += 1.0;
            sum[m.a].2 += 1.0;
            let Some(&(x, y)) = xg.get(&(m.utc, self.ids[m.h])) else { continue };
            let (ph, pa) = outcome(x.max(0.05), y.max(0.05), RHO).points();
            for (i, p) in [(m.h, ph), (m.a, pa)] {
                sum[i].0 += p;
                sum[i].1 += 1.0;
            }
        }
        sum.iter().map(|&(p, with, all)| (all > 0.0 && with >= 0.7 * all).then(|| p * all / with)).collect()
    }
}

/// How the simulation would have done on the finished seasons of an archive, stopped at five moments of each.
#[derive(Default, Clone, Copy)]
pub struct Check {
    pub seasons: f64,
    pub title: f64,
    pub brier: f64,
    pub teams: f64,
    pub top4: f64,
    pub relegation: f64,
    pub inside: f64,
    /// How often the leader wins, forecast and real.
    pub leader: (f64, f64),
}

impl std::ops::Add for Check {
    type Output = Check;
    fn add(self, o: Check) -> Check {
        Check {
            seasons: self.seasons + o.seasons, title: self.title + o.title, brier: self.brier + o.brier, teams: self.teams + o.teams,
            top4: self.top4 + o.top4, relegation: self.relegation + o.relegation, inside: self.inside + o.inside,
            leader: (self.leader.0 + o.leader.0, self.leader.1 + o.leader.1),
        }
    }
}

pub const MOMENTS: [f64; 5] = [0.10, 0.25, 0.42, 0.60, 0.80];

pub fn check(conn: &Connection, lm: &LeagueModel) -> Vec<[Check; 5]> {
    let mut names: Vec<String> = lm.seasons.keys().cloned().collect();
    names.sort_unstable();
    // The first season only tells who was promoted in the next.
    let seasons = names.iter().skip(1).map(|name| Season::load(conn, lm.league, name));
    seasons
        .filter(|s| s.left.is_empty() && !s.played.is_empty() && (s.groups.is_empty() || s.league.finish == Finish::Groups))
        .map(|s| {
            let n = s.ids.len();
            let order = s.standing().1;
            // The total of the regular season, which in Greece is not the final one.
            let totals = s.table();
            let champion = match s.league.finish {
                Finish::Knockout(k) => order.iter().take(k as usize).copied().find(|&i| !s.out[i]).unwrap_or(order[0]),
                _ => order[0],
            };
            MOMENTS.map(|f| {
                let t = s.played[(s.played.len() as f64 * f) as usize].utc;
                let then = s.clone().at(t);
                let fits = lm.fit(t, &s.name);
                let expected = then.expected(|h, a| {
                    let b = lm.base(&fits, h, a);
                    (b.home, b.away)
                });
                let y = then.simulate(&expected, 4000);
                let loss = |p: f64, hit: bool| -> f64 {
                    let p = p.clamp(1.0 / 2000.0, 1.0 - 1.0 / 2000.0);
                    -(if hit { p } else { 1.0 - p }).ln()
                };
                let mut c = Check { seasons: 1.0, title: -y.title(champion).max(1.0 / 8000.0).ln(), teams: n as f64, ..Check::default() };
                for (p, &i) in order.iter().enumerate() {
                    c.brier += (y.title(i) - (i == champion) as i32 as f64).powi(2);
                    c.top4 += loss(y.within(i, 0, 4), p < 4);
                    c.relegation += loss(y.relegation(i, s.down, 0.0), p >= n - s.down);
                    let total = totals.rows[i].points;
                    c.inside += (total >= y.quantile(i, 0.1) && total <= y.quantile(i, 0.9)) as i32 as f64;
                }
                let leader = then.standing().1[0];
                c.leader = (y.title(leader), (leader == champion) as i32 as f64);
                c
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db, leagues::by_key};
    use std::path::Path;

    /// A season with these scores already in: (home, away, goals, goals).
    fn season(league: &str, n: usize, scores: &[(usize, usize, i32, i32)]) -> Season {
        Season {
            league: by_key(league).unwrap(), name: "2026/2027".into(), ids: (0..n as i64).collect(), names: vec![String::new(); n], deducted: vec![0; n],
            played: scores.iter().enumerate().map(|(i, &(h, a, gh, ga))| Match { utc: i as i64, h, a, gh, ga }).collect(),
            left: pairs(n).filter(|p| !scores.iter().any(|s| (s.0, s.1) == *p)).collect(),
            groups: HashMap::new(), out: vec![false; n], down: 1,
        }
    }
    fn even(s: &Season) -> Vec<(f64, f64)> {
        s.expected(|_, _| (1.5, 1.2))
    }
    fn ids(s: &Season) -> Vec<i64> {
        s.positions().iter().map(|p| p.0).collect()
    }

    /// Teams 0 and 1 end level: 0 did better in their two matches, 1 has the better goal difference.
    #[test]
    fn level_on_points() {
        let scores = [(0, 1, 1, 0), (1, 0, 0, 0), (0, 2, 1, 0), (2, 0, 1, 0), (1, 2, 4, 0), (2, 1, 0, 4)];
        assert_eq!(ids(&season("premier", 3, &scores)), [1, 0, 2]);
        assert_eq!(ids(&season("laliga", 3, &scores)), [0, 1, 2]);
        // Until everyone has met twice, goal difference comes first there too.
        let s = season("laliga", 3, &scores);
        let mut order = vec![0, 1, 2];
        s.sort(&s.table(), &mut order, false, &[]);
        assert_eq!(order, [1, 0, 2]);
        // Serie A plays one more match for the title: a coin toss here.
        let s = season("seriea", 3, &scores);
        let p = s.simulate(&even(&s), 8000).title(0);
        assert!((p - 0.5).abs() < 0.03, "{p}");
    }

    #[test]
    fn best_two_meet_in_the_final() {
        assert_eq!(bracket(4), [0, 3, 1, 2]);
        assert_eq!(bracket(8), [0, 7, 3, 4, 1, 6, 2, 5]);
    }

    #[test]
    fn the_table_counts() {
        // Six equal teams; the first has won its two matches, the last has lost its own.
        let mut s = season("premier", 6, &[(0, 1, 2, 0), (2, 0, 0, 1), (3, 5, 1, 0), (5, 4, 0, 1)]);
        let y = s.simulate(&even(&s), 8000);
        let all = |f: &dyn Fn(usize) -> f64| (0..6).map(f).sum::<f64>();
        assert!((all(&|i| y.title(i)) - 1.0).abs() < 1e-9);
        assert!((all(&|i| y.within(i, 0, 4)) - 4.0).abs() < 1e-9);
        assert!((all(&|i| y.relegation(i, 1, 0.0)) - 1.0).abs() < 1e-9);
        assert!((1..6).all(|i| y.title(0) > y.title(i) + 0.05), "six points already in the bag");
        assert!(y.relegation(5, 1, 0.0) > y.relegation(0, 1, 0.0) + 0.15);
        assert!(y.quantile(0, 0.1) >= 6 && y.quantile(0, 0.1) < y.quantile(0, 0.9));

        s.deducted[0] = -20;
        assert_eq!(s.positions().last(), Some(&(0, -14, 2)));
        assert!(s.simulate(&even(&s), 8000).title(0) < 0.001);
    }

    #[test]
    fn read_from_the_archive() {
        let c = db::open(Path::new(":memory:")).unwrap();
        let next = db::now() + 86400;
        let add = |id: i64, round: &str, utc: i64, h: i64, a: i64, status: &str, score: Option<(i32, i32)>| {
            c.execute(
                "INSERT INTO matches(id,league,season,round,utc,home_id,home,away_id,away,status,hg,ag) VALUES(?1,'wsl','2026/2027',?2,?3,?4,?4,?5,?5,?6,?7,?8)",
                params![id, round, utc, h, a, status, score.map(|s| s.0), score.map(|s| s.1)],
            )
            .unwrap();
        };
        add(1, "1", 100, 10, 20, "ft", Some((2, 0)));
        add(2, "2", 200, 20, 30, "ft", Some((1, 1)));
        // Called off, with no new date yet: 30-10 has still to be played.
        add(3, "3", 300, 30, 10, "canc", None);
        add(4, "4", next, 20, 10, "sched", None);
        add(5, "semi", 400, 30, 20, "ft", Some((0, 1)));
        c.execute("INSERT INTO season_info VALUES('wsl','2026/2027',?1)", params![r#"{"deductions":{"10":-3},"down":2,"out":[]}"#]).unwrap();
        let s = Season::load(&c, by_key("wsl").unwrap(), "2026/2027");
        assert_eq!((s.left.len(), s.down), (4, 2));
        assert_eq!(s.positions(), [(30, 1, 1), (20, 1, 2), (10, 0, 1)]);
        assert_eq!(s.out, [false, false, true]);

        let then = s.at(200);
        assert_eq!((then.left.len(), then.played.len()), (5, 1));
        assert_eq!(then.out, [false; 3]);
    }

    #[test]
    fn greek_final_groups() {
        // Fourteen teams, every match drawn: 26 points each. The middle group restarts from half of them.
        let scores: Vec<_> = pairs(14).map(|(h, a)| (h, a, 0, 0)).collect();
        let mut s = season("greece", 14, &scores);
        s.groups.insert((0, 1), (1, 0));
        s.groups.insert((13, 12), (1, 0));
        let places = s.positions();
        assert_eq!(places[0], (0, 29, 27));
        assert_eq!((places[4].1, places[7].1), (13, 13));
        assert_eq!(places[8], (13, 29, 27));
        assert_eq!(places.len(), 14);
    }
}
