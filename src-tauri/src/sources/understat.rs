//! Understat: match-by-match xG of the main leagues (second source of xG, independent of FotMob/Opta). The data comes from
//! the endpoint the page itself uses. Since December 2026 it only answers with an error page: the source stays paused and
//! is tried again by itself.

use rusqlite::{params, Connection};
use serde_json::Value;

pub fn url(league: &str, year: &str) -> String {
    format!("https://understat.com/getLeagueData/{league}/{year}")
}

/// Page of the league the data belongs to: the endpoint wants it as the referrer.
pub fn referer(url: &str) -> String {
    url.replace("getLeagueData", "league")
}

fn f(v: &Value) -> Option<f64> {
    v.as_str().and_then(|s| s.parse().ok()).or(v.as_f64())
}

pub fn ingest(conn: &Connection, league: &str, season: &str, v: &Value) -> usize {
    let Some(dates) = v["dates"].as_array() else { return 0 };
    let tx = conn.unchecked_transaction().ok();
    let mut n = 0;
    for m in dates {
        let Some(id) = m["id"].as_str().and_then(|s| s.parse::<i64>().ok()) else { continue };
        let utc = m["datetime"]
            .as_str()
            .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok())
            .map(|d| d.and_utc().timestamp());
        let done = m["isResult"].as_bool() == Some(true);
        let _ = conn.execute(
            "INSERT OR REPLACE INTO us_matches VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                id, league, season, utc, m["h"]["title"].as_str(), m["a"]["title"].as_str(),
                done.then(|| f(&m["goals"]["h"]).map(|x| x as i64)).flatten(),
                done.then(|| f(&m["goals"]["a"]).map(|x| x as i64)).flatten(),
                done.then(|| f(&m["xG"]["h"])).flatten(),
                done.then(|| f(&m["xG"]["a"])).flatten()
            ],
        );
        n += 1;
    }
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
    n
}
