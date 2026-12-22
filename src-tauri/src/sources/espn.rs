//! ESPN (public APIs of the site, no key). One scoreboard per month holds every match of a league: for football results,
//! corners, shots, cards, goals with their minute and DraftKings odds of the upcoming ones; for NBA and WNBA results by
//! quarter and odds. The page of a match adds line-ups and closing odds (football), injuries and ESPN's own forecast
//! (basketball).

use super::ext::{self, Event, Game};
use super::teams;
use crate::leagues::{self, League, Sport};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::collections::HashMap;

/// ESPN ids of basketball games are shifted so that they do not clash with FotMob's.
pub const GAME_OFFSET: i64 = 2_000_000_000_000;

/// Team ids: ESPN uses small numbers, repeated between NBA and WNBA, so they are shifted by league.
pub fn team_offset(slug: &str) -> i64 {
    match slug {
        "wnba" => 21_000_000,
        _ => 20_000_000,
    }
}

const SITE: &str = "https://site.api.espn.com/apis/site/v2/sports";

fn sport(l: &League) -> &'static str {
    if l.sport == Sport::Basket { "basketball" } else { "soccer" }
}

/// Scoreboard of a month ("YYYYMM").
pub fn month_url(l: &League, slug: &str, month: &str) -> String {
    format!("{SITE}/{}/{slug}/scoreboard?dates={month}&limit=1000", sport(l))
}

pub fn summary_url(l: &League, slug: &str, espn_id: i64) -> String {
    format!("{SITE}/{}/{slug}/summary?event={espn_id}", sport(l))
}

/// Months in which a season is played, "YYYYMM".
pub fn months(l: &League, season: &str) -> Vec<String> {
    let Some(y) = leagues::start_year(season).and_then(|y| y.parse::<i32>().ok()) else { return vec![] };
    let span = |y: i32, m: std::ops::RangeInclusive<u32>| m.map(move |m| format!("{y}{m:02}"));
    if l.calendar_year {
        return span(y, 3..=11).collect();
    }
    let start = if l.sport == Sport::Basket { 10 } else { 7 };
    span(y, start..=12).chain(span(y + 1, 1..=6)).collect()
}

/// Start and end of a month of the scoreboard (ESPN's days run from midnight to midnight on the US East Coast).
pub fn month_bounds(month: &str) -> (i64, i64) {
    let start = |y: i32, m: u32| chrono::NaiveDate::from_ymd_opt(y, m, 1).and_then(|d| d.and_hms_opt(5, 0, 0)).map_or(0, |d| d.and_utc().timestamp());
    let (y, m) = (month.get(..4).and_then(|y| y.parse().ok()).unwrap_or(1970), month.get(4..).and_then(|m| m.parse().ok()).unwrap_or(1));
    (start(y, m), if m == 12 { start(y + 1, 1) } else { start(y, m + 1) })
}

/// A month of NBA weighs over 4 MB, nearly all links, logos and TV listings: only the rest is kept.
pub fn slim(body: &str) -> Option<String> {
    const DROP: &[&str] = &[
        "links", "link", "href", "logo", "logos", "images", "uid", "broadcast", "broadcasts", "geoBroadcasts", "headlines", "highlights", "tickets",
        "leaders", "format", "playByPlayAthletes", "recent", "records", "color", "alternateColor", "headshot", "seasonType", "weather", "attendance",
    ];
    fn strip(v: &mut Value) {
        match v {
            Value::Object(o) => {
                o.retain(|k, _| !DROP.contains(&k.as_str()));
                o.values_mut().for_each(strip);
            }
            Value::Array(a) => a.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut v: Value = serde_json::from_str(body).ok()?;
    v["events"].as_array()?;
    strip(&mut v);
    Some(v.to_string())
}

pub fn core_odds_url(slug: &str, espn_id: i64) -> String {
    format!("https://sports.core.api.espn.com/v2/sports/basketball/leagues/{slug}/events/{espn_id}/competitions/{espn_id}/odds")
}

pub fn athlete_url(slug: &str, player: i64) -> String {
    format!("https://site.web.api.espn.com/apis/common/v3/sports/basketball/{slug}/athletes/{player}/overview")
}

pub fn standings_url(slug: &str) -> String {
    format!("https://site.api.espn.com/apis/v2/sports/basketball/{slug}/standings")
}

fn ts(s: &str) -> Option<i64> {
    // "2026-11-02T00:00Z" (no seconds) or a full RFC 3339 date.
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp())
        .or_else(|| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%MZ").ok().map(|d| d.and_utc().timestamp()))
}

fn id(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().trim_start_matches(['o', 'u']).parse().ok(),
        _ => None,
    }
}

/// American odds ("+150", "-180", 150) → decimal.
pub fn american(v: &Value) -> Option<f64> {
    let a = match v {
        Value::String(s) if s.eq_ignore_ascii_case("even") || s.eq_ignore_ascii_case("ev") => 100.0,
        _ => num(v)?,
    };
    if a >= 100.0 {
        Some(1.0 + a / 100.0)
    } else if a <= -100.0 {
        Some(1.0 + 100.0 / -a)
    } else {
        None
    }
}

/// Of an event, or of a competition inside it: both say it the same way. A postponed match is "post" too, but not completed.
fn status(e: &Value) -> &'static str {
    let t = &e["status"]["type"];
    let name = t["name"].as_str().unwrap_or("");
    if name.contains("POSTPONED") || name.contains("CANCELED") || name.contains("CANCELLED") || name.contains("SUSPENDED") {
        "canc"
    } else if t["completed"].as_bool() == Some(true) {
        "ft"
    } else if t["state"].as_str() == Some("in") {
        "live"
    } else {
        "sched"
    }
}

fn side<'a>(c: &'a Value, which: &str) -> Option<&'a Value> {
    c["competitors"].as_array()?.iter().find(|x| x["homeAway"].as_str() == Some(which))
}

// ---------------------------------------------------------------- Football

fn sides(c: &Value) -> Option<(&Value, &Value)> {
    Some((side(c, "home")?, side(c, "away")?))
}

/// "45'+2'" → (45, Some(2)).
fn clock(s: &str) -> Option<(i64, Option<i64>)> {
    let mut it = s.split('+').map(|x| x.trim().trim_end_matches('\'').parse::<i64>().ok());
    Some((it.next()??, it.next().flatten()))
}

/// ESPN statistics under the key FotMob uses, which is the one the models read.
fn stat_key(name: &str) -> Option<&'static str> {
    Some(match name {
        "wonCorners" => "corners",
        "yellowCards" => "yellow_cards",
        "redCards" => "red_cards",
        "foulsCommitted" => "fouls",
        "totalShots" => "total_shots",
        "shotsOnTarget" => "ShotsOnTarget",
        "offsides" => "Offsides",
        "possessionPct" => "BallPossesion",
        "saves" => "keeper_saves",
        _ => return None,
    })
}

/// Pairs the statistics of the two teams.
fn paired(h: &Value, a: &Value) -> Vec<(String, f64, f64)> {
    let read = |x: &Value| -> HashMap<&'static str, f64> {
        x["statistics"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((stat_key(s["name"].as_str()?)?, num(&s["displayValue"])?)))
            .collect()
    };
    let (h, a) = (read(h), read(a));
    let mut v: Vec<(String, f64, f64)> = h.iter().filter_map(|(k, x)| Some((k.to_string(), *x, *a.get(k)?))).collect();
    v.sort_by(|x, y| x.0.cmp(&y.0));
    v
}

/// Matches of a scoreboard. The finished ones also have statistics, goals and cards.
pub fn soccer_games(l: &League, v: &Value) -> Vec<Game> {
    let mut out = Vec::new();
    for e in v["events"].as_array().into_iter().flatten() {
        let c = &e["competitions"][0];
        let (Some(ext_id), Some(utc), Some((h, a)), Some(year)) = (id(&e["id"]), e["date"].as_str().and_then(ts), sides(c), e["season"]["year"].as_i64()) else { continue };
        let (Some(home_id), Some(away_id)) = (id(&h["team"]["id"]), id(&a["team"]["id"])) else { continue };
        let name = |x: &Value| x["team"]["displayName"].as_str().unwrap_or("").to_string();
        let status = status(e);
        let score = (status == "ft" || status == "live").then(|| Some((num(&h["score"])? as i64, num(&a["score"])? as i64))).flatten();
        let (mut stats, mut events) = (Vec::new(), Vec::new());
        if status == "ft" {
            for d in c["details"].as_array().into_iter().flatten().filter(|d| d["shootout"].as_bool() != Some(true)) {
                let Some((minute, added)) = d["clock"]["displayValue"].as_str().and_then(clock) else { continue };
                let on = |k: &str| d[k].as_bool() == Some(true);
                let card = if on("redCard") { Some("Red") } else if on("yellowCard") { Some("Yellow") } else { None };
                if card.is_none() && !on("scoringPlay") {
                    continue;
                }
                let player = &d["athletesInvolved"][0];
                events.push(Event {
                    kind: if card.is_some() { "Card" } else { "Goal" }.into(), minute, added, home: id(&d["team"]["id"]) == Some(home_id),
                    player_id: id(&player["id"]), player: player["displayName"].as_str().map(String::from),
                    card: card.map(String::from), penalty: on("penaltyKick"), own_goal: on("ownGoal"),
                });
            }
            stats = paired(h, a);
            // Cards are among the events, not among the statistics.
            if stats.iter().any(|s| s.0 == "corners") {
                let cards = |k: &str, home: bool| events.iter().filter(|x| x.home == home && x.card.as_deref() == Some(k)).count() as f64;
                stats.push(("yellow_cards".into(), cards("Yellow", true), cards("Yellow", false)));
                stats.push(("red_cards".into(), cards("Red", true), cards("Red", false)));
            }
        }
        out.push(Game {
            ext_id, season: if l.calendar_year { year.to_string() } else { format!("{year}/{}", year + 1) }, round: None, utc,
            home_id, home: name(h), away_id, away: name(a), status: status.into(), score, half: score.and_then(|s| ext::half_time(&events, s)),
            venue: c["venue"]["fullName"].as_str().map(String::from), city: c["venue"]["address"]["city"].as_str().map(String::from),
            stats, events,
        });
    }
    out
}

/// 1X2 and Over/Under odds. After kick-off the last ones read before it stay, and serve as closing odds.
struct SoccerOdds {
    ml: [Option<f64>; 3],
    line: Option<f64>,
    ou: [Option<f64>; 2],
}

fn save_soccer_odds(conn: &Connection, eid: i64, league: &str, utc: i64, home: &str, away: &str, status: &str, o: SoccerOdds) {
    if o.ml[0].is_none() && o.line.is_none() {
        return;
    }
    let _ = conn.execute(
        "INSERT INTO espn_odds VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
         ON CONFLICT(event_id) DO UPDATE SET utc=?3, status=?6, o1=?7, ox=?8, o2=?9, line=?10, o_over=?11, o_under=?12, fetched_at=?13
         WHERE ?6='sched' OR o1 IS NULL",
        params![eid, league, utc, home, away, status, o.ml[0], o.ml[1], o.ml[2], o.line, o.ou[0], o.ou[1], crate::db::now()],
    );
}

/// Scoreboard of a month of football: matches in `ext_games`, odds in `espn_odds`. True if something changed.
pub fn ingest_soccer_month(conn: &Connection, l: &League, month: &str, v: &Value) -> bool {
    let tx = conn.unchecked_transaction().ok();
    let changed = ext::save(conn, "espn", l.key, Some(month_bounds(month)), &soccer_games(l, v));
    for e in v["events"].as_array().into_iter().flatten().filter(|e| status(e) == "sched") {
        let c = &e["competitions"][0];
        let (Some(eid), Some(utc), Some((h, a))) = (id(&e["id"]), e["date"].as_str().and_then(ts), sides(c)) else { continue };
        let Some(o) = c["odds"].as_array().and_then(|a| a.iter().find(|x| x.is_object())) else { continue };
        let pick = |x: &Value| american(&x["close"]["odds"]).or_else(|| american(&x["open"]["odds"]));
        let (ml, tot) = (&o["moneyline"], &o["total"]);
        save_soccer_odds(
            conn, eid, l.key, utc, h["team"]["displayName"].as_str().unwrap_or(""), a["team"]["displayName"].as_str().unwrap_or(""), "sched",
            SoccerOdds {
                ml: [pick(&ml["home"]), pick(&ml["draw"]).or_else(|| american(&o["drawOdds"]["moneyLine"])), pick(&ml["away"])],
                line: num(&tot["over"]["close"]["line"]).or_else(|| num(&o["overUnder"])),
                ou: [pick(&tot["over"]), pick(&tot["under"])],
            },
        );
    }
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
    changed
}

/// Position as FotMob numbers it (0 goalkeeper, 1 defender, 2 midfielder, 3 forward).
fn role(position: &str) -> Option<i64> {
    let is = |names: &[&str]| names.iter().any(|n| position.contains(n));
    if is(&["Goalkeeper"]) {
        Some(0)
    } else if is(&["Midfielder"]) {
        Some(2)
    } else if is(&["Back", "Defender", "Sweeper"]) {
        Some(1)
    } else if is(&["Forward", "Striker", "Winger", "Attacker"]) {
        Some(3)
    } else {
        None
    }
}

/// Players already seen in a team: name → (FotMob id, position). The name counts in full or as initial and surname.
fn known_players(conn: &Connection, team: i64) -> HashMap<String, (i64, Option<i64>)> {
    let mut out = HashMap::new();
    let mut st = conn.prepare("SELECT player_id, name, position_id FROM lineup WHERE team_id=?1 AND name IS NOT NULL AND player_id<?2 ORDER BY match_id").unwrap();
    for (pid, name, pos) in st.query_map(params![team, PLAYER_OFFSET], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?))).unwrap().flatten() {
        for k in player_keys(&name) {
            out.insert(k, (pid, pos));
        }
    }
    out
}

fn player_keys(name: &str) -> Vec<String> {
    let t = teams::normalize(name);
    let short = t.first().zip(t.last()).filter(|_| t.len() > 1).map(|(a, b)| format!("{}. {b}", a.chars().next().unwrap_or(' ')));
    [Some(t.join(" ")), short].into_iter().flatten().collect()
}

/// Ids of the players FotMob does not have: ESPN's, shifted beyond FotMob's.
const PLAYER_OFFSET: i64 = 100_000_000;

/// Page of a football match. Closing odds are always stored; line-ups, statistics and events only if FotMob has not
/// already given its own.
pub fn ingest_soccer_summary(conn: &Connection, l: &League, mid: i64, eid: i64, v: &Value) {
    let c = &v["header"]["competitions"][0];
    let Some((h, a)) = sides(c) else { return };
    let st = status(c);
    let tx = conn.unchecked_transaction().ok();
    if let (Some(pc), Some(utc)) = (v["pickcenter"].as_array().and_then(|x| x.first()), c["date"].as_str().and_then(ts)) {
        let line = |x: &Value, k: &str| american(&pc["moneyline"][k]["close"]["odds"]).or_else(|| american(&x["moneyLine"]));
        save_soccer_odds(
            conn, eid, l.key, utc, h["team"]["displayName"].as_str().unwrap_or(""), a["team"]["displayName"].as_str().unwrap_or(""), st,
            SoccerOdds {
                ml: [line(&pc["homeTeamOdds"], "home"), line(&pc["drawOdds"], "draw"), line(&pc["awayTeamOdds"], "away")],
                line: num(&pc["overUnder"]),
                ou: [american(&pc["overOdds"]), american(&pc["underOdds"])],
            },
        );
    }

    let row = conn.query_row(
        "SELECT m.home_id, m.away_id, m.details_final, IFNULL(i.lineup_type,'') FROM matches m LEFT JOIN match_info i ON i.match_id=m.id WHERE m.id=?1",
        params![mid],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?, r.get::<_, String>(3)?)),
    );
    if let Ok((hid, aid, false, lineup_type)) = row {
        // Minute each player came on and went off.
        let (mut came_in, mut went_out) = (HashMap::new(), HashMap::new());
        for k in v["keyEvents"].as_array().into_iter().flatten().filter(|k| k["type"]["type"].as_str() == Some("substitution")) {
            let Some((min, _)) = k["clock"]["displayValue"].as_str().and_then(clock) else { continue };
            let who = |i: usize| id(&k["participants"][i]["athlete"]["id"]);
            who(0).map(|p| came_in.insert(p, min));
            who(1).map(|p| went_out.insert(p, min));
        }
        let mut formation = [None, None];
        let mut starters = 0;
        let rosters: Vec<&Value> = v["rosters"].as_array().into_iter().flatten().filter(|r| r["roster"].as_array().is_some_and(|x| x.len() >= 11)).collect();
        if rosters.len() == 2 && lineup_type != "standard" {
            for r in rosters {
                let home = r["homeAway"].as_str() == Some("home");
                let team = if home { hid } else { aid };
                let known = known_players(conn, team);
                formation[!home as usize] = r["formation"].as_str();
                let _ = conn.execute("DELETE FROM lineup WHERE match_id=?1 AND team_id=?2 AND role<>'out'", params![mid, team]);
                for p in r["roster"].as_array().into_iter().flatten() {
                    let (Some(pid), Some(name)) = (id(&p["athlete"]["id"]), p["athlete"]["displayName"].as_str()) else { continue };
                    let old = player_keys(name).iter().find_map(|k| known.get(k)).copied();
                    let start = p["starter"].as_bool() == Some(true);
                    starters += start as i32;
                    let minutes = (st == "ft")
                        .then(|| if start { Some(went_out.get(&pid).map_or(90, |m| *m.min(&90))) } else { came_in.get(&pid).map(|m| (went_out.get(&pid).unwrap_or(&90).min(&90) - m).max(1)) })
                        .flatten();
                    let _ = conn.execute(
                        "INSERT OR REPLACE INTO lineup(match_id,team_id,player_id,name,role,position_id,minutes) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                        params![
                            mid, team, old.map_or(PLAYER_OFFSET + pid, |o| o.0), name, if start { "start" } else { "sub" },
                            p["position"]["name"].as_str().and_then(role).or(old.and_then(|o| o.1)), minutes
                        ],
                    );
                }
            }
        }
        let half = |x: &Value| x["linescores"][0]["displayValue"].as_str().and_then(|s| s.parse::<i64>().ok()).filter(|_| st == "ft");
        let venue = &v["gameInfo"]["venue"];
        let _ = conn.execute(
            "INSERT INTO match_info(match_id,ht_hg,ht_ag,stadium,city,lineup_type,home_formation,away_formation) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(match_id) DO UPDATE SET ht_hg=IFNULL(?2,ht_hg), ht_ag=IFNULL(?3,ht_ag), stadium=IFNULL(stadium,?4), city=IFNULL(city,?5),
               lineup_type=IFNULL(?6,lineup_type), home_formation=IFNULL(?7,home_formation), away_formation=IFNULL(?8,away_formation)",
            params![mid, half(h), half(a), venue["fullName"].as_str(), venue["address"]["city"].as_str(), (starters == 22).then_some("standard"), formation[0], formation[1]],
        );
        if st == "ft" {
            let box_of = |w: &str| v["boxscore"]["teams"].as_array().and_then(|t| t.iter().find(|x| x["homeAway"].as_str() == Some(w)));
            if let (Some(x), Some(y)) = (box_of("home"), box_of("away")) {
                ext::save_stats(conn, mid, &paired(x, y));
            }
        }
        // A stand-in row has nothing else to wait for; for a FotMob match its own details are still to be downloaded.
        let _ = conn.execute("UPDATE matches SET details_at=?2, details_final=(id>=?3 AND ?4='ft') WHERE id=?1", params![mid, crate::db::now(), ext::BACKUP, st]);
    }
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
}

// ---------------------------------------------------------------- Basketball

fn quarters(x: &Value) -> Vec<i64> {
    x["linescores"].as_array().map(|a| a.iter().filter_map(|l| num(&l["value"]).map(|v| v as i64)).collect()).unwrap_or_default()
}

fn save_odds(conn: &Connection, gid: i64, kind: &str, provider: &str, spread: Option<f64>, total: Option<f64>, ml: (Option<f64>, Option<f64>), sp: (Option<f64>, Option<f64>), ou: (Option<f64>, Option<f64>)) {
    if spread.is_none() && total.is_none() && ml.0.is_none() {
        return;
    }
    let _ = conn.execute(
        "INSERT OR REPLACE INTO bk_odds VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![gid, kind, provider, spread, total, ml.0, ml.1, sp.0, sp.1, ou.0, ou.1, crate::db::now()],
    );
}

/// Scoreboard of a month: games, points by quarter, opening and current odds.
pub fn ingest_bk_scoreboard(conn: &Connection, league: &str, slug: &str, calendar_year: bool, v: &Value) -> usize {
    let Some(events) = v["events"].as_array() else { return 0 };
    let off = team_offset(slug);
    let tx = conn.unchecked_transaction().ok();
    let mut n = 0;
    for e in events {
        let c = &e["competitions"][0];
        let (Some(eid), Some(utc), Some(h), Some(a)) = (id(&e["id"]), e["date"].as_str().and_then(ts), side(c, "home"), side(c, "away")) else { continue };
        let (Some(hid), Some(aid)) = (id(&h["team"]["id"]), id(&a["team"]["id"])) else { continue };
        let home = h["team"]["displayName"].as_str().unwrap_or("");
        let away = a["team"]["displayName"].as_str().unwrap_or("");
        // Exhibitions have teams that are not in the league; games with a team still to be known come back when it is.
        let kind = c["type"]["abbreviation"].as_str().unwrap_or("");
        if kind == "ALLSTAR" || home == "TBD" || away == "TBD" || hid <= 0 || aid <= 0 {
            continue;
        }
        let phase = match e["season"]["type"].as_i64() {
            Some(1) => "pre",
            Some(3) => "post",
            Some(5) => "playin",
            // The final of a cup played during the season does not count for the standings.
            _ if kind == "CC" => "cup",
            _ => "reg",
        };
        // Season: ESPN's year 2027 → "2026/2027" (NBA); for the WNBA, the calendar year.
        let Some(year) = e["season"]["year"].as_i64() else { continue };
        let season = if calendar_year { year.to_string() } else { format!("{}/{}", year - 1, year) };
        let st = status(e);
        let (hs, as_) = if st == "sched" { (None, None) } else { (num(&h["score"]).map(|x| x as i64), num(&a["score"]).map(|x| x as i64)) };
        let (qh, qa) = (quarters(h), quarters(a));
        let ot = qh.len().saturating_sub(4) as i64;
        let q = if qh.is_empty() { None } else { Some(serde_json::json!([qh, qa]).to_string()) };
        let gid = GAME_OFFSET + eid;
        let _ = conn.execute(
            "INSERT INTO bk_games(id,league,season,round,utc,home_id,home,away_id,away,status,hs,as_,quarters,ot,neutral,venue,phase)
             VALUES(?1,?2,?3,NULL,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
             ON CONFLICT(id) DO UPDATE SET league=?2, season=?3, utc=?4, home_id=?5, home=?6, away_id=?7, away=?8, status=?9,
               hs=?10, as_=?11, quarters=?12, ot=?13, neutral=?14, venue=?15, phase=?16",
            params![
                gid, league, season, utc, off + hid, home, off + aid, away, st, hs, as_, q, ot,
                c["neutralSite"].as_bool().unwrap_or(false) as i64, c["venue"]["fullName"].as_str(), phase
            ],
        );
        if let Some(o) = c["odds"].as_array().and_then(|x| x.iter().find(|y| y.is_object())) {
            if st == "sched" {
                let provider = o["provider"]["name"].as_str().unwrap_or("ESPN");
                for (kind, which) in [("open", "open"), ("cur", "close")] {
                    let ml = (american(&o["moneyline"]["home"][which]["odds"]), american(&o["moneyline"]["away"][which]["odds"]));
                    let sp = (american(&o["pointSpread"]["home"][which]["odds"]), american(&o["pointSpread"]["away"][which]["odds"]));
                    let spread = num(&o["pointSpread"]["home"][which]["line"]).or_else(|| (which == "close").then(|| num(&o["spread"])).flatten());
                    let total = num(&o["total"]["over"][which]["line"]).or_else(|| (which == "close").then(|| num(&o["overUnder"])).flatten());
                    let ou = (american(&o["total"]["over"][which]["odds"]), american(&o["total"]["under"][which]["odds"]));
                    save_odds(conn, gid, kind, provider, spread, total, ml, sp, ou);
                }
            }
        }
        n += 1;
    }
    if let Some(tx) = tx {
        let _ = tx.commit();
    }
    n
}

/// Page of a game: injured players with their status, ESPN's forecast (Matchup Predictor).
pub fn ingest_summary(conn: &Connection, gid: i64, slug: &str, v: &Value) {
    let off = team_offset(slug);
    let _ = conn.execute("DELETE FROM bk_injuries WHERE game_id=?1", params![gid]);
    if let Some(teams) = v["injuries"].as_array() {
        for t in teams {
            let Some(tid) = id(&t["team"]["id"]) else { continue };
            for i in t["injuries"].as_array().into_iter().flatten() {
                let Some(pid) = id(&i["athlete"]["id"]) else { continue };
                let detail = [i["details"]["type"].as_str(), i["details"]["detail"].as_str(), i["type"]["description"].as_str()]
                    .into_iter()
                    .flatten()
                    .next()
                    .unwrap_or("");
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO bk_injuries VALUES(?1,?2,?3,?4,?5,?6)",
                    params![gid, off + tid, pid, i["athlete"]["displayName"].as_str(), i["status"].as_str(), detail],
                );
            }
        }
    }
    let p = num(&v["predictor"]["homeTeam"]["gameProjection"]).map(|x| x / 100.0);
    let _ = conn.execute(
        "INSERT OR REPLACE INTO bk_info VALUES(?1,?2,?3)",
        params![gid, p, crate::db::now()],
    );
    // Fresher odds (same source as the scoreboard, but updated more often close to tip-off).
    if let Some(pc) = v["pickcenter"].as_array().and_then(|a| a.first()) {
        let provider = pc["provider"]["name"].as_str().unwrap_or("ESPN");
        let ml = (american(&pc["homeTeamOdds"]["moneyLine"]), american(&pc["awayTeamOdds"]["moneyLine"]));
        let sp = (american(&pc["homeTeamOdds"]["spreadOdds"]), american(&pc["awayTeamOdds"]["spreadOdds"]));
        let ou = (american(&pc["overOdds"]), american(&pc["underOdds"]));
        let started: bool = conn
            .query_row("SELECT status<>'sched' FROM bk_games WHERE id=?1", params![gid], |r| r.get(0))
            .unwrap_or(true);
        if !started {
            save_odds(conn, gid, "cur", provider, num(&pc["spread"]), num(&pc["overUnder"]), ml, sp, ou);
        }
    }
}

/// Opening and closing odds from ESPN's archive (used to check the model on past seasons).
pub fn ingest_core_odds(conn: &Connection, gid: i64, v: &Value) {
    let _ = conn.execute("UPDATE bk_games SET closing_at=?2 WHERE id=?1", params![gid, crate::db::now()]);
    let Some(it) = v["items"].as_array().and_then(|a| a.first()) else { return };
    let provider = it["provider"]["name"].as_str().unwrap_or("ESPN");
    for kind in ["open", "close"] {
        let h = &it["homeTeamOdds"][kind];
        let a = &it["awayTeamOdds"][kind];
        let spread = num(&h["pointSpread"]["american"]).or_else(|| (kind == "close").then(|| num(&it["spread"])).flatten());
        let total = num(&it[kind]["total"]["american"]).or_else(|| (kind == "close").then(|| num(&it["overUnder"])).flatten());
        let dec = |x: &Value| num(&x["decimal"]).filter(|d| *d > 1.0);
        save_odds(
            conn, gid, kind, provider, spread, total,
            (dec(&h["moneyLine"]), dec(&a["moneyLine"])),
            (dec(&h["spread"]), dec(&a["spread"])),
            (dec(&it[kind]["over"]), dec(&it[kind]["under"])),
        );
    }
}

/// Season and career averages of a player (minutes and points per game).
pub fn ingest_athlete(conn: &Connection, league: &str, player: i64, name: &str, v: &Value) {
    let s = &v["statistics"];
    let names: Vec<&str> = s["names"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    let col = |split: &Value, key: &str| -> Option<f64> {
        let i = names.iter().position(|n| *n == key)?;
        num(&split["stats"][i])
    };
    let mut season = (None, None, None);
    let mut career = (None, None);
    for sp in s["splits"].as_array().into_iter().flatten() {
        match sp["displayName"].as_str().unwrap_or("") {
            "Regular Season" => season = (col(sp, "gamesPlayed"), col(sp, "avgMinutes"), col(sp, "avgPoints")),
            "Career" => career = (col(sp, "avgMinutes"), col(sp, "avgPoints")),
            _ => {}
        }
    }
    let _ = conn.execute(
        "INSERT OR REPLACE INTO bk_players VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![league, player, name, season.0, season.1, season.2, career.0, career.1, crate::db::now()],
    );
}

/// Conferences of the standings.
pub fn ingest_standings(conn: &Connection, league: &str, slug: &str, v: &Value) {
    let off = team_offset(slug);
    for c in v["children"].as_array().into_iter().flatten() {
        let grp = c["abbreviation"].as_str().or_else(|| c["name"].as_str()).unwrap_or("");
        for e in c["standings"]["entries"].as_array().into_iter().flatten() {
            if let Some(tid) = id(&e["team"]["id"]) {
                let _ = conn.execute("INSERT OR REPLACE INTO bk_groups VALUES(?1,?2,?3)", params![league, off + tid, grp]);
            }
        }
    }
}
