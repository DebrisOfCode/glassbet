//! Local SQLite archive: every downloaded response is kept whole and compressed (table `raw`), the fields the models need
//! are extracted into typed tables.

use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use rusqlite::{params, types::ValueRef, Connection, OpenFlags, OptionalExtension};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

/// How long a connection waits for another one to finish writing.
const BUSY: Duration = Duration::from_secs(10);

/// A connection that can only read, for work that takes a while: the archive is in WAL mode, so it does not stop the others.
pub fn open_read(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(BUSY)?;
    Ok(conn)
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(BUSY)?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA foreign_keys=OFF;

         CREATE TABLE IF NOT EXISTS raw (
           source TEXT NOT NULL, key TEXT NOT NULL, fetched_at INTEGER NOT NULL,
           status INTEGER NOT NULL, body BLOB NOT NULL,
           PRIMARY KEY (source, key));

         CREATE TABLE IF NOT EXISTS budget (
           day TEXT NOT NULL, source TEXT NOT NULL, used INTEGER NOT NULL,
           PRIMARY KEY (day, source));

         CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);

         CREATE TABLE IF NOT EXISTS matches (
           id INTEGER PRIMARY KEY, league TEXT NOT NULL, season TEXT NOT NULL, round TEXT,
           utc INTEGER NOT NULL, home_id INTEGER NOT NULL, home TEXT NOT NULL,
           away_id INTEGER NOT NULL, away TEXT NOT NULL, status TEXT NOT NULL,
           hg INTEGER, ag INTEGER,
           details_at INTEGER, details_final INTEGER NOT NULL DEFAULT 0);
         CREATE INDEX IF NOT EXISTS matches_league ON matches(league, utc);
         CREATE INDEX IF NOT EXISTS matches_home ON matches(home_id, utc);
         CREATE INDEX IF NOT EXISTS matches_away ON matches(away_id, utc);

         -- Points deducted, relegation places and shoot-outs lost, from the page of the league.
         CREATE TABLE IF NOT EXISTS season_info (
           league TEXT NOT NULL, season TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY (league, season));

         CREATE TABLE IF NOT EXISTS match_info (
           match_id INTEGER PRIMARY KEY, ht_hg INTEGER, ht_ag INTEGER,
           xg_h REAL, xg_a REAL, xg_h1 REAL, xg_a1 REAL,
           stadium TEXT, city TEXT, lat REAL, lon REAL, capacity INTEGER,
           referee TEXT, referee_id INTEGER,
           ref_matches REAL, ref_yellow_pm REAL, ref_red_total REAL, ref_pen_total REAL, ref_fouls_pm REAL,
           weather TEXT, lineup_type TEXT, home_formation TEXT, away_formation TEXT);

         CREATE TABLE IF NOT EXISTS stats (
           match_id INTEGER NOT NULL, period TEXT NOT NULL, key TEXT NOT NULL,
           home REAL, away REAL, PRIMARY KEY (match_id, period, key));

         CREATE TABLE IF NOT EXISTS events (
           match_id INTEGER NOT NULL, idx INTEGER NOT NULL, kind TEXT NOT NULL,
           minute INTEGER, added INTEGER, is_home INTEGER, player_id INTEGER, player TEXT,
           card TEXT, is_penalty INTEGER, own_goal INTEGER,
           PRIMARY KEY (match_id, idx));

         CREATE TABLE IF NOT EXISTS shots (
           match_id INTEGER NOT NULL, shot_id INTEGER NOT NULL, team_id INTEGER, player_id INTEGER,
           player TEXT, minute INTEGER, xg REAL, situation TEXT, outcome TEXT, on_target INTEGER,
           PRIMARY KEY (match_id, shot_id));
         CREATE INDEX IF NOT EXISTS shots_player ON shots(player_id);

         CREATE TABLE IF NOT EXISTS lineup (
           match_id INTEGER NOT NULL, team_id INTEGER NOT NULL, player_id INTEGER NOT NULL,
           name TEXT, role TEXT NOT NULL, position_id INTEGER, market_value REAL,
           reason TEXT, expected_return TEXT, minutes INTEGER,
           PRIMARY KEY (match_id, team_id, player_id));
         CREATE INDEX IF NOT EXISTS lineup_player ON lineup(player_id);

         CREATE TABLE IF NOT EXISTS team_fixtures (
           team_id INTEGER NOT NULL, match_id INTEGER NOT NULL, utc INTEGER NOT NULL,
           tournament TEXT, finished INTEGER, PRIMARY KEY (team_id, match_id));

         CREATE TABLE IF NOT EXISTS fd (
           div TEXT NOT NULL, season TEXT NOT NULL, date TEXT NOT NULL,
           home TEXT NOT NULL, away TEXT NOT NULL, row TEXT NOT NULL,
           PRIMARY KEY (div, date, home));

         CREATE TABLE IF NOT EXISTS us_matches (
           id INTEGER PRIMARY KEY, league TEXT, season TEXT, utc INTEGER,
           home TEXT, away TEXT, hg INTEGER, ag INTEGER, xg_h REAL, xg_a REAL);

         CREATE TABLE IF NOT EXISTS team_map (
           source TEXT NOT NULL, name TEXT NOT NULL, team_id INTEGER NOT NULL,
           PRIMARY KEY (source, name));

         CREATE TABLE IF NOT EXISTS user_odds (
           match_id INTEGER NOT NULL, market TEXT NOT NULL, odds REAL NOT NULL,
           PRIMARY KEY (match_id, market));

         CREATE TABLE IF NOT EXISTS predictions (
           match_id INTEGER NOT NULL, made_at INTEGER NOT NULL, p_home REAL, p_draw REAL, p_away REAL,
           p_over25 REAL, p_gg REAL, PRIMARY KEY (match_id, made_at));

         -- ESPN odds (DraftKings) of football matches: the last reading before kick-off stays and stands in for the
         -- closing odds.
         CREATE TABLE IF NOT EXISTS espn_odds (
           event_id INTEGER PRIMARY KEY, league TEXT NOT NULL, utc INTEGER NOT NULL,
           home TEXT NOT NULL, away TEXT NOT NULL, status TEXT,
           o1 REAL, ox REAL, o2 REAL, line REAL, o_over REAL, o_under REAL, fetched_at INTEGER);
         CREATE INDEX IF NOT EXISTS espn_odds_league ON espn_odds(league, utc);

         -- Calendars of the other sources (ESPN, OpenLigaDB) with what they know of each match. `match_id` is the row of
         -- `matches` it corresponds to: FotMob's or, if FotMob does not have the season, a spare one.
         CREATE TABLE IF NOT EXISTS ext_games (
           source TEXT NOT NULL, ext_id INTEGER NOT NULL, league TEXT NOT NULL, season TEXT NOT NULL, round TEXT,
           utc INTEGER NOT NULL, home_id INTEGER NOT NULL, home TEXT NOT NULL,
           away_id INTEGER NOT NULL, away TEXT NOT NULL, status TEXT NOT NULL,
           hg INTEGER, ag INTEGER, ht_hg INTEGER, ht_ag INTEGER, venue TEXT, city TEXT,
           stats TEXT, events TEXT, match_id INTEGER, applied INTEGER NOT NULL DEFAULT 0,
           PRIMARY KEY (source, ext_id));
         CREATE INDEX IF NOT EXISTS ext_games_league ON ext_games(league, source, utc);
         CREATE INDEX IF NOT EXISTS ext_games_match ON ext_games(match_id);

         -- Open-Meteo forecasts, where FotMob has no weather.
         CREATE TABLE IF NOT EXISTS weather (match_id INTEGER PRIMARY KEY, body TEXT NOT NULL, fetched_at INTEGER NOT NULL);

         -- Premier League players from the official Fantasy game: absentees and penalty takers.
         CREATE TABLE IF NOT EXISTS fpl_players (
           id INTEGER PRIMARY KEY, team_id INTEGER NOT NULL, name TEXT NOT NULL, short TEXT NOT NULL, position INTEGER,
           status TEXT, news TEXT, chance INTEGER, xg_share REAL, penalties INTEGER);

         -- Basketball. Game ids are shifted (ESPN + 2e12, EuroLeague + 3e12) so that they do not clash with FotMob's in
         -- the shared tables (odds typed in, forecasts).
         CREATE TABLE IF NOT EXISTS bk_games (
           id INTEGER PRIMARY KEY, league TEXT NOT NULL, season TEXT NOT NULL, round TEXT,
           utc INTEGER NOT NULL, home_id INTEGER NOT NULL, home TEXT NOT NULL,
           away_id INTEGER NOT NULL, away TEXT NOT NULL, status TEXT NOT NULL,
           hs INTEGER, as_ INTEGER, quarters TEXT, ot INTEGER NOT NULL DEFAULT 0,
           neutral INTEGER NOT NULL DEFAULT 0, venue TEXT, phase TEXT,
           details_at INTEGER, closing_at INTEGER);
         CREATE INDEX IF NOT EXISTS bk_games_league ON bk_games(league, utc);
         CREATE INDEX IF NOT EXISTS bk_games_home ON bk_games(home_id, utc);
         CREATE INDEX IF NOT EXISTS bk_games_away ON bk_games(away_id, utc);

         -- kind: 'cur' (last reading), 'open', 'close'. Decimal odds.
         CREATE TABLE IF NOT EXISTS bk_odds (
           game_id INTEGER NOT NULL, kind TEXT NOT NULL, provider TEXT,
           spread REAL, total REAL, ml_h REAL, ml_a REAL, sp_h REAL, sp_a REAL, ov REAL, un REAL,
           fetched_at INTEGER, PRIMARY KEY (game_id, kind));

         CREATE TABLE IF NOT EXISTS bk_info (
           game_id INTEGER PRIMARY KEY, predictor_home REAL, fetched_at INTEGER);

         CREATE TABLE IF NOT EXISTS bk_injuries (
           game_id INTEGER NOT NULL, team_id INTEGER NOT NULL, player_id INTEGER NOT NULL,
           name TEXT, status TEXT, detail TEXT, PRIMARY KEY (game_id, player_id));

         CREATE TABLE IF NOT EXISTS bk_players (
           league TEXT NOT NULL, player_id INTEGER NOT NULL, name TEXT, gp REAL, mpg REAL, ppg REAL,
           career_mpg REAL, career_ppg REAL, fetched_at INTEGER, PRIMARY KEY (league, player_id));

         CREATE TABLE IF NOT EXISTS bk_groups (
           league TEXT NOT NULL, team_id INTEGER NOT NULL, grp TEXT NOT NULL, PRIMARY KEY (league, team_id));",
    )?;
    Ok(conn)
}

/// Version of the archive: below this one it still has to go through `sync::upgrade`.
pub const VERSION: i64 = 2;

pub fn version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap_or(0)
}

pub fn set_version(conn: &Connection) {
    let _ = conn.pragma_update(None, "user_version", VERSION);
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

pub fn budget_used(conn: &Connection, source: &str) -> i64 {
    conn.query_row(
        "SELECT used FROM budget WHERE day=?1 AND source=?2",
        params![today(), source],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or(0)
}

pub fn budget_add(conn: &Connection, source: &str, n: i64) {
    let _ = conn.execute(
        "INSERT INTO budget(day,source,used) VALUES(?1,?2,MAX(?3,0))
         ON CONFLICT(day,source) DO UPDATE SET used=MAX(used+?3,0)",
        params![today(), source, n],
    );
}

fn pack(body: &str) -> Vec<u8> {
    let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
    e.write_all(body.as_bytes()).and_then(|_| e.finish()).expect("writing to memory")
}

fn unpack(v: ValueRef) -> Option<String> {
    match v {
        ValueRef::Blob(b) => {
            let mut s = String::new();
            DeflateDecoder::new(b).read_to_string(&mut s).ok().map(|_| s)
        }
        // Archives of the first versions.
        ValueRef::Text(t) => Some(String::from_utf8_lossy(t).into_owned()),
        _ => None,
    }
}

pub fn save_raw(conn: &Connection, source: &str, key: &str, status: u16, body: &str) {
    let _ = conn.execute(
        "INSERT OR REPLACE INTO raw(source,key,fetched_at,status,body) VALUES(?1,?2,?3,?4,?5)",
        params![source, key, now(), status, pack(body)],
    );
}

pub fn raw_body(conn: &Connection, source: &str, key: &str) -> Option<String> {
    conn.query_row("SELECT body FROM raw WHERE source=?1 AND key=?2", params![source, key], |r| Ok(unpack(r.get_ref(0)?))).ok().flatten()
}

/// Compresses up to `n` responses saved by the first versions and hands each to `seen` (source, key, body). Returns how
/// many there were: 0 when there is nothing left to do.
pub fn compress(conn: &Connection, n: usize, mut seen: impl FnMut(&str, &str, &str)) -> rusqlite::Result<usize> {
    let rows: Vec<(i64, String, String, String)> = conn
        .prepare("SELECT rowid, source, key, body FROM raw WHERE typeof(body)='text' LIMIT ?1")?
        .query_map(params![n as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, unpack(r.get_ref(3)?).unwrap_or_default())))?
        .collect::<Result<_, _>>()?;
    let tx = conn.unchecked_transaction()?;
    for (id, source, key, body) in &rows {
        tx.execute("UPDATE raw SET body=?2 WHERE rowid=?1", params![id, pack(body)])?;
        seen(source, key, body);
    }
    tx.commit()?;
    Ok(rows.len())
}

pub fn raw_age(conn: &Connection, source: &str, key: &str) -> Option<i64> {
    conn.query_row(
        "SELECT fetched_at FROM raw WHERE source=?1 AND key=?2 AND status=200",
        params![source, key],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .ok()
    .flatten()
    .map(|t| now() - t)
}

pub fn get_setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key=?1", params![key], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) {
    let _ = conn.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)",
        params![key, value],
    );
}

pub fn del_setting(conn: &Connection, key: &str) {
    let _ = conn.execute("DELETE FROM settings WHERE key=?1", params![key]);
}

/// Tables filled by the sources: everything that can be downloaded again. Settings, today's budget, odds typed in and
/// recorded forecasts stay out.
const DOWNLOADED: &[&str] = &[
    "raw", "matches", "season_info", "match_info", "stats", "events", "shots", "lineup", "team_fixtures", "fd", "us_matches", "team_map",
    "espn_odds", "ext_games", "weather", "fpl_players", "bk_games", "bk_odds", "bk_info", "bk_injuries", "bk_players", "bk_groups",
];

/// Gives the free space back to the disk.
pub fn shrink(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
}

/// Empties the archive.
pub fn clear(conn: &Connection) -> rusqlite::Result<()> {
    let sql: String = DOWNLOADED.iter().map(|t| format!("DELETE FROM {t};")).collect();
    conn.execute_batch(&format!("BEGIN; {sql} COMMIT;"))?;
    shrink(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_are_compressed_and_read_back() {
        let c = open(Path::new(":memory:")).unwrap();
        let body = r#"{"name":"Süper Lig"}"#.repeat(200);
        save_raw(&c, "espn", "new", 200, &body);
        c.execute("INSERT INTO raw VALUES('espn','old',0,200,?1)", params![body]).unwrap();
        let mut seen = Vec::new();
        assert_eq!(compress(&c, 10, |_, key, b| seen.push((key.to_string(), b.len()))).unwrap(), 1);
        assert_eq!(seen, [("old".to_string(), body.len())]);
        assert_eq!(compress(&c, 10, |_, _, _| ()).unwrap(), 0);
        for key in ["new", "old"] {
            assert_eq!(raw_body(&c, "espn", key).as_deref(), Some(body.as_str()));
        }
        let size: i64 = c.query_row("SELECT MAX(length(body)) FROM raw", [], |r| r.get(0)).unwrap();
        assert!(size < body.len() as i64 / 10);
    }
}
