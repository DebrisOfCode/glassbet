//! Basketball outrights: today's standings and a Monte Carlo simulation of the games left.

use super::basket::{fit, groups_of, phi, standings, BkModel, HALF_LIFE, HALF_LIFE_RECENT};
use super::season::{spread, Rng};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::HashMap;

/// How uncertain the strength of each team is until the end of the season, in points of margin: one draw for each simulated
/// season (injuries, trades, teams resting their stars). With 3 points, 8 final totals out of 10 fell inside the range shown
/// in seven finished seasons of the three leagues (`glassbet --check`); without it, 7.
const SPREAD: f64 = 3.0;

#[derive(Serialize)]
pub struct BkTeamOutlook {
    pub id: i64,
    pub name: String,
    pub group: Option<String>,
    /// Today's place in the group.
    pub position: usize,
    pub wins: i64,
    pub losses: i64,
    /// Wins the points scored and conceded were worth.
    pub worth: Option<f64>,
    /// Games left, and share of them the team is expected to win.
    pub left: usize,
    pub rate: Option<f64>,
    pub exp_wins: f64,
    pub exp_losses: f64,
    /// Range that holds 8 outcomes out of 10.
    pub low: usize,
    pub high: usize,
    pub p_first: f64,
    pub p_best: f64,
    pub p_top: f64,
    pub p_playin: f64,
    pub avg_position: f64,
}

#[derive(Serialize)]
pub struct BkOutlook {
    pub sport: &'static str,
    pub league: String,
    pub season: String,
    pub sims: usize,
    pub remaining: usize,
    pub spots: usize,
    pub playin: usize,
    pub teams: Vec<BkTeamOutlook>,
}

struct Team {
    id: i64,
    wins: i64,
    losses: i64,
    group: usize,
}

/// Standings and games left, read in one go: the simulation then runs without holding the archive.
pub struct Plan<'a> {
    m: &'a BkModel,
    season: String,
    teams: Vec<Team>,
    /// Name of each group, `None` for a single table.
    groups: Vec<Option<String>>,
    /// Home team, away team and expected margin.
    left: Vec<(usize, usize, f64)>,
}

impl<'a> Plan<'a> {
    pub fn load(conn: &Connection, m: &'a BkModel) -> Plan<'a> {
        let season = conn
            .query_row("SELECT season FROM bk_games WHERE league=?1 AND phase='reg' ORDER BY utc DESC LIMIT 1", params![m.league.key], |r| r.get::<_, String>(0))
            .unwrap_or_else(|_| crate::leagues::season_for(m.league));
        let mut st = conn
            .prepare("SELECT home_id, away_id, neutral FROM bk_games WHERE league=?1 AND season=?2 AND phase='reg' AND status IN ('sched','live')")
            .unwrap();
        let left: Vec<(i64, i64, bool)> = st.query_map(params![m.league.key, season], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().flatten().collect();
        let table = standings(conn, m.league.key, &season, i64::MAX);
        Self::new(m, season, table, groups_of(conn, m.league), &left, |h, a, n| {
            let (x, y) = m.base(&m.long, &m.recent, h, a, n);
            x - y
        })
    }

    fn new(m: &'a BkModel, season: String, table: Vec<(i64, i64, i64)>, of: HashMap<i64, String>, left: &[(i64, i64, bool)], margin: impl Fn(i64, i64, bool) -> f64) -> Plan<'a> {
        let mut rows = table;
        for t in left.iter().flat_map(|(h, a, _)| [*h, *a]) {
            if !rows.iter().any(|r| r.0 == t) {
                rows.push((t, 0, 0));
            }
        }
        let mut groups: Vec<Option<String>> = rows.iter().map(|r| of.get(&r.0).cloned()).collect();
        groups.sort();
        groups.dedup();
        let teams: Vec<Team> = rows
            .iter()
            .map(|&(id, wins, losses)| Team { id, wins, losses, group: groups.iter().position(|g| g.as_ref() == of.get(&id)).unwrap_or(0) })
            .collect();
        let index: HashMap<i64, usize> = teams.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        let left = left.iter().map(|&(h, a, n)| (index[&h], index[&a], margin(h, a, n))).collect();
        Plan { m, season, teams, groups, left }
    }

    fn simulate(&self, sims: usize, doubt: f64) -> Tally {
        let n = self.teams.len();
        let sigma = self.m.sigma_margin();
        let shares = spread(sims, |share, seed| {
            let mut rng = Rng(seed);
            let mut tally = Tally::new(n);
            let mut strength = vec![0.0; n];
            let mut order: Vec<usize> = (0..n).collect();
            for _ in 0..share {
                strength.iter_mut().for_each(|s| *s = doubt * rng.normal());
                // Ties are broken by lot.
                let mut wins: Vec<(i64, f64)> = self.teams.iter().map(|t| (t.wins, rng.next())).collect();
                for &(h, a, margin) in &self.left {
                    let home = margin + strength[h] - strength[a] + sigma * rng.normal() > 0.0;
                    wins[if home { h } else { a }].0 += 1;
                }
                order.sort_unstable_by(|&x, &y| wins[y].partial_cmp(&wins[x]).unwrap());
                tally.best[order[0]] += 1;
                let mut next = vec![0usize; self.groups.len()];
                for &i in &order {
                    let p = &mut next[self.teams[i].group];
                    tally.places[i * n + *p] += 1;
                    *p += 1;
                    tally.wins[i][(wins[i].0 as usize).min(GAMES - 1)] += 1;
                }
            }
            tally
        });
        shares.into_iter().fold(Tally::new(n), Tally::merge)
    }

    pub fn run(self, sims: usize) -> BkOutlook {
        let l = self.m.league;
        let tally = self.simulate(sims, SPREAD);
        let mut left = vec![0; self.teams.len()];
        for &(h, a, _) in &self.left {
            left[h] += 1;
            left[a] += 1;
        }
        let (spots, playin) = (l.spots as usize, l.play_in as usize);
        let mut seen = vec![0; self.groups.len()];
        let mut teams: Vec<BkTeamOutlook> = self
            .teams
            .iter()
            .enumerate()
            .map(|(i, t)| {
                seen[t.group] += 1;
                let exp = tally.average(i);
                BkTeamOutlook {
                    id: t.id, name: self.m.names.get(&t.id).cloned().unwrap_or_default(), group: self.groups[t.group].clone(), position: seen[t.group],
                    wins: t.wins, losses: t.losses, worth: self.worth(t), left: left[i], rate: (left[i] > 0).then(|| (exp - t.wins as f64) / left[i] as f64),
                    exp_wins: exp, exp_losses: (t.wins + t.losses) as f64 + left[i] as f64 - exp, low: tally.quantile(i, 0.1), high: tally.quantile(i, 0.9),
                    p_first: tally.within(i, 0, 1), p_best: tally.best[i] as f64 / tally.sims(), p_top: tally.within(i, 0, spots),
                    p_playin: tally.within(i, spots, playin.max(spots)), avg_position: tally.place(i),
                }
            })
            .collect();
        teams.sort_by(|a, b| a.group.cmp(&b.group).then(a.position.cmp(&b.position)));
        BkOutlook { sport: "basket", league: l.name.into(), season: self.season, sims, remaining: self.left.len(), spots, playin, teams }
    }

    /// Wins of an average team with the same average margin: close games are mostly luck.
    fn worth(&self, t: &Team) -> Option<f64> {
        let (mut sum, mut n) = (0.0, 0.0);
        for g in self.m.games.iter().filter(|g| g.season == self.season && g.table && (g.h == t.id || g.a == t.id)) {
            let d = (g.fh - g.fa) as f64;
            sum += if g.h == t.id { d } else { -d };
            n += 1.0;
        }
        (n > 0.0).then(|| n * phi(sum / n / self.m.sigma_margin()))
    }
}

/// More games than any regular season has.
const GAMES: usize = 100;

struct Tally {
    best: Vec<u32>,
    places: Vec<u32>,
    wins: Vec<[u32; GAMES]>,
}

impl Tally {
    fn new(n: usize) -> Tally {
        Tally { best: vec![0; n], places: vec![0; n * n], wins: vec![[0; GAMES]; n] }
    }
    fn merge(mut self, o: Tally) -> Tally {
        let add = |a: &mut [u32], b: &[u32]| a.iter_mut().zip(b).for_each(|(x, y)| *x += y);
        add(&mut self.best, &o.best);
        add(&mut self.places, &o.places);
        self.wins.iter_mut().zip(&o.wins).for_each(|(a, b)| add(a, b));
        self
    }
    fn sims(&self) -> f64 {
        self.best.iter().sum::<u32>().max(1) as f64
    }
    fn row(&self, i: usize) -> &[u32] {
        let n = self.best.len();
        &self.places[i * n..(i + 1) * n]
    }
    fn within(&self, i: usize, from: usize, to: usize) -> f64 {
        let n = self.best.len();
        self.row(i)[from.min(n)..to.min(n)].iter().sum::<u32>() as f64 / self.sims()
    }
    fn place(&self, i: usize) -> f64 {
        self.row(i).iter().enumerate().map(|(p, c)| (p + 1) as f64 * *c as f64).sum::<f64>() / self.sims()
    }
    fn average(&self, i: usize) -> f64 {
        self.wins[i].iter().enumerate().map(|(k, c)| k as f64 * *c as f64).sum::<f64>() / self.sims()
    }
    fn quantile(&self, i: usize, q: f64) -> usize {
        let mut c = 0;
        let k = self.wins[i].iter().position(|n| {
            c += n;
            c as f64 >= q * self.sims()
        });
        k.unwrap_or(0)
    }
}

/// How the simulation would have done on the finished seasons of an archive, stopped at the same moments as football.
#[derive(Default, Clone, Copy)]
pub struct Check {
    pub seasons: f64,
    pub teams: f64,
    pub top: f64,
    pub first: f64,
    pub inside: f64,
    /// Squared error on the share of wins still to come.
    pub error: f64,
}

impl std::ops::Add for Check {
    type Output = Check;
    fn add(self, o: Check) -> Check {
        Check {
            seasons: self.seasons + o.seasons, teams: self.teams + o.teams, top: self.top + o.top, first: self.first + o.first, inside: self.inside + o.inside,
            error: self.error + o.error,
        }
    }
}

pub fn check(conn: &Connection, m: &BkModel, doubt: Option<f64>) -> Vec<[Check; 5]> {
    let current = crate::leagues::season_for(m.league);
    let mut names: Vec<String> = m.games.iter().map(|g| g.season.clone()).filter(|s| *s != current).collect();
    names.dedup();
    let of = groups_of(conn, m.league);
    names
        .iter()
        .map(|name| {
            let games: Vec<_> = m.games.iter().filter(|g| g.season == *name && g.table).collect();
            let table = |before: i64| {
                let mut t: HashMap<i64, (i64, i64)> = HashMap::new();
                for g in &games {
                    let done = (g.t < before) as i64;
                    let won = (g.fh > g.fa) as i64;
                    let (h, a) = (g.h, g.a);
                    let e = t.entry(h).or_default();
                    *e = (e.0 + done * won, e.1 + done * (1 - won));
                    let e = t.entry(a).or_default();
                    *e = (e.0 + done * (1 - won), e.1 + done * won);
                }
                let mut v: Vec<(i64, i64, i64)> = t.into_iter().map(|(k, (w, l))| (k, w, l)).collect();
                v.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
                v
            };
            let end = table(i64::MAX);
            super::season::MOMENTS.map(|f| {
                let at = games[(games.len() as f64 * f) as usize].t;
                let (long, recent) = (fit(&m.games, at, HALF_LIFE), fit(&m.games, at, HALF_LIFE_RECENT));
                let left: Vec<(i64, i64, bool)> = games.iter().filter(|g| g.t >= at).map(|g| (g.h, g.a, g.neutral)).collect();
                let plan = Plan::new(m, name.clone(), table(at), of.clone(), &left, |h, a, n| {
                    let (x, y) = m.base(&long, &recent, h, a, n);
                    x - y
                });
                let y = plan.simulate(4000, doubt.unwrap_or(SPREAD));
                let mut place = vec![0; plan.groups.len()];
                let mut c = Check { seasons: 1.0, ..Check::default() };
                let loss = |p: f64, hit: bool| -> f64 {
                    let p = p.clamp(1.0 / 2000.0, 1.0 - 1.0 / 2000.0);
                    -(if hit { p } else { 1.0 - p }).ln()
                };
                for (id, wins, _) in &end {
                    let i = plan.teams.iter().position(|t| t.id == *id).unwrap();
                    let t = &plan.teams[i];
                    let p = place[t.group];
                    place[t.group] += 1;
                    let n = plan.left.iter().filter(|g| g.0 == i || g.1 == i).count().max(1) as f64;
                    c.teams += 1.0;
                    c.top += loss(y.within(i, 0, m.league.spots as usize), p < m.league.spots as usize);
                    c.first += loss(y.within(i, 0, 1), p == 0);
                    c.inside += (*wins as usize >= y.quantile(i, 0.1) && *wins as usize <= y.quantile(i, 0.9)) as i32 as f64;
                    c.error += ((y.average(i) - *wins as f64) / n).powi(2);
                }
                c
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::model::basket;
    use crate::{db, leagues};
    use rusqlite::params;
    use std::path::Path;

    #[test]
    fn standings_count() {
        let c = db::open(Path::new(":memory:")).unwrap();
        let season = leagues::season_for(leagues::by_key("euroleague").unwrap());
        // Twelve equal teams, two rounds to go; team 0 has won every game so far.
        let mut id = 0;
        for h in 0..12i64 {
            for a in (0..12i64).filter(|a| *a != h) {
                id += 1;
                let last = (h + a) % 11 < 2;
                let (x, y) = if h == 0 || (a != 0 && (h + a) % 2 == 0) { (81, 80) } else { (80, 81) };
                c.execute(
                    "INSERT INTO bk_games(id,league,season,utc,home_id,home,away_id,away,status,hs,as_,phase) VALUES(?1,'euroleague',?2,?3,?4,'h',?5,'a',?6,?7,?8,'reg')",
                    params![id, season, if last { db::now() + 86400 } else { db::now() - 86400 * id }, h, a, if last { "sched" } else { "ft" }, (!last).then_some(x), (!last).then_some(y)],
                )
                .unwrap();
            }
        }
        let m = basket::build(&c, leagues::by_key("euroleague").unwrap());
        let o = super::Plan::load(&c, &m).run(4000);
        assert_eq!(o.teams.len(), 12);
        let sum = |f: fn(&super::BkTeamOutlook) -> f64| o.teams.iter().map(f).sum::<f64>();
        assert!((sum(|t| t.p_first) - 1.0).abs() < 1e-9);
        assert!((sum(|t| t.p_top) - o.spots as f64).abs() < 1e-9);
        assert!((sum(|t| t.p_playin) - (o.playin - o.spots) as f64).abs() < 1e-9);
        let games = sum(|t| t.exp_wins + t.exp_losses);
        assert!((games - 2.0 * 132.0).abs() < 1e-6, "{games}");
        let first = &o.teams[0];
        assert_eq!((first.id, first.position, first.losses), (0, 1, 0));
        assert!(first.p_first > 0.8, "{}", first.p_first);
        // It won them all by a point: worth little more than half.
        assert!(first.worth.unwrap() < first.wins as f64 * 0.6);
    }
}
