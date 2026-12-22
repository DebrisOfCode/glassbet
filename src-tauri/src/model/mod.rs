//! Forecast models. `LeagueModel` collects the data of a league once (goals, xG, past odds, statistics, Elo) and is reused
//! until the data changes.

pub mod analysis;
pub mod backtest;
pub mod basket;
pub mod bets;
pub mod bk_season;
pub mod elo;
pub mod extra;
pub mod goals;
pub mod players;
pub mod ratings;
pub mod scorers;
pub mod season;

use crate::leagues::{self, League};
use crate::sources::teams;
use ratings::{Obs, Ratings};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Half-life of the weight of past matches (days). Odds already look at the whole history, so the last ones are enough.
pub const HALF_LIFE_GOALS: f64 = 240.0;
pub const HALF_LIFE_XG: f64 = 200.0;
pub const HALF_LIFE_ODDS: f64 = 75.0;
pub const HALF_LIFE_STATS: f64 = 150.0;

/// Largest weight of xG against goals, and of past odds against the two together. Chosen on past seasons: with past odds the
/// 1X2 log-loss goes from 0.977 to 0.969 (7,120 matches) and the error on the points still to play for falls by 6%.
const XG_WEIGHT: f64 = 0.65;
const ODDS_WEIGHT: f64 = 0.8;

#[derive(Clone)]
pub struct TeamStat {
    pub t: i64,
    pub team: i64,
    pub home: bool,
    pub corners_for: Option<f64>,
    pub corners_against: Option<f64>,
    pub corners_for_1h: Option<f64>,
    pub yellow: Option<f64>,
    pub red: Option<f64>,
    pub yellow_opp: Option<f64>,
    /// Penalties won; `None` if neither the shots nor the goals of the match are known.
    pub pens_for: Option<f64>,
}

/// Runs `work` on every item, spread over the cores, and gives the results back in order.
pub fn parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let cores = std::thread::available_parallelism().map_or(4, |c| c.get()).min(8);
    let share = items.len().div_ceil(cores).max(1);
    std::thread::scope(|s| {
        let parts: Vec<_> = items.chunks(share).map(|part| s.spawn(|| part.iter().map(&work).collect::<Vec<R>>())).collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    })
}

/// The main numbers of a forecast, for the list of matches.
#[derive(Serialize, Default)]
pub struct Quick {
    pub p1: f64,
    /// Draw; in basketball, overtime.
    pub px: f64,
    pub p2: f64,
    pub over25: Option<f64>,
    /// Both teams score.
    pub gg: Option<f64>,
    /// Basketball: expected margin and total.
    pub margin: Option<f64>,
    pub total: Option<f64>,
    /// Market odds are part of it.
    pub market: bool,
}

/// Has a match started long enough ago to be looked at as it was before kick-off?
fn is_past(status: &str, utc: i64) -> bool {
    status == "ft" || utc < crate::db::now() - 3 * 3600
}

/// Strength of the teams at a given moment, from the three points of view.
#[derive(Clone, Default)]
pub struct Fits {
    pub goals: Ratings,
    pub xg: Ratings,
    pub odds: Ratings,
}

/// Expected goals of a match before context, and how much xG and past odds weigh in them.
#[derive(Clone, Copy)]
pub struct Base {
    pub home: f64,
    pub away: f64,
    pub xg_weight: f64,
    pub odds_weight: f64,
}

pub struct LeagueModel {
    pub league: &'static League,
    pub version: String,
    pub goals: Vec<Obs>,
    pub xg: Vec<Obs>,
    /// Goals implied by the closing odds of past matches.
    pub odds: Vec<Obs>,
    /// Teams of every season (to tell the promoted ones).
    pub seasons: HashMap<String, HashSet<i64>>,
    pub stats: Vec<TeamStat>,
    pub elo: elo::Elo,
    pub fd_name: HashMap<i64, String>,
    /// Share of the goals scored in the first half.
    pub first_half_share: f64,
    /// Share of the goals by band: 1-15, 16-30, 31-45+, 46-60, 61-75, 76-90+.
    pub minute_bands: [f64; 6],
    pub pen_rate: f64,
    pub red_rate: f64,
    pub yellow_rate: f64,
    pub corner_dispersion: f64,
    pub card_dispersion: f64,
    /// Strength as of today.
    pub now: Fits,
}

pub fn version(conn: &Connection, league: &League) -> String {
    let a: String = conn
        .query_row(
            "SELECT COUNT(*) || '-' || IFNULL(MAX(details_at),0) || '-' || IFNULL(SUM(hg),0) FROM matches WHERE league=?1",
            params![league.key],
            |r| r.get(0),
        )
        .unwrap_or_default();
    let b: i64 = conn
        .query_row("SELECT COUNT(*) FROM fd WHERE div=?1", params![league.fd], |r| r.get(0))
        .unwrap_or(0);
    let c: String = conn
        .query_row("SELECT COUNT(o1) || '-' || IFNULL(MAX(fetched_at),0) FROM espn_odds WHERE league=?1", params![league.key], |r| r.get(0))
        .unwrap_or_default();
    let d = crate::db::get_setting(conn, &format!("ext_rev:{}", league.key)).unwrap_or_default();
    format!("{a}-{b}-{c}-{d}")
}

/// A match in the football-data.co.uk archive. Besides score and odds it has statistics and, from 2026/27, xG: the same
/// numbers as FotMob, so they stand in until FotMob gives the details.
#[derive(Clone, Copy)]
struct FdGame {
    corners: (Option<f64>, Option<f64>),
    yellow: (Option<f64>, Option<f64>),
    red: (Option<f64>, Option<f64>),
    half: (Option<f64>, Option<f64>),
    xg: (Option<f64>, Option<f64>),
    /// Goals implied by the closing odds.
    odds: Option<(f64, f64)>,
}

/// Promoted teams of a season: those missing from the season before in the same league.
pub fn priors(seasons: &HashMap<String, HashSet<i64>>, season: &str) -> HashMap<i64, (f64, f64)> {
    let mut p = HashMap::new();
    let (Some(cur), Some(prev)) = (seasons.get(season), leagues::previous(season).and_then(|s| seasons.get(&s))) else {
        return p;
    };
    for t in cur {
        if !prev.contains(t) {
            p.insert(*t, (0.85, 1.15));
        }
    }
    p
}

fn mean_var(v: &[f64]) -> (f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0);
    }
    let m = v.iter().sum::<f64>() / v.len() as f64;
    (m, v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64)
}

pub fn build(conn: &Connection, league: &'static League) -> LeagueModel {
    let version = version(conn, league);
    let now = crate::db::now();

    // --- Understat as a reserve of xG, matched by day and home team.
    let mut us_xg: HashMap<(i64, i64), (f64, f64)> = HashMap::new();
    if let Some(us) = league.understat {
        let map = teams::map(conn, "understat");
        let mut st = conn
            .prepare("SELECT utc, home, xg_h, xg_a FROM us_matches WHERE league=?1 AND xg_h IS NOT NULL")
            .unwrap();
        for row in st
            .query_map(params![us], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?)))
            .unwrap()
            .flatten()
        {
            if let Some(&tid) = map.get(&row.1) {
                us_xg.insert((row.0 / 86400, tid), (row.2, row.3));
            }
        }
    }

    // --- football-data.co.uk: results for the Elo and, by day and home team, everything else.
    let mut games = Vec::new();
    let mut fd: HashMap<(i64, i64), FdGame> = HashMap::new();
    let fd_ids = teams::map(conn, "fdcouk");
    if !league.fd.is_empty() {
        let mut st = conn.prepare("SELECT date, home, away, row FROM fd WHERE div=?1 AND season<>'fixtures'").unwrap();
        for (date, home, away, row) in st
            .query_map(params![league.fd], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
            .unwrap()
            .flatten()
        {
            let v: serde_json::Value = serde_json::from_str(&row).unwrap_or_default();
            let g = |k: &str| v[k].as_str().and_then(|s| s.parse::<f64>().ok());
            let (Some(gh), Some(ga)) = (g("FTHG"), g("FTAG")) else { continue };
            let Some(day) = chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").ok().map(|d| d.and_hms_opt(12, 0, 0).unwrap().and_utc().timestamp() / 86400) else { continue };
            if let Some(&tid) = fd_ids.get(&home) {
                fd.insert((day, tid), FdGame {
                    corners: (g("HC"), g("AC")), yellow: (g("HY"), g("AY")), red: (g("HR"), g("AR")), half: (g("HTHG"), g("HTAG")), xg: (g("HxG"), g("AxG")),
                    odds: analysis::closing(&v).map(|(p, over)| goals::implied_lambdas(p, over, ratings::RHO)),
                });
            }
            games.push(elo::Game { day, home, away, gh: gh as i32, ga: ga as i32 });
        }
    }
    // An evening match can fall on the next day in UTC.
    let fd_game = |t: i64, h: i64| [0, -1, 1].iter().find_map(|d| fd.get(&(t / 86400 + d, h)).copied());
    // Where football-data.co.uk has nothing, the last odds ESPN showed before kick-off.
    let espn = analysis::espn_closing(conn, league);

    let mut goals = Vec::new();
    let mut xg = Vec::new();
    let mut odds = Vec::new();
    // First-half goals and all goals, where both are known.
    let (mut half_goals, mut half_of) = (0.0, 0.0);
    let mut seasons: HashMap<String, HashSet<i64>> = HashMap::new();
    {
        let mut st = conn
            .prepare(
                "SELECT m.utc, m.home_id, m.away_id, CASE m.status WHEN 'ft' THEN m.hg END, CASE m.status WHEN 'ft' THEN m.ag END,
                        i.xg_h, i.xg_a, m.season, i.ht_hg+i.ht_ag, m.id
                 FROM matches m LEFT JOIN match_info i ON i.match_id=m.id
                 WHERE m.league=?1 ORDER BY m.utc",
            )
            .unwrap();
        let rows = st
            .query_map(params![league.key], |r| {
                Ok((
                    r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?, r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<f64>>(5)?, r.get::<_, Option<f64>>(6)?, r.get::<_, String>(7)?, r.get::<_, Option<i64>>(8)?, r.get::<_, i64>(9)?,
                ))
            })
            .unwrap();
        for (t, h, a, hg, ag, xh, xa, season, half, id) in rows.flatten() {
            let s = seasons.entry(season).or_default();
            s.insert(h);
            s.insert(a);
            let (Some(hg), Some(ag)) = (hg, ag) else { continue };
            if t > now {
                continue;
            }
            goals.push(Obs { t, h, a, gh: hg as f64, ga: ag as f64 });
            let other = fd_game(t, h);
            if let Some(n) = half.map(|n| n as f64).or_else(|| other.and_then(|g| Some(g.half.0? + g.half.1?))) {
                half_goals += n;
                half_of += (hg + ag) as f64;
            }
            let x = match (xh, xa) {
                (Some(xh), Some(xa)) => Some((xh, xa)),
                _ => us_xg.get(&(t / 86400, h)).or_else(|| us_xg.get(&(t / 86400 - 1, h))).copied().or_else(|| other.and_then(|g| g.xg.0.zip(g.xg.1))),
            };
            if let Some((gh, ga)) = x {
                xg.push(Obs { t, h, a, gh, ga });
            }
            if let Some((gh, ga)) = other.and_then(|g| g.odds).or_else(|| espn.get(&id).copied()) {
                odds.push(Obs { t, h, a, gh, ga });
            }
        }
    }

    // --- Statistics per team (corners, cards, penalties), match by match.
    let mut stats = Vec::new();
    {
        let mut st = conn
            .prepare(
                "SELECT m.id, m.utc, m.home_id, m.away_id,
                   MAX(CASE WHEN s.key='corners' AND s.period='All' THEN s.home END),
                   MAX(CASE WHEN s.key='corners' AND s.period='All' THEN s.away END),
                   MAX(CASE WHEN s.key='corners' AND s.period='FirstHalf' THEN s.home END),
                   MAX(CASE WHEN s.key='corners' AND s.period='FirstHalf' THEN s.away END),
                   MAX(CASE WHEN s.key='yellow_cards' AND s.period='All' THEN s.home END),
                   MAX(CASE WHEN s.key='yellow_cards' AND s.period='All' THEN s.away END),
                   MAX(CASE WHEN s.key='red_cards' AND s.period='All' THEN s.home END),
                   MAX(CASE WHEN s.key='red_cards' AND s.period='All' THEN s.away END),
                   (SELECT SUM(x.situation='Penalty' AND x.team_id=m.home_id) FROM shots x WHERE x.match_id=m.id),
                   (SELECT SUM(x.situation='Penalty' AND x.team_id=m.away_id) FROM shots x WHERE x.match_id=m.id),
                   (SELECT SUM(e.kind='Goal' AND e.is_penalty=1 AND e.is_home=1) FROM events e WHERE e.match_id=m.id),
                   (SELECT SUM(e.kind='Goal' AND e.is_penalty=1 AND e.is_home=0) FROM events e WHERE e.match_id=m.id)
                 FROM matches m LEFT JOIN stats s ON s.match_id=m.id
                 WHERE m.league=?1 AND m.status='ft' GROUP BY m.id",
            )
            .unwrap();
        let rows = st
            .query_map(params![league.key], |r| {
                let f = |i| r.get::<_, Option<f64>>(i);
                Ok((r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?,
                    [f(4)?, f(5)?, f(6)?, f(7)?, f(8)?, f(9)?, f(10)?, f(11)?], [f(12)?, f(13)?, f(14)?, f(15)?]))
            })
            .unwrap();
        for (t, h, a, mut s, p) in rows.flatten() {
            if s[0].is_none() && s[4].is_none() {
                let Some(g) = fd_game(t, h).filter(|g| g.corners.0.is_some()) else { continue };
                (s[0], s[1]) = g.corners;
                (s[4], s[5]) = g.yellow;
                (s[6], s[7]) = g.red;
            }
            // Sources leave red cards out when there are none.
            let red = |v: Option<f64>| v.or(Some(0.0));
            // Without the shot map: penalty goals / 0.77 scored.
            let pens = |i: usize| p[i].or(p[i + 2].map(|n| n / 0.77));
            stats.push(TeamStat {
                t, team: h, home: true, corners_for: s[0], corners_against: s[1], corners_for_1h: s[2],
                yellow: s[4], red: red(s[6]), yellow_opp: s[5], pens_for: pens(0),
            });
            stats.push(TeamStat {
                t, team: a, home: false, corners_for: s[1], corners_against: s[0], corners_for_1h: s[3],
                yellow: s[5], red: red(s[7]), yellow_opp: s[4], pens_for: pens(1),
            });
        }
    }

    // --- League parameters.
    let first_half_share = Some(half_goals / half_of).filter(|s: &f64| *s > 0.3 && *s < 0.6).unwrap_or(0.45);

    let mut bands = [1.0f64; 6];
    {
        let mut st = conn
            .prepare(
                "SELECT e.minute, e.idx, (SELECT MIN(h.idx) FROM events h WHERE h.match_id=e.match_id AND h.kind='Half')
                 FROM events e JOIN matches m ON m.id=e.match_id WHERE m.league=?1 AND e.kind='Goal'",
            )
            .unwrap();
        for (min, idx, half) in st
            .query_map(params![league.key], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?)))
            .unwrap()
            .flatten()
        {
            let Some(min) = min else { continue };
            let first = half.map_or(min <= 45, |h| idx < h);
            let b = if first {
                match min { ..=15 => 0, 16..=30 => 1, _ => 2 }
            } else {
                match min { ..=60 => 3, 61..=75 => 4, _ => 5 }
            };
            bands[b] += 1.0;
        }
    }
    let s: f64 = bands.iter().sum();
    let minute_bands = bands.map(|b| b / s);

    let pens: Vec<f64> = stats.iter().filter_map(|s| s.pens_for).collect();
    let pen_rate = Some(pens.iter().sum::<f64>() / (pens.len() as f64 / 2.0)).filter(|r| pens.len() > 60 && *r > 0.0).unwrap_or(0.28);
    let reds: Vec<f64> = stats.iter().filter_map(|s| s.red).collect();
    let red_rate = if reds.len() > 60 { reds.iter().sum::<f64>() / (reds.len() as f64 / 2.0) } else { 0.12 };
    let yel: Vec<f64> = stats.iter().filter_map(|s| s.yellow).collect();
    let yellow_rate = if yel.len() > 60 { yel.iter().sum::<f64>() / (yel.len() as f64 / 2.0) } else { 4.0 };

    // Overdispersion (variance / mean) of the match total: > 1 → negative binomial.
    let corner_tot: Vec<f64> = stats.iter().filter(|s| s.home).filter_map(|s| Some(s.corners_for? + s.corners_against?)).collect();
    let card_tot: Vec<f64> = stats.iter().filter(|s| s.home).filter_map(|s| Some(s.yellow? + s.yellow_opp?)).collect();
    let disp = |v: &[f64], d: f64| {
        let (m, var) = mean_var(v);
        if v.len() > 60 && m > 0.0 { (var / m).clamp(1.0, 3.0) } else { d }
    };
    let corner_dispersion = disp(&corner_tot, 1.4);
    let card_dispersion = disp(&card_tot, 1.3);

    // --- Elo on the football-data.co.uk archive; without it (women's football) on our own results, with the team id as
    // its name.
    if league.fd.is_empty() {
        for o in &goals {
            games.push(elo::Game { day: o.t / 86400, home: o.h.to_string(), away: o.a.to_string(), gh: o.gh as i32, ga: o.ga as i32 });
        }
    }
    let elo = elo::Elo::build(&mut games);
    let fd_name: HashMap<i64, String> = if league.fd.is_empty() {
        seasons.values().flatten().map(|t| (*t, t.to_string())).collect()
    } else {
        fd_ids.into_iter().map(|(n, id)| (id, n)).collect()
    };

    let mut lm = LeagueModel {
        league, version, goals, xg, odds, seasons, stats, elo, fd_name, first_half_share, minute_bands,
        pen_rate, red_rate, yellow_rate, corner_dispersion, card_dispersion, now: Fits::default(),
    };
    lm.now = lm.fit(now, &leagues::season_now(conn, league));
    lm
}

impl LeagueModel {
    /// Strength of the teams from the matches before `at`, in the given season (which tells the promoted teams).
    pub fn fit(&self, at: i64, season: &str) -> Fits {
        let pr = priors(&self.seasons, season);
        let goals = ratings::fit(&self.goals, at, HALF_LIFE_GOALS, &pr, 3.0, true);
        let mut xg = ratings::fit(&self.xg, at, HALF_LIFE_XG, &pr, 3.0, false);
        // Odds are far less noisy than goals: one match of prior is enough.
        let mut odds = ratings::fit(&self.odds, at, HALF_LIFE_ODDS, &pr, 1.0, false);
        xg.rho = goals.rho;
        odds.rho = goals.rho;
        Fits { goals, xg, odds }
    }

    /// Expected goals without context: geometric mean of the three ratings. xG and past odds weigh more as the two teams
    /// have more matches with them.
    pub fn base(&self, f: &Fits, h: i64, a: i64) -> Base {
        let xg_weight = (f.xg.least_weight(h, a) / 8.0).clamp(0.0, 1.0) * XG_WEIGHT;
        let odds_weight = (f.odds.least_weight(h, a) / 4.0).clamp(0.0, 1.0) * ODDS_WEIGHT;
        let (g, x, o) = (f.goals.lambdas(h, a), f.xg.lambdas(h, a), f.odds.lambdas(h, a));
        let mix = |g: f64, x: f64, o: f64| ((g.ln() * (1.0 - xg_weight) + x.ln() * xg_weight) * (1.0 - odds_weight) + o.ln() * odds_weight).exp();
        Base { home: mix(g.0, x.0, o.0), away: mix(g.1, x.1, o.1), xg_weight, odds_weight }
    }

    /// Time-weighted average of a team statistic, pulled towards the league average.
    pub fn team_avg(&self, team: i64, at: i64, f: impl Fn(&TeamStat) -> Option<f64>, league_avg: f64) -> f64 {
        let (mut s, mut w) = (0.0, 0.0);
        for st in self.stats.iter().filter(|s| s.team == team && s.t < at) {
            if let Some(v) = f(st) {
                let wt = 0.5f64.powf((at - st.t) as f64 / 86400.0 / HALF_LIFE_STATS);
                s += wt * v;
                w += wt;
            }
        }
        let k = 4.0;
        (s + k * league_avg) / (w + k)
    }

    pub fn league_avg(&self, f: impl Fn(&TeamStat) -> Option<f64>, home: Option<bool>) -> f64 {
        let v: Vec<f64> = self.stats.iter().filter(|s| home.is_none_or(|h| s.home == h)).filter_map(f).collect();
        if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 }
    }
}
