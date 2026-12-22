//! football-data.co.uk: CSV archive with results, statistics and odds (closing ones too), and the `fixtures.csv` file with
//! the odds of the upcoming matches. No key needed.

use rusqlite::{params, Connection};
use std::collections::BTreeMap;

pub const FIXTURES_URL: &str = "https://www.football-data.co.uk/fixtures.csv";

pub fn season_url(code: &str, div: &str) -> String {
    format!("https://www.football-data.co.uk/mmz4281/{code}/{div}.csv")
}

/// "23/10/2026" or "23/10/26" → "2026-10-23".
fn iso_date(d: &str) -> Option<String> {
    let mut it = d.split('/');
    let (dd, mm, yy) = (it.next()?, it.next()?, it.next()?);
    let yy = if yy.len() == 2 { format!("20{yy}") } else { yy.to_string() };
    Some(format!("{yy}-{mm:0>2}-{dd:0>2}"))
}

/// Stores every row as JSON with all its columns. `season` is the code ("2627") or "fixtures".
/// With `only_div`, rows of other leagues are dropped.
pub fn ingest(conn: &Connection, season: &str, body: &str, only_div: Option<&[&str]>) -> usize {
    let body = body.trim_start_matches('\u{feff}');
    let mut rdr = csv::ReaderBuilder::new().flexible(true).from_reader(body.as_bytes());
    let Ok(headers) = rdr.headers().cloned() else { return 0 };
    let headers: Vec<String> = headers.iter().map(|h| h.trim_start_matches('\u{feff}').to_string()).collect();
    if season == "fixtures" {
        let _ = conn.execute("DELETE FROM fd WHERE season='fixtures'", []);
    }
    let tx = conn.unchecked_transaction().ok();
    let mut n = 0;
    for rec in rdr.records().flatten() {
        let mut row = BTreeMap::new();
        for (h, v) in headers.iter().zip(rec.iter()) {
            if !v.is_empty() && !h.is_empty() {
                row.insert(h.as_str(), v);
            }
        }
        let (Some(div), Some(date), Some(home), Some(away)) =
            (row.get("Div"), row.get("Date").and_then(|d| iso_date(d)), row.get("HomeTeam"), row.get("AwayTeam"))
        else {
            continue;
        };
        if only_div.is_some_and(|ds| !ds.contains(div)) {
            continue;
        }
        let json = serde_json::to_string(&row).unwrap_or_default();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO fd VALUES(?1,?2,?3,?4,?5,?6)",
            params![div, season, date, home, away, json],
        );
        n += 1;
    }
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
    n
}
