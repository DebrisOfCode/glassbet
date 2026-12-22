//! Official EuroLeague API (public, no key): one request per season returns the whole calendar with the points by quarter
//! and the arena.

use rusqlite::{params, Connection};
use serde_json::Value;

pub const GAME_OFFSET: i64 = 3_000_000_000_000;
const TEAM_OFFSET: i64 = 30_000_000;

pub fn games_url(comp: &str, year: &str) -> String {
    format!("https://api-live.euroleague.net/v2/competitions/{comp}/seasons/{comp}{year}/games")
}

/// Club code ("VIR", "MAD") → stable numeric id.
fn team_id(code: &str) -> i64 {
    TEAM_OFFSET + code.chars().fold(0i64, |acc, c| acc * 37 + c.to_digit(36).map(|d| d as i64 + 1).unwrap_or(0)) % 20_000_000
}

fn comp_n(comp: &str) -> i64 {
    match comp {
        "E" => 1,
        "U" => 2,
        _ => 9,
    }
}

fn ts(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp())
}

pub fn ingest(conn: &Connection, league: &str, comp: &str, year: &str, season: &str, v: &Value) -> usize {
    let Some(games) = v["data"].as_array() else { return 0 };
    let Ok(y) = year.parse::<i64>() else { return 0 };
    let tx = conn.unchecked_transaction().ok();
    let mut n = 0;
    for g in games {
        let (Some(code), Some(utc)) = (g["gameCode"].as_i64(), g["utcDate"].as_str().and_then(ts)) else { continue };
        let (hc, ac) = (g["local"]["club"]["code"].as_str().unwrap_or(""), g["road"]["club"]["code"].as_str().unwrap_or(""));
        if hc.is_empty() || ac.is_empty() {
            continue;
        }
        let played = g["played"].as_bool() == Some(true);
        let partials = |x: &Value| -> Vec<i64> {
            let p = &x["partials"];
            let mut q: Vec<i64> = (1..=4).filter_map(|i| p[format!("partials{i}")].as_i64()).collect();
            if let Some(extra) = p["extraPeriods"].as_object() {
                let mut ex: Vec<(&String, &Value)> = extra.iter().collect();
                ex.sort_by(|a, b| a.0.cmp(b.0));
                q.extend(ex.into_iter().filter_map(|(_, v)| v.as_i64()));
            }
            q
        };
        let (qh, qa) = (partials(&g["local"]), partials(&g["road"]));
        let ot = qh.len().saturating_sub(4) as i64;
        let (hs, as_) = if played { (g["local"]["score"].as_i64(), g["road"]["score"].as_i64()) } else { (None, None) };
        let phase = match g["phaseType"]["code"].as_str().unwrap_or("RS") {
            "RS" => "reg",
            "PI" => "playin",
            _ => "post",
        };
        let status = if played { "ft" } else { "sched" };
        let gid = GAME_OFFSET + comp_n(comp) * 100_000_000 + y * 10_000 + code;
        let name = |x: &Value| x["club"]["name"].as_str().or_else(|| x["club"]["abbreviatedName"].as_str()).unwrap_or("").to_string();
        let q = if played && !qh.is_empty() { Some(serde_json::json!([qh, qa]).to_string()) } else { None };
        let _ = conn.execute(
            "INSERT INTO bk_games(id,league,season,round,utc,home_id,home,away_id,away,status,hs,as_,quarters,ot,neutral,venue,phase)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)
             ON CONFLICT(id) DO UPDATE SET league=?2, season=?3, round=?4, utc=?5, home_id=?6, home=?7, away_id=?8, away=?9,
               status=?10, hs=?11, as_=?12, quarters=?13, ot=?14, neutral=?15, venue=?16, phase=?17",
            params![
                gid, league, season, g["round"].as_i64().map(|r| r.to_string()), utc, team_id(hc), name(&g["local"]),
                team_id(ac), name(&g["road"]), status, hs, as_, q, ot,
                g["isNeutralVenue"].as_bool().unwrap_or(false) as i64, g["venue"]["name"].as_str(), phase
            ],
        );
        n += 1;
    }
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
    n
}
