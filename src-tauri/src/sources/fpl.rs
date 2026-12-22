//! Fantasy Premier League (official API of the game, no key): for every Premier League player their status (injured,
//! suspended, doubtful), xG and the order of the penalty takers. A single request for the whole league.

use super::teams;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::HashMap;

pub const URL: &str = "https://fantasy.premierleague.com/api/bootstrap-static/";

/// The answer weighs nearly 2 MB and is mostly about the game: only the fields needed are kept.
pub fn slim(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let keep = |x: &Value, keys: &[&str]| Value::Object(keys.iter().map(|k| (k.to_string(), x[*k].clone())).collect());
    let players = v["elements"].as_array().filter(|a| !a.is_empty())?;
    const P: &[&str] = &[
        "id", "team", "element_type", "first_name", "second_name", "web_name", "status", "news", "chance_of_playing_next_round", "minutes", "expected_goals",
        "penalties_order",
    ];
    Some(json!({
        "teams": v["teams"].as_array()?.iter().map(|t| keep(t, &["id", "name"])).collect::<Vec<_>>(),
        "elements": players.iter().map(|p| keep(p, P)).collect::<Vec<_>>(),
    }).to_string())
}

/// Names of the game that are too short to be compared.
fn full(name: &str) -> &str {
    match name {
        "Man City" => "Manchester City",
        "Man Utd" => "Manchester United",
        "Nott'm Forest" => "Nottingham Forest",
        "Spurs" => "Tottenham Hotspur",
        "Wolves" => "Wolverhampton Wanderers",
        n => n,
    }
}

/// `season`: current season, to know which teams play in the Premier League.
pub fn ingest(conn: &Connection, season: &str, v: &Value) {
    let known: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT DISTINCT home_id, home FROM matches WHERE league='premier' AND season=?1").unwrap();
        let v = st.query_map(params![season], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
        v
    };
    let team: HashMap<i64, i64> = v["teams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let name = full(t["name"].as_str()?);
            let (id, s) = known.iter().map(|(id, n)| (*id, teams::similarity(name, n))).max_by(|a, b| a.1.total_cmp(&b.1))?;
            (s >= 0.6).then_some((t["id"].as_i64()?, id))
        })
        .collect();
    let players: Vec<&Value> = v["elements"].as_array().into_iter().flatten().collect();
    let xg = |p: &Value| p["expected_goals"].as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let mut total: HashMap<i64, f64> = HashMap::new();
    for p in &players {
        *total.entry(p["team"].as_i64().unwrap_or(0)).or_default() += xg(p);
    }
    let tx = conn.unchecked_transaction().ok();
    let _ = conn.execute("DELETE FROM fpl_players", []);
    for p in &players {
        // "u": has left the team, which is not an absence.
        let (Some(id), Some(t), Some(st)) = (p["id"].as_i64(), p["team"].as_i64(), p["status"].as_str().filter(|s| *s != "u")) else { continue };
        let Some(tid) = team.get(&t) else { continue };
        let name = format!("{} {}", p["first_name"].as_str().unwrap_or(""), p["second_name"].as_str().unwrap_or(""));
        let _ = conn.execute(
            "INSERT OR REPLACE INTO fpl_players VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                id, tid, name.trim(), p["web_name"].as_str().unwrap_or(""), p["element_type"].as_i64().map(|x| x - 1), st, p["news"].as_str().unwrap_or(""),
                p["chance_of_playing_next_round"].as_i64(), xg(p) / total.get(&t).copied().unwrap_or(0.0).max(1.0), p["penalties_order"].as_i64()
            ],
        );
    }
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
}

pub struct Out {
    pub name: String,
    pub position: Option<i64>,
    pub reason: &'static str,
    /// As FotMob writes it ("Doubtful", "Late December 2026"), so that the interface translates both the same way.
    pub expected_return: String,
    pub xg_share: f64,
    /// Chance of not playing.
    pub miss: f64,
}

/// "Thigh injury - Expected back 27 Dec" → "Late December 2026".
fn back(news: &str, now: chrono::NaiveDate) -> Option<String> {
    use chrono::Datelike;
    let tail = news.split("Expected back ").nth(1).or_else(|| news.split("until ").nth(1))?;
    let mut it = tail.split_whitespace();
    let (day, mon) = (it.next()?.parse::<u32>().ok()?, it.next()?);
    let i = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"].iter().position(|m| mon.starts_with(m))?;
    const LONG: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    // The game does not write the year: a month already gone belongs to the next one.
    let year = now.year() + i32::from((i as u32 + 1) + 1 < now.month());
    let part = match day {
        ..=10 => "Early",
        11..=20 => "Mid",
        _ => "Late",
    };
    Some(format!("{part} {} {year}", LONG[i]))
}

/// Players of a team who are out; the uncertain ones are "Doubtful".
pub fn absents(conn: &Connection, team: i64) -> Vec<Out> {
    let now = chrono::Local::now().date_naive();
    let mut st = conn.prepare("SELECT name, position, status, news, IFNULL(chance,0), xg_share FROM fpl_players WHERE team_id=?1 AND status IN ('i','s','d','n')").unwrap();
    st.query_map(params![team], |r| {
        let (status, news, chance): (String, String, i64) = (r.get(2)?, r.get(3)?, r.get(4)?);
        Ok(Out {
            name: r.get(0)?, position: r.get(1)?, reason: if status == "s" { "suspension" } else { "injury" },
            expected_return: if chance >= 25 { "Doubtful".into() } else { back(&news, now).unwrap_or_else(|| "Unknown".into()) }, xg_share: r.get(5)?,
            miss: 1.0 - chance as f64 / 100.0,
        })
    })
    .unwrap()
    .flatten()
    .collect()
}

/// Designated penalty taker among the players available (`squad`: name, id).
pub fn penalty_taker(conn: &Connection, team: i64, squad: &[(&str, i64)]) -> Option<i64> {
    let mut st = conn.prepare("SELECT name, short FROM fpl_players WHERE team_id=?1 AND penalties IS NOT NULL ORDER BY penalties").ok()?;
    let order: Vec<(String, String)> = st.query_map(params![team], |r| Ok((r.get(0)?, r.get(1)?))).ok()?.flatten().collect();
    order.iter().find_map(|(name, short)| {
        let all = teams::normalize(name);
        // "Bruno Fernandes" is in "Bruno Borges Fernandes"; players known by a nickname ("Richarlison") are looked up with it.
        squad.iter().find(|(n, _)| {
            let t = teams::normalize(n);
            !t.is_empty() && (t.iter().all(|x| all.contains(x)) || t == teams::normalize(short))
        })
    }).map(|p| p.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_dates_read_like_fotmob() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
        assert_eq!(back("Thigh injury - Expected back 27 Dec", day).as_deref(), Some("Late December 2026"));
        assert_eq!(back("Suspended until 2 Jan", day).as_deref(), Some("Early January 2027"));
        assert_eq!(back("Illness - 75% chance of playing", day), None);
    }
}
