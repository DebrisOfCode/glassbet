//! Top scorer: goals already scored plus those still to come, which follow the player's rate per 90 minutes and how much of
//! the matches the player is on the pitch.
//!
//! The constants were checked on eight finished seasons stopped at five moments each: log-loss on the top scorer from 1.12
//! (goals and xG of the season taken at face value) to 0.93.

use crate::leagues::{self, League};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::HashMap;

/// Goals per 90 minutes of an average scorer, and how many matches they are worth against the player's own numbers.
const AVERAGE: f64 = 0.35;
const PRIOR: f64 = 6.0;
/// Share of an average scorer's minutes, for when minutes are not known.
const MINUTES: f64 = 0.8;
/// Weight of xG against goals, and of last season against this one.
const XG: f64 = 0.6;
const LAST_SEASON: f64 = 0.5;
/// Uncertainty on the goals still to come (form, injuries, transfers), as a share of them.
const DOUBT: f64 = 0.3;
/// Players in the running.
const RUNNERS: usize = 40;
/// Highest number of goals considered.
const TOP: usize = 80;

pub struct Candidate {
    name: String,
    team: String,
    team_id: i64,
    goals: usize,
    per_match: f64,
}

#[derive(Serialize)]
pub struct ScorerOutlook {
    pub name: String,
    pub team: String,
    pub goals: usize,
    pub exp_goals: f64,
    pub p_top: f64,
}

/// Matches played by a player (in units of 90 minutes) and xG, in one season.
#[derive(Default)]
struct Details {
    nineties: HashMap<i64, f64>,
    xg: HashMap<i64, f64>,
}

const REGULAR: &str = "m.league=?1 AND m.season=?2 AND m.status='ft' AND IFNULL(m.round,'') NOT GLOB '*[^0-9]*'";

fn sums(conn: &Connection, sql: &str, league: &League, season: &str) -> HashMap<i64, f64> {
    let mut st = conn.prepare(sql).unwrap();
    st.query_map(params![league.key, season], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
}

/// Minutes and xG, only if nearly every match of the season has them: goals come from other sources too, and a rate over a
/// few matches would be wrong.
fn details(conn: &Connection, league: &League, season: &str) -> Option<Details> {
    let (played, with): (f64, f64) = conn
        .query_row(
            &format!("SELECT COUNT(*), IFNULL(SUM(EXISTS(SELECT 1 FROM lineup l WHERE l.match_id=m.id AND l.minutes>0)),0) FROM matches m WHERE {REGULAR}"),
            params![league.key, season],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()?;
    if played == 0.0 || with < 0.8 * played {
        return None;
    }
    let from = |table: &str, sum: &str| sums(conn, &format!("SELECT x.player_id, {sum} FROM {table} x JOIN matches m ON m.id=x.match_id WHERE {REGULAR} AND x.player_id IS NOT NULL GROUP BY 1"), league, season);
    Some(Details { nineties: from("lineup", "IFNULL(SUM(x.minutes),0)/90.0"), xg: from("shots", "IFNULL(SUM(x.xg),0.0)") })
}

pub fn candidates(conn: &Connection, league: &League, season: &str) -> Vec<Candidate> {
    let goals = format!("FROM events e JOIN matches m ON m.id=e.match_id WHERE {REGULAR} AND e.kind='Goal' AND e.own_goal=0 AND e.player_id IS NOT NULL GROUP BY e.player_id");
    let mut st = conn
        .prepare(&format!(
            // With MAX(utc) the other columns come from the last goal: the current team.
            "SELECT e.player_id, e.player, CASE WHEN e.is_home=1 THEN m.home ELSE m.away END, CASE WHEN e.is_home=1 THEN m.home_id ELSE m.away_id END, COUNT(*), MAX(m.utc) {goals}"
        ))
        .unwrap();
    let list: Vec<(i64, String, String, i64, usize)> = st
        .query_map(params![league.key, season], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get(2)?, r.get(3)?, r.get(4)?)))
        .unwrap()
        .flatten()
        .collect();
    let played = sums(conn, &format!("SELECT t, COUNT(*) FROM (SELECT m.home_id t FROM matches m WHERE {REGULAR} UNION ALL SELECT m.away_id FROM matches m WHERE {REGULAR}) GROUP BY t"), league, season);
    let now = details(conn, league, season);
    let last = leagues::previous(season).and_then(|s| Some((details(conn, league, &s)?, sums(conn, &format!("SELECT e.player_id, COUNT(*) {goals}"), league, &s))));
    let get = |m: &HashMap<i64, f64>, id: i64| m.get(&id).copied().unwrap_or(0.0);
    list.into_iter()
        .map(|(id, name, team, team_id, goals)| {
            let matches = get(&played, team_id).max(1.0);
            let g = goals as f64;
            let per_match = match &now {
                Some(d) => {
                    let mix = |xg: f64, goals: f64| XG * xg + (1.0 - XG) * goals;
                    let (mut made, mut over) = (mix(get(&d.xg, id), g), get(&d.nineties, id));
                    let on_pitch = (over / matches).min(1.0);
                    if let Some((l, scored)) = &last {
                        made += LAST_SEASON * mix(get(&l.xg, id), get(scored, id));
                        over += LAST_SEASON * get(&l.nineties, id);
                    }
                    (made + PRIOR * AVERAGE) / (over + PRIOR) * on_pitch
                }
                None => (g + PRIOR * AVERAGE * MINUTES) / (matches + PRIOR),
            };
            Candidate { name, team, team_id, goals, per_match }
        })
        .collect()
}

/// Chance of finishing on top, exact: goals still to come are negative binomial, players are independent and ties are split
/// evenly. `left` gives the matches a team still has to play.
pub fn forecast(all: &[Candidate], left: impl Fn(i64) -> usize) -> Vec<ScorerOutlook> {
    let mut list: Vec<(&Candidate, f64)> = all.iter().map(|c| (c, c.per_match * left(c.team_id) as f64)).collect();
    list.sort_by(|a, b| (b.0.goals as f64 + b.1).total_cmp(&(a.0.goals as f64 + a.1)));
    list.truncate(RUNNERS);
    let Some(from) = list.iter().map(|c| c.0.goals).max() else { return Vec::new() };

    // For each player, the chance of finishing on `k` goals and below them.
    let totals: Vec<Vec<(f64, f64)>> = list
        .iter()
        .map(|(c, mean)| {
            let r = 1.0 / (DOUBT * DOUBT);
            let q = mean / (r + mean);
            let (mut p, mut below) = ((1.0 - q).powf(r), 0.0);
            let mut v = vec![(0.0, 0.0); c.goals.min(TOP)];
            for k in 0..TOP.saturating_sub(c.goals) {
                v.push((p, below));
                below += p;
                p *= (k as f64 + r) / (k as f64 + 1.0) * q;
            }
            v
        })
        .collect();
    // With `t` others on the same total the title is worth 1 / (1 + t), the integral of u^t between 0 and 1.
    const NODES: [(f64, f64); 5] = [
        (0.046_910_077_0, 0.118_463_442_5), (0.230_765_344_9, 0.239_314_335_2), (0.5, 0.284_444_444_4), (0.769_234_655_1, 0.239_314_335_2), (0.953_089_923_0, 0.118_463_442_5),
    ];
    let mut top = vec![0.0; list.len()];
    for k in from..TOP {
        for (u, w) in NODES {
            let at_most = |t: &Vec<(f64, f64)>| (t[k].1 + u * t[k].0).max(1e-300).ln();
            let all: f64 = totals.iter().map(at_most).sum();
            for (x, t) in top.iter_mut().zip(&totals) {
                *x += w * t[k].0 * (all - at_most(t)).exp();
            }
        }
    }
    let sum: f64 = top.iter().sum();
    let mut out: Vec<ScorerOutlook> = list
        .iter()
        .zip(&top)
        .map(|((c, mean), p)| ScorerOutlook { name: c.name.clone(), team: c.team.clone(), goals: c.goals, exp_goals: c.goals as f64 + mean, p_top: if sum > 0.0 { p / sum } else { 0.0 } })
        .collect();
    out.sort_by(|a, b| b.p_top.total_cmp(&a.p_top));
    out.truncate(15);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(goals: usize, per_match: f64) -> Candidate {
        Candidate { name: String::new(), team: String::new(), team_id: 1, goals, per_match }
    }

    #[test]
    fn chances_add_up_and_follow_the_goals() {
        let v = forecast(&[player(10, 0.5), player(8, 0.5), player(8, 0.8)], |_| 20);
        assert!((v.iter().map(|s| s.p_top).sum::<f64>() - 1.0).abs() < 1e-9);
        assert!((v[0].exp_goals - 24.0).abs() < 1e-9 && v[0].p_top > 0.5, "six more goals to come are worth more than two in hand");
        assert!(v[1].goals == 10 && v[1].p_top > v[2].p_top);
    }

    #[test]
    fn a_finished_season_splits_the_title_among_the_tied() {
        let v = forecast(&[player(20, 0.5), player(20, 0.9), player(19, 0.9)], |_| 0);
        assert!((v[0].p_top - 0.5).abs() < 1e-6 && (v[1].p_top - 0.5).abs() < 1e-6 && v[2].p_top < 1e-9);
    }
}
