//! Goalscorers: shares the expected goals of a team out among its players, by their non-penalty xG per 90 minutes (from
//! FotMob's shot maps), the minutes they should play and who takes the penalties.

use super::bets::{Group, Market};
use super::goals::Matrix;
use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(Serialize, Clone)]
pub struct PlayerLine {
    pub id: i64,
    pub name: String,
    pub team: String,
    pub home: bool,
    /// Expected goals in this match.
    #[serde(skip)]
    pub lambda: f64,
}

/// What a player did in the last 400 days.
#[derive(Default)]
struct History {
    npxg: f64,
    pens: i64,
    minutes: f64,
    starts: f64,
    start_minutes: f64,
    sub_apps: f64,
    sub_minutes: f64,
}

/// Non-penalty xG per 90 minutes of an average player in each position on FotMob (0 goalkeeper, 1 defender, 2 midfielder,
/// 3 forward).
fn usual_rate(position: Option<i64>) -> f64 {
    match position {
        Some(0) => 0.0,
        Some(1) => 0.05,
        Some(2) => 0.14,
        Some(3) => 0.36,
        _ => 0.12,
    }
}

fn history(conn: &Connection, player: i64, since: i64) -> History {
    let (npxg, pens) = conn
        .query_row(
            "SELECT IFNULL(SUM(CASE WHEN s.situation<>'Penalty' THEN s.xg END),0), IFNULL(SUM(s.situation='Penalty'),0)
             FROM shots s JOIN matches m ON m.id=s.match_id WHERE s.player_id=?1 AND m.utc>=?2",
            params![player, since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or_default();
    conn.query_row(
        "SELECT IFNULL(SUM(l.minutes),0),
                IFNULL(SUM(l.role='start'),0), IFNULL(SUM(CASE WHEN l.role='start' THEN l.minutes END),0),
                IFNULL(SUM(l.role='sub' AND l.minutes IS NOT NULL),0), IFNULL(SUM(CASE WHEN l.role='sub' THEN l.minutes END),0)
         FROM lineup l JOIN matches m ON m.id=l.match_id
         WHERE l.player_id=?1 AND m.utc>=?2 AND m.status='ft'",
        params![player, since],
        |r| Ok(History { npxg, pens, minutes: r.get(0)?, starts: r.get(1)?, start_minutes: r.get(2)?, sub_apps: r.get(3)?, sub_minutes: r.get(4)? }),
    )
    .unwrap_or_default()
}

/// A team in one match, for `lines`.
pub struct Side<'a> {
    pub id: i64,
    pub name: &'a str,
    pub home: bool,
    /// Expected goals, and how many of them from penalties.
    pub goals: f64,
    pub pen_goals: f64,
}

/// Players called up (or in the last line-up) with their expected goals in this match. `official`: the line-up is the real
/// one; `designated`: the penalty taker among these names, if a source says who it is.
pub fn lines(conn: &Connection, match_id: i64, side: Side, official: bool, designated: impl Fn(&[(&str, i64)]) -> Option<i64>) -> Vec<PlayerLine> {
    let since = crate::db::now() - 400 * 86400;
    let mut st = conn
        .prepare("SELECT player_id, name, role='start', position_id FROM lineup WHERE match_id=?1 AND team_id=?2 AND role IN ('start','sub')")
        .unwrap();
    let rows: Vec<(i64, String, bool, Option<i64>)> = st
        .query_map(params![match_id, side.id], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get(2)?, r.get(3)?)))
        .unwrap()
        .flatten()
        .collect();
    let past: Vec<History> = rows.iter().map(|r| history(conn, r.0, since)).collect();

    // Chances each one should have: xG per 90 minutes (with 450 minutes of an average player) × minutes.
    let usual = 450.0;
    let chances = rows.iter().zip(&past).map(|((_, _, starts, position), h)| {
        let rate = (h.npxg + usual_rate(*position) * usual / 90.0) / (h.minutes + usual);
        let minutes = if *starts {
            let average = if h.starts > 0.0 { h.start_minutes / h.starts } else { 78.0 };
            if official { average } else { average * 0.85 }
        } else {
            let comes_on = if h.starts + h.sub_apps > 0.0 { (h.sub_apps / (h.starts + h.sub_apps + 2.0)).max(0.15) } else { 0.3 };
            comes_on * if h.sub_apps > 0.0 { h.sub_minutes / h.sub_apps } else { 20.0 }
        };
        rate * minutes
    });
    let chances: Vec<f64> = chances.collect();
    let total: f64 = chances.iter().sum();

    // Penalties: the taker a source names among the starters or, without one, whoever took the most.
    let starters: Vec<(&str, i64)> = rows.iter().filter(|r| r.2).map(|r| (r.1.as_str(), r.0)).collect();
    let most = || rows.iter().zip(&past).filter(|(_, h)| h.pens > 0).max_by_key(|(r, h)| (r.2, h.pens)).map(|(r, _)| r.0);
    let taker = designated(&starters).or_else(most);

    let open_play = (side.goals - side.pen_goals).max(0.05);
    let mut out: Vec<PlayerLine> = rows
        .iter()
        .zip(&chances)
        .map(|((id, name, ..), c)| {
            // 3% of goals are own goals: they belong to no scorer.
            let mut lambda = if total > 0.0 { open_play * 0.97 * c / total } else { 0.0 };
            if Some(*id) == taker {
                lambda += side.pen_goals * 0.9;
            }
            PlayerLine { id: *id, name: name.clone(), team: side.name.to_string(), home: side.home, lambda }
        })
        .collect();
    out.sort_by(|a, b| b.lambda.total_cmp(&a.lambda));
    out
}

/// `m`: matrix of the final score, for "scores and the team wins".
pub fn groups(players: &[PlayerLine], lh: f64, la: f64, m: &Matrix) -> Vec<Group> {
    let tot = lh + la;
    let some = 1.0 - (-tot).exp();
    let mut top: Vec<&PlayerLine> = [true, false].iter().flat_map(|side| players.iter().filter(move |p| p.home == *side).take(10)).collect();
    top.sort_by(|a, b| b.lambda.total_cmp(&a.lambda));
    let each = |key: &str, n: usize, f: &dyn Fn(&PlayerLine) -> f64| -> Vec<Market> { top.iter().take(n).map(|p| Market::new(format!("{key}|{}", p.id), f(p))).collect() };

    let first = |p: &PlayerLine| p.lambda / tot * some;
    let at_least = |k: i32| move |p: &PlayerLine| {
        let l = p.lambda;
        1.0 - (-l).exp() * if k == 2 { 1.0 + l } else { 1.0 + l + l * l / 2.0 }
    };
    // Every goal of the team is his with the same chance.
    let scores_and_wins = |p: &PlayerLine| {
        let own = (p.lambda / if p.home { lh } else { la }).clamp(0.0, 1.0);
        let mut s = 0.0;
        for (x, row) in m.iter().enumerate() {
            for (y, v) in row.iter().enumerate() {
                let (goals, other) = if p.home { (x, y) } else { (y, x) };
                if goals > other {
                    s += v * (1.0 - (1.0 - own).powi(goals as i32));
                }
            }
        }
        s
    };
    vec![
        Group::new("scorer", 6, each("scorer", 20, &|p| 1.0 - (-p.lambda).exp())),
        Group::new("first-scorer", 6, each("firstscorer", 20, &first)),
        Group::new("last-scorer", 6, each("lastscorer", 20, &first)),
        Group::new("multi", 6, [each("brace", 10, &at_least(2)), each("hattrick", 10, &at_least(3))].concat()),
        Group::new("scorer-win", 6, each("scorerwin", 10, &scores_and_wins)),
    ]
}
