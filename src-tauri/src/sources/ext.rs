//! Calendars of the sources other than FotMob (ESPN, OpenLigaDB), in the `ext_games` table. They do two things:
//!
//! - complete a FotMob match with what it lacks: result just in, corners, cards, goals with their minute;
//! - stand in for FotMob when it does not give a season: the matches enter `matches` with ids of their own (from `BACKUP`
//!   up) and make way, together with their odds and forecasts, when FotMob comes back.

use super::teams;
use crate::db;
use crate::leagues::League;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// From here up the ids of `matches` are stand-in rows; below, FotMob matches.
pub const BACKUP: i64 = 1_000_000_000_000;

/// A source and the id ranges of its stand-in rows. The first one takes precedence over the second.
struct Source {
    name: &'static str,
    games: i64,
    teams: i64,
}

const SOURCES: [Source; 2] = [
    Source { name: "espn", games: BACKUP, teams: 10_000_000 },
    Source { name: "openligadb", games: BACKUP + SPAN, teams: 11_000_000 },
];
const SPAN: i64 = 500_000_000_000;

/// Largest gap between the kick-off times of the same match in two sources (TV schedules are settled at the last minute).
const SAME_GAME: i64 = 6 * 86400;

/// A match as the source tells it.
pub struct Game {
    pub ext_id: i64,
    pub season: String,
    pub round: Option<String>,
    pub utc: i64,
    pub home_id: i64,
    pub home: String,
    pub away_id: i64,
    pub away: String,
    pub status: String,
    pub score: Option<(i64, i64)>,
    pub half: Option<(i64, i64)>,
    pub venue: Option<String>,
    pub city: Option<String>,
    /// Statistics under FotMob's keys: (key, home, away).
    pub stats: Vec<(String, f64, f64)>,
    pub events: Vec<Event>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Event {
    /// "Goal" or "Card", as in FotMob.
    pub kind: String,
    pub minute: i64,
    pub added: Option<i64>,
    /// Team that is given the goal (own goals too) or the card.
    pub home: bool,
    pub player_id: Option<i64>,
    pub player: Option<String>,
    pub card: Option<String>,
    pub penalty: bool,
    pub own_goal: bool,
}

/// Half-time score counted from the goals, if all of them are there.
pub fn half_time(events: &[Event], score: (i64, i64)) -> Option<(i64, i64)> {
    let goals = |home: bool, to: i64| events.iter().filter(|e| e.kind == "Goal" && e.home == home && e.minute <= to).count() as i64;
    ((goals(true, i64::MAX), goals(false, i64::MAX)) == score).then(|| (goals(true, 45), goals(false, 45)))
}

fn json<T: Serialize>(v: &[T]) -> Option<String> {
    if v.is_empty() { None } else { serde_json::to_string(v).ok() }
}

/// Stores the matches of a source. With `range` the reading is complete for that period: matches the source no longer
/// lists go away. True if something changed.
pub fn save(conn: &Connection, source: &str, league: &str, range: Option<(i64, i64)>, games: &[Game]) -> bool {
    let mut st = conn
        .prepare(
            "INSERT INTO ext_games(source,ext_id,league,season,round,utc,home_id,home,away_id,away,status,hg,ag,ht_hg,ht_ag,venue,city,stats,events)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)
             ON CONFLICT(source,ext_id) DO UPDATE SET league=?3, season=?4, round=?5, utc=?6, home_id=?7, home=?8, away_id=?9, away=?10, status=?11,
               hg=?12, ag=?13, ht_hg=?14, ht_ag=?15, venue=?16, city=?17, stats=?18, events=?19, applied=0
             WHERE (season,round,utc,home,away,status,hg,ag,ht_hg,ht_ag,venue,stats,events) IS NOT (?4,?5,?6,?8,?10,?11,?12,?13,?14,?15,?16,?18,?19)",
        )
        .unwrap();
    let mut n = 0;
    for g in games {
        n += st
            .execute(params![
                source, g.ext_id, league, g.season, g.round, g.utc, g.home_id, g.home, g.away_id, g.away, g.status, g.score.map(|s| s.0), g.score.map(|s| s.1),
                g.half.map(|s| s.0), g.half.map(|s| s.1), g.venue, g.city, json(&g.stats), json(&g.events)
            ])
            .unwrap_or(0);
    }
    if let (Some((from, to)), false) = (range, games.is_empty()) {
        // At the edges of the period time zones do not line up: a day is left as a margin.
        let seen: Vec<String> = games.iter().map(|g| g.ext_id.to_string()).collect();
        n += conn
            .execute(
                &format!("DELETE FROM ext_games WHERE source=?1 AND league=?2 AND utc BETWEEN ?3 AND ?4 AND ext_id NOT IN ({})", seen.join(",")),
                params![source, league, from + 86400, to - 86400],
            )
            .unwrap_or(0);
    }
    n > 0
}

pub fn save_stats(conn: &Connection, mid: i64, stats: &[(String, f64, f64)]) {
    if stats.is_empty() {
        return;
    }
    let _ = conn.execute("DELETE FROM stats WHERE match_id=?1", params![mid]);
    for (k, h, a) in stats {
        let _ = conn.execute("INSERT OR REPLACE INTO stats VALUES(?1,'All',?2,?3,?4)", params![mid, k, h, a]);
    }
}

struct Row {
    ext_id: i64,
    season: String,
    round: Option<String>,
    utc: i64,
    home_id: i64,
    home: String,
    away_id: i64,
    away: String,
    status: String,
    score: Option<(i64, i64)>,
    half: Option<(i64, i64)>,
    stats: Option<String>,
    events: Option<String>,
    match_id: Option<i64>,
    applied: bool,
}

/// Links the matches of the other sources to FotMob's and, where FotMob is missing, puts them in its place. True if the
/// data the models read changed.
pub fn link(conn: &Connection, l: &League) -> bool {
    let tx = conn.unchecked_transaction().ok();
    let mut changed = false;
    for s in &SOURCES {
        changed |= link_source(conn, l, s);
    }
    if changed {
        // Part of the model version: without it, the statistics added here would go unnoticed.
        let key = format!("ext_rev:{}", l.key);
        let rev: i64 = db::get_setting(conn, &key).and_then(|s| s.parse().ok()).unwrap_or(0);
        db::set_setting(conn, &key, &(rev + 1).to_string());
    }
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
    changed
}

fn link_source(conn: &Connection, l: &League, s: &Source) -> bool {
    let rows: Vec<Row> = {
        let mut st = conn
            .prepare(
                "SELECT ext_id,season,round,utc,home_id,home,away_id,away,status,hg,ag,ht_hg,ht_ag,stats,events,match_id,applied
                 FROM ext_games WHERE league=?1 AND source=?2",
            )
            .unwrap();
        let pair = |a: Option<i64>, b: Option<i64>| a.zip(b);
        let v = st
            .query_map(params![l.key, s.name], |r| {
                Ok(Row {
                    ext_id: r.get(0)?, season: r.get(1)?, round: r.get(2)?, utc: r.get(3)?, home_id: r.get(4)?, home: r.get(5)?, away_id: r.get(6)?,
                    away: r.get(7)?, status: r.get(8)?, score: pair(r.get(9)?, r.get(10)?), half: pair(r.get(11)?, r.get(12)?), stats: r.get(13)?,
                    events: r.get(14)?, match_id: r.get(15)?, applied: r.get(16)?,
                })
            })
            .unwrap()
            .flatten()
            .collect();
        v
    };
    if rows.is_empty() {
        return false;
    }

    // Matches already there from a better source, the seasons they cover and the names of their teams.
    let mut better: HashMap<(i64, i64), Vec<(i64, i64, String)>> = HashMap::new();
    let mut covered: HashSet<String> = HashSet::new();
    let mut names: HashMap<i64, String> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT id,season,utc,home_id,away_id,status,home FROM matches WHERE league=?1 AND id<?2 ORDER BY utc").unwrap();
        let v = st.query_map(params![l.key, s.games], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, String>(5)?, r.get::<_, String>(6)?))
        });
        for (id, season, utc, h, a, status, home) in v.unwrap().flatten() {
            better.entry((h, a)).or_default().push((id, utc, status));
            covered.insert(season);
            names.insert(h, home);
        }
    }
    let games: Vec<(i64, String, String)> = rows.iter().map(|g| (g.utc / 86400, g.home.clone(), g.away.clone())).collect();
    let map = teams::vote_ext(conn, &format!("{}:{}", s.name, l.key), l.key, s.games, &games);

    let mut changed = false;
    for g in &rows {
        let team = |id: i64, name: &str| {
            let id = map.get(name).copied().unwrap_or(s.teams + id);
            (id, names.get(&id).cloned().unwrap_or_else(|| name.to_string()))
        };
        let ((h, home), (a, away)) = (team(g.home_id, &g.home), team(g.away_id, &g.away));
        let twin = better.get(&(h, a)).and_then(|v| v.iter().map(|m| (m, (m.1 - g.utc).abs())).filter(|(_, d)| *d < SAME_GAME).min_by_key(|(_, d)| *d)).map(|(m, _)| m);
        let target = match twin {
            Some((id, _, status)) => {
                // The result often arrives here first: FotMob will confirm it.
                if let (Some((hg, ag)), true, true) = (g.score, matches!(status.as_str(), "sched" | "live"), matches!(g.status.as_str(), "live" | "ft")) {
                    changed |= conn
                        .execute("UPDATE matches SET status=?2, hg=?3, ag=?4 WHERE id=?1 AND (status,hg,ag) IS NOT (?2,?3,?4)", params![id, g.status, hg, ag])
                        .unwrap_or(0)
                        > 0;
                }
                Some(*id)
            }
            None if !covered.contains(&g.season) => {
                let id = s.games + g.ext_id;
                changed |= conn
                    .execute(
                        "INSERT INTO matches(id,league,season,round,utc,home_id,home,away_id,away,status,hg,ag) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
                         ON CONFLICT(id) DO UPDATE SET league=?2, season=?3, round=?4, utc=?5, home_id=?6, home=?7, away_id=?8, away=?9, status=?10, hg=?11, ag=?12
                         WHERE (utc,home_id,away_id,status,hg,ag) IS NOT (?5,?6,?8,?10,?11,?12)",
                        params![id, l.key, g.season, g.round, g.utc, h, home, a, away, g.status, g.score.map(|x| x.0), g.score.map(|x| x.1)],
                    )
                    .unwrap_or(0)
                    > 0;
                Some(id)
            }
            None => None,
        };
        let moved = g.match_id != target;
        if moved {
            let _ = conn.execute("UPDATE ext_games SET match_id=?3, applied=0 WHERE source=?1 AND ext_id=?2", params![s.name, g.ext_id, target]);
        }
        if let (Some(mid), "ft", true) = (target, g.status.as_str(), moved || !g.applied) {
            changed |= apply(conn, s, g, mid);
        }
    }
    changed | drop_backups(conn, l, s, &covered)
}

/// Writes statistics, events and half-time score in the tables of the models, unless FotMob has given its final details.
fn apply(conn: &Connection, s: &Source, g: &Row, mid: i64) -> bool {
    let _ = conn.execute("UPDATE ext_games SET applied=1 WHERE source=?1 AND ext_id=?2", params![s.name, g.ext_id]);
    let done: bool = conn.query_row("SELECT details_final FROM matches WHERE id=?1", params![mid], |r| r.get(0)).unwrap_or(true);
    if done {
        return false;
    }
    let empty = |table: &str| !conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE match_id=?1)"), params![mid], |r| r.get::<_, bool>(0)).unwrap_or(false);
    // The second source knows less than the first: it only fills the gaps.
    let first = s.games == BACKUP;
    if let Some(v) = g.stats.as_deref().and_then(|x| serde_json::from_str::<Vec<(String, f64, f64)>>(x).ok()).filter(|_| first || empty("stats")) {
        save_stats(conn, mid, &v);
    }
    if let Some(v) = g.events.as_deref().and_then(|x| serde_json::from_str::<Vec<Event>>(x).ok()).filter(|_| first || empty("events")) {
        let _ = conn.execute("DELETE FROM events WHERE match_id=?1", params![mid]);
        for (i, e) in v.iter().enumerate() {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO events VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![mid, i as i64, e.kind, e.minute, e.added, e.home, e.player_id.map(|p| p + s.teams * 10), e.player, e.card, e.penalty, e.own_goal],
            );
        }
    }
    if let Some((h, a)) = g.half {
        let _ = conn.execute(
            "INSERT INTO match_info(match_id,ht_hg,ht_ag) VALUES(?1,?2,?3) ON CONFLICT(match_id) DO UPDATE SET ht_hg=IFNULL(ht_hg,?2), ht_ag=IFNULL(ht_ag,?3)",
            params![mid, h, a],
        );
    }
    true
}

/// Removes the stand-in rows of the seasons that arrived from a better source (and those the source deleted). Odds typed
/// in and forecasts move to the real match.
fn drop_backups(conn: &Connection, l: &League, s: &Source, covered: &HashSet<String>) -> bool {
    let old: Vec<(i64, String, bool, Option<i64>)> = {
        let mut st = conn
            .prepare(
                "SELECT m.id, m.season, g.ext_id IS NULL, g.match_id FROM matches m LEFT JOIN ext_games g ON g.source=?2 AND g.ext_id=m.id-?3
                 WHERE m.league=?1 AND m.id BETWEEN ?3 AND ?4",
            )
            .unwrap();
        let v = st.query_map(params![l.key, s.name, s.games, s.games + SPAN - 1], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().flatten().collect();
        v
    };
    let mut changed = false;
    for (id, season, gone, twin) in old {
        if !gone && !covered.contains(&season) {
            continue;
        }
        if let Some(new) = twin.filter(|t| *t != id) {
            for t in ["user_odds", "predictions"] {
                let _ = conn.execute(&format!("UPDATE OR REPLACE {t} SET match_id=?2 WHERE match_id=?1"), params![id, new]);
            }
        }
        for t in ["matches WHERE id", "match_info WHERE match_id", "stats WHERE match_id", "events WHERE match_id", "lineup WHERE match_id", "weather WHERE match_id"] {
            let _ = conn.execute(&format!("DELETE FROM {t}=?1"), params![id]);
        }
        changed = true;
    }
    changed
}

/// ESPN match for a row of `matches`.
pub fn espn_id(conn: &Connection, mid: i64) -> Option<i64> {
    conn.query_row("SELECT ext_id FROM ext_games WHERE source='espn' AND match_id=?1", params![mid], |r| r.get(0)).optional().ok().flatten()
}

/// Current id of a match: a stand-in row may have been replaced by FotMob's (the bet slip and the open match still
/// remember the old id).
pub fn current_id(conn: &Connection, id: i64) -> i64 {
    let Some(s) = SOURCES.iter().find(|s| (s.games..s.games + SPAN).contains(&id)) else { return id };
    conn.query_row("SELECT match_id FROM ext_games WHERE source=?1 AND ext_id=?2 AND match_id IS NOT NULL", params![s.name, id - s.games], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
        .unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leagues;

    fn game(ext_id: i64, utc: i64, home: (i64, &str), away: (i64, &str), score: Option<(i64, i64)>) -> Game {
        let goal = |minute, home| Event {
            kind: "Goal".into(), minute, added: None, home, player_id: Some(7), player: Some("Player".into()), card: None, penalty: false, own_goal: false,
        };
        let events: Vec<Event> = score.map(|(h, a)| (0..h).map(|_| goal(10, true)).chain((0..a).map(|_| goal(80, false))).collect()).unwrap_or_default();
        Game {
            ext_id, season: "2026/2027".into(), round: None, utc, home_id: home.0, home: home.1.into(), away_id: away.0, away: away.1.into(),
            status: if score.is_some() { "ft" } else { "sched" }.into(), score, half: score.and_then(|s| half_time(&events, s)), venue: None, city: None,
            stats: if score.is_some() { vec![("corners".into(), 5.0, 3.0)] } else { vec![] }, events,
        }
    }

    fn fotmob(conn: &Connection, id: i64, utc: i64, h: (i64, &str), a: (i64, &str)) {
        conn.execute(
            "INSERT INTO matches(id,league,season,utc,home_id,home,away_id,away,status) VALUES(?1,'seriea','2026/2027',?2,?3,?4,?5,?6,'sched')",
            params![id, utc, h.0, h.1, a.0, a.1],
        )
        .unwrap();
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn stand_ins_then_fotmob() {
        let dir = std::env::temp_dir().join(format!("glassbet-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ext.db");
        let _ = std::fs::remove_file(&path);
        let conn = db::open(&path).unwrap();
        let l = leagues::by_key("seriea").unwrap();
        let (day, inter, roma, lazio) = (86400, (110, "Internazionale"), (104, "AS Roma"), (112, "Lazio"));
        let games = [game(1, 100 * day, inter, roma, Some((2, 1))), game(2, 107 * day, roma, lazio, None), game(3, 114 * day, lazio, inter, None)];

        // Without FotMob the matches come in as stand-ins, with statistics and events.
        assert!(save(&conn, "espn", l.key, None, &games));
        assert!(!save(&conn, "espn", l.key, None, &games), "reading the same again is not a change");
        assert!(link(&conn, l));
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM matches WHERE id>=1000000000000"), 3);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM events WHERE match_id=1000000000001"), 3);
        assert_eq!(count(&conn, "SELECT ht_hg*10+ht_ag FROM match_info WHERE match_id=1000000000001"), 20);
        assert!(!link(&conn, l), "nothing new, nothing changes");
        conn.execute("INSERT INTO user_odds VALUES(1000000000002,'ft|1x2:1',2.1)", []).unwrap();

        // FotMob arrives: the stand-ins go, odds and data move to the real match.
        fotmob(&conn, 11, 100 * day + 3600, (8636, "Inter"), (8686, "Roma"));
        fotmob(&conn, 12, 108 * day, (8686, "Roma"), (8543, "Lazio"));
        fotmob(&conn, 13, 114 * day, (8543, "Lazio"), (8636, "Inter"));
        assert!(link(&conn, l));
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM matches"), 3);
        assert_eq!(count(&conn, "SELECT match_id FROM user_odds"), 12);
        assert_eq!(count(&conn, "SELECT hg*10+ag FROM matches WHERE id=11 AND status='ft'"), 21);
        assert_eq!(count(&conn, "SELECT CAST(home AS INTEGER) FROM stats WHERE match_id=11 AND key='corners'"), 5);
        assert_eq!(current_id(&conn, 1_000_000_000_002), 12);
        assert_eq!(espn_id(&conn, 13), Some(3));

        // The second source duplicates nothing and takes nothing away from the first.
        let mut liga = game(77, 100 * day, (5, "Inter Mailand"), (6, "AS Rom"), Some((2, 1)));
        liga.stats.clear();
        liga.events.truncate(1);
        assert!(save(&conn, "openligadb", l.key, None, &[liga]));
        link(&conn, l);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM matches"), 3);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM events WHERE match_id=11"), 3);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
