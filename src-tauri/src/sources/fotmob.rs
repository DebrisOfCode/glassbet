//! FotMob: calendar, results, xG, statistics by half, events, shots, line-ups, players out, referee with their averages,
//! stadium and weather. No key needed.
//!
//! The public pages are read: `robots.txt` allows them and they already contain the data. The API (`/api/*`) is closed to
//! automated clients and answers 403 since November 2026 (anti-bot check): it is neither used nor worked around.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// `slug`: last part of the address ("liga-portugal"). With a wrong one FotMob redirects to the right one, but loses the
/// season.
pub fn league_url(id: u32, slug: &str, season: Option<&str>) -> String {
    let base = format!("https://www.fotmob.com/leagues/{id}/matches/{slug}");
    match season {
        Some(s) => format!("{base}?season={}", s.replace('/', "-")),
        None => base,
    }
}

pub fn match_url(id: i64) -> String {
    format!("https://www.fotmob.com/match/{id}")
}

pub fn team_url(id: i64) -> String {
    format!("https://www.fotmob.com/teams/{id}/fixtures/team")
}

/// Data embedded in the page (`__NEXT_DATA__`): same shape as the answers of the API. The parts common to the whole site
/// and the duplicates, which weigh more than the data, are dropped.
pub fn page_data(html: &str) -> Option<Value> {
    let tag = html.find("id=\"__NEXT_DATA__\"")?;
    let start = tag + html[tag..].find('>')? + 1;
    let end = start + html[start..].find("</script>")?;
    let mut page: Value = serde_json::from_str(&html[start..end]).ok()?;
    let mut data = page["props"]["pageProps"].take();
    // The page of a team keeps its data under "fallback" → "team-8534".
    if let Some(team) = data["fallback"].as_object_mut().and_then(|f| f.values_mut().find(|x| x["fixtures"].is_object())) {
        data = team.take();
    }
    let o = data.as_object_mut()?;
    for k in ["appFallback", "overview", "transfers", "seasons", "seo", "nav", "tabs", "QAData"] {
        o.remove(k);
    }
    (o.contains_key("content") || o.contains_key("fixtures")).then_some(data)
}

fn ts(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp())
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        // "333 (82%)" → 333; "1.01" → 1.01
        Value::String(s) => s.split_whitespace().next()?.trim_end_matches('%').parse().ok(),
        _ => None,
    }
}

fn id(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// Name to show: in women's leagues FotMob adds " (W)", which the context makes redundant.
fn clean(name: &str) -> &str {
    name.strip_suffix(" (W)").unwrap_or(name)
}

/// Seasons available for the league, latest first.
pub fn seasons(v: &Value) -> Vec<String> {
    v["allAvailableSeasons"]
        .as_array()
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// What the page of a league says about the season beyond its matches.
#[derive(Default, Serialize, Deserialize)]
pub struct SeasonInfo {
    /// Points deducted (negative), by team.
    pub deductions: HashMap<i64, i32>,
    /// Teams going straight down; `None` if the page does not say.
    pub down: Option<usize>,
    /// Teams that lost a knock-out match on penalties, which the score does not show.
    pub out: Vec<i64>,
}

fn season_info(v: &Value) -> SeasonInfo {
    let data = &v["table"][0]["data"];
    let rows = data["table"]["all"].as_array().into_iter().flatten();
    let deductions = rows.filter_map(|r| Some((id(&r["id"])?, r["deduction"].as_i64().filter(|d| *d != 0)? as i32))).collect();
    let places = |key: &str| {
        let legend = data["legend"].as_array()?;
        Some(legend.iter().filter(|x| x["tKey"] == key).filter_map(|x| x["indices"].as_array()).map(Vec::len).sum::<usize>())
    };
    // A league that only has relegation play-offs still lists them: no straight relegation at all is a real zero.
    let down = places("relegation").filter(|n| *n > 0 || places("relegationqual").is_some_and(|q| q > 0));
    let matches = v["fixtures"]["allMatches"].as_array().into_iter().flatten();
    let out = matches.filter(|m| m["round"] != "bronze").filter_map(|m| id(&m["eliminatedTeamId"])).collect();
    SeasonInfo { deductions, down, out }
}

pub fn save_info(conn: &Connection, league: &str, season: &str, v: &Value) {
    let info = serde_json::to_string(&season_info(v)).unwrap_or_default();
    let _ = conn.execute("INSERT OR REPLACE INTO season_info(league,season,body) VALUES(?1,?2,?3)", params![league, season, info]);
}

/// Inserts or updates the matches of a season. Returns how many it read.
pub fn ingest_league(conn: &Connection, league: &str, season: &str, v: &Value) -> usize {
    let Some(all) = v["fixtures"]["allMatches"].as_array() else { return 0 };
    save_info(conn, league, season, v);
    let mut n = 0;
    for m in all {
        let (Some(mid), Some(utc)) = (id(&m["id"]), m["status"]["utcTime"].as_str().and_then(ts)) else { continue };
        let st = &m["status"];
        let status = if st["cancelled"].as_bool() == Some(true) {
            "canc"
        } else if st["finished"].as_bool() == Some(true) {
            "ft"
        } else if st["started"].as_bool() == Some(true) {
            "live"
        } else {
            "sched"
        };
        let (hg, ag) = st["scoreStr"]
            .as_str()
            .and_then(|s| s.split_once('-'))
            .and_then(|(a, b)| Some((a.trim().parse::<i64>().ok()?, b.trim().parse::<i64>().ok()?)))
            .map(|(a, b)| (Some(a), Some(b)))
            .unwrap_or((None, None));
        let round = m["round"].as_str().map(String::from).or_else(|| m["round"].as_i64().map(|r| r.to_string()));
        let _ = conn.execute(
            "INSERT INTO matches(id,league,season,round,utc,home_id,home,away_id,away,status,hg,ag)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
             ON CONFLICT(id) DO UPDATE SET league=?2,season=?3,round=?4,utc=?5,home_id=?6,home=?7,
               away_id=?8,away=?9,status=?10,hg=?11,ag=?12",
            params![
                mid, league, season, round, utc,
                id(&m["home"]["id"]).unwrap_or(0), clean(m["home"]["name"].as_str().unwrap_or("")),
                id(&m["away"]["id"]).unwrap_or(0), clean(m["away"]["name"].as_str().unwrap_or("")),
                status, hg, ag
            ],
        );
        n += 1;
    }
    n
}

/// Extracts everything useful from the page of a match.
pub fn ingest_match(conn: &Connection, mid: i64, v: &Value) {
    let c = &v["content"];
    let finished = v["header"]["status"]["finished"].as_bool() == Some(true);
    let tx = conn.unchecked_transaction().ok();

    // --- Events: goals, cards, substitutions; goals before the "Half" event belong to the first half.
    let _ = conn.execute("DELETE FROM events WHERE match_id=?1", params![mid]);
    let (mut ht_h, mut ht_a, mut first_half) = (0i64, 0i64, true);
    if let Some(evs) = c["matchFacts"]["events"]["events"].as_array() {
        for (i, e) in evs.iter().enumerate() {
            let kind = e["type"].as_str().unwrap_or("");
            if kind == "Half" {
                first_half = false;
            }
            let is_home = e["isHome"].as_bool();
            if kind == "Goal" && first_half {
                match is_home {
                    Some(true) => ht_h += 1,
                    Some(false) => ht_a += 1,
                    None => {}
                }
            }
            let pen = e["goalDescriptionKey"].as_str().map(|k| k.contains("penalty")).unwrap_or(false)
                || e["shotmapEvent"]["situation"].as_str() == Some("Penalty");
            let _ = conn.execute(
                "INSERT OR REPLACE INTO events VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![
                    mid, i as i64, kind, e["time"].as_i64(), e["overloadTime"].as_i64(),
                    is_home.map(|b| b as i64), id(&e["player"]["id"]), e["player"]["name"].as_str(),
                    e["card"].as_str(), pen as i64, e["ownGoal"].as_bool().unwrap_or(false) as i64
                ],
            );
        }
    }

    // --- Statistics by period (every key, even those the models do not use yet).
    let mut xg = [None, None, None, None];
    if let Some(periods) = c["stats"]["Periods"].as_object() {
        let _ = conn.execute("DELETE FROM stats WHERE match_id=?1", params![mid]);
        for (period, p) in periods {
            for group in p["stats"].as_array().into_iter().flatten() {
                for s in group["stats"].as_array().into_iter().flatten() {
                    let (Some(key), Some(pair)) = (s["key"].as_str(), s["stats"].as_array()) else { continue };
                    if pair.len() != 2 {
                        continue;
                    }
                    let (h, a) = (num(&pair[0]), num(&pair[1]));
                    if h.is_none() && a.is_none() {
                        continue;
                    }
                    if key == "expected_goals" {
                        match period.as_str() {
                            "All" => (xg[0], xg[1]) = (h, a),
                            "FirstHalf" => (xg[2], xg[3]) = (h, a),
                            _ => {}
                        }
                    }
                    let _ = conn.execute(
                        "INSERT OR REPLACE INTO stats VALUES(?1,?2,?3,?4,?5)",
                        params![mid, period, key, h, a],
                    );
                }
            }
        }
    }

    // --- Shots with the xG of each player (for the goalscorer markets).
    if let Some(shots) = c["shotmap"]["shots"].as_array() {
        let _ = conn.execute("DELETE FROM shots WHERE match_id=?1", params![mid]);
        for s in shots {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO shots VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    mid, id(&s["id"]), id(&s["teamId"]), id(&s["playerId"]), s["playerName"].as_str(),
                    s["min"].as_i64(), s["expectedGoals"].as_f64(), s["situation"].as_str(),
                    s["eventType"].as_str(), s["isOnTarget"].as_bool().map(|b| b as i64)
                ],
            );
        }
    }

    // --- Line-ups (official, or the last ones fielded), bench and players out.
    let lu = &c["lineup"];
    let _ = conn.execute("DELETE FROM lineup WHERE match_id=?1", params![mid]);
    for side in ["homeTeam", "awayTeam"] {
        let t = &lu[side];
        let Some(tid) = id(&t["id"]) else { continue };
        let lists = [("start", &t["starters"]), ("sub", &t["subs"]), ("out", &t["unavailable"])];
        for (role, list) in lists {
            for p in list.as_array().into_iter().flatten() {
                let subs = p["performance"]["substitutionEvents"].as_array();
                let t_of = |kind: &str| {
                    subs.and_then(|a| a.iter().find(|e| e["type"].as_str() == Some(kind)))
                        .and_then(|e| e["time"].as_i64())
                };
                let minutes = if !finished {
                    None
                } else {
                    match role {
                        "start" => Some(t_of("subOut").unwrap_or(90).min(90)),
                        "sub" => t_of("subIn").map(|t| (90 - t.min(90)).max(1)),
                        _ => None,
                    }
                };
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO lineup VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        mid, tid, id(&p["id"]).unwrap_or(0), p["name"].as_str(), role,
                        p["usualPlayingPositionId"].as_i64().or(p["positionId"].as_i64()),
                        p["marketValue"].as_f64(),
                        p["unavailability"]["type"].as_str(), p["unavailability"]["expectedReturn"].as_str(),
                        minutes
                    ],
                );
            }
        }
    }

    // --- Info: stadium, referee (with their season averages), weather.
    let ib = &c["matchFacts"]["infoBox"];
    let rs = ib["Referee"]["stats"].as_array();
    let ref_stat = |kind: &str| -> Option<f64> {
        rs.and_then(|a| a.iter().find(|s| s["type"].as_str() == Some(kind))).and_then(|s| s["value"].as_f64())
    };
    let referee = ib["Referee"]["text"].as_str().filter(|s| !s.is_empty());
    let _ = conn.execute(
        "INSERT OR REPLACE INTO match_info VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)",
        params![
            mid,
            finished.then_some(ht_h), finished.then_some(ht_a),
            xg[0], xg[1], xg[2], xg[3],
            ib["Stadium"]["name"].as_str(), ib["Stadium"]["city"].as_str(),
            ib["Stadium"]["lat"].as_f64(), ib["Stadium"]["long"].as_f64(), ib["Stadium"]["capacity"].as_i64(),
            referee, id(&ib["Referee"]["id"]),
            ref_stat("matches"), ref_stat("yellowCards"), ref_stat("redCards"), ref_stat("penalties"), ref_stat("fouls"),
            (!c["weather"].is_null()).then(|| c["weather"].to_string()),
            lu["lineupType"].as_str(), lu["homeTeam"]["formation"].as_str(), lu["awayTeam"]["formation"].as_str()
        ],
    );

    let _ = conn.execute(
        "UPDATE matches SET details_at=?2, details_final=?3 WHERE id=?1",
        params![mid, crate::db::now(), finished as i64],
    );
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
}

/// Full calendar of a team (every competition): for rest days and cups.
pub fn ingest_team(conn: &Connection, team: i64, v: &Value) {
    let Some(list) = v["fixtures"]["allFixtures"]["fixtures"].as_array() else { return };
    for f in list {
        let (Some(mid), Some(utc)) = (id(&f["id"]), f["status"]["utcTime"].as_str().and_then(ts)) else { continue };
        let _ = conn.execute(
            "INSERT OR REPLACE INTO team_fixtures VALUES(?1,?2,?3,?4,?5)",
            params![
                team, mid, utc, f["tournament"]["name"].as_str(),
                f["status"]["finished"].as_bool().unwrap_or(false) as i64
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_of_a_league() {
        let v = serde_json::json!({
            "table": [{"data": {
                "legend": [{"tKey": "championsleague", "indices": [0, 1]}, {"tKey": "relegationqual", "indices": [15]}, {"tKey": "relegation", "indices": [16, 17]}],
                "table": {"all": [{"id": 8650, "deduction": null}, {"id": "8455", "deduction": -8}]}
            }}],
            "fixtures": {"allMatches": [
                {"id": "1", "round": "semi", "eliminatedTeamId": 8650, "home": {"id": "8650", "name": "Team A (W)"}, "away": {"id": "8455", "name": "Team B"},
                 "status": {"utcTime": "2026-12-20T14:00:00.000Z", "finished": true, "started": true, "scoreStr": "1 - 1"}},
                {"id": "2", "round": "bronze", "eliminatedTeamId": 8455, "status": {}}
            ]}
        });
        let info = season_info(&v);
        assert_eq!(info.deductions, HashMap::from([(8455, -8)]));
        assert_eq!((info.down, info.out), (Some(2), vec![8650]));
        assert_eq!(season_info(&serde_json::json!({})).down, None);

        let c = crate::db::open(std::path::Path::new(":memory:")).unwrap();
        assert_eq!(ingest_league(&c, "wsl", "2026/2027", &v), 1);
        let row: (String, String, i64) = c.query_row("SELECT home, status, hg FROM matches", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(row, ("Team A".into(), "ft".into(), 1));
    }
}
