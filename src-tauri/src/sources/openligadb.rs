//! OpenLigaDB (open German archive, no key): men's and women's Bundesliga, one request per season with calendar, results,
//! half-time scores and goals with their minute. For the Frauen-Bundesliga it is the only alternative to FotMob.

use super::ext::{self, Event, Game};
use serde_json::Value;

/// Codes to try for a league: the women's one changes from season to season.
pub fn codes(league: &str) -> &'static [&'static str] {
    match league {
        "bundesliga" => &["bl1"],
        "frauenbl" => &["ffb1", "fbl1", "bl1f"],
        _ => &[],
    }
}

pub fn url(code: &str, year: &str) -> String {
    format!("https://api.openligadb.de/getmatchdata/{code}/{year}")
}

fn ts(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp())
}

/// "Bayern München Frauen" → "Bayern München": the context makes the rest redundant.
fn clean(name: &str) -> String {
    name.trim_end_matches(" Frauen").trim_end_matches(" (Frauen)").to_string()
}

pub fn games(season: &str, v: &Value) -> Vec<Game> {
    let mut out = Vec::new();
    for m in v.as_array().into_iter().flatten() {
        let (Some(ext_id), Some(utc)) = (m["matchID"].as_i64(), m["matchDateTimeUTC"].as_str().and_then(ts)) else { continue };
        let (Some(home_id), Some(away_id)) = (m["team1"]["teamId"].as_i64(), m["team2"]["teamId"].as_i64()) else { continue };
        let result = |kind: i64| {
            let r = m["matchResults"].as_array()?.iter().find(|r| r["resultTypeID"].as_i64() == Some(kind))?;
            Some((r["pointsTeam1"].as_i64()?, r["pointsTeam2"].as_i64()?))
        };
        // Type 1: half-time; type 2: full time.
        let score = (m["matchIsFinished"].as_bool() == Some(true)).then(|| result(2)).flatten();
        let mut before = 0;
        let mut events = Vec::new();
        for g in m["goals"].as_array().into_iter().flatten().filter(|_| score.is_some()) {
            // The score tells whose goal it is, own goals included.
            let home_goals = g["scoreTeam1"].as_i64().unwrap_or(before);
            let home = home_goals > before;
            before = home_goals;
            let Some(minute) = g["matchMinute"].as_i64() else { continue };
            events.push(Event {
                kind: "Goal".into(), minute, added: None, home, player_id: g["goalGetterID"].as_i64(), player: g["goalGetterName"].as_str().map(String::from),
                card: None, penalty: g["isPenalty"].as_bool() == Some(true), own_goal: g["isOwnGoal"].as_bool() == Some(true),
            });
        }
        out.push(Game {
            ext_id, season: season.into(), round: m["group"]["groupOrderID"].as_i64().map(|r| r.to_string()), utc,
            home_id, home: clean(m["team1"]["teamName"].as_str().unwrap_or("")), away_id, away: clean(m["team2"]["teamName"].as_str().unwrap_or("")),
            status: if score.is_some() { "ft" } else { "sched" }.into(), score, half: result(1).or_else(|| score.and_then(|s| ext::half_time(&events, s))),
            venue: m["location"]["locationStadium"].as_str().map(String::from), city: m["location"]["locationCity"].as_str().map(String::from),
            stats: vec![], events,
        });
    }
    out
}
