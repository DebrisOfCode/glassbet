//! Links the team names of the other sources to the ids used in `matches` (FotMob's, when it is there). Names differ
//! ("Bayern Munich" / "Bayern München" / "Bayern"), so for every match the closest pair of names on the same day is
//! picked and gets a vote: over many rounds the majority is reliable even when the names look little alike.

use crate::leagues::League;
use rusqlite::{params, Connection};
use std::collections::HashMap;

fn fold(c: char) -> &'static str {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'å' => "a",
        'ä' | 'æ' => "ae",
        'ç' => "c",
        'è' | 'é' | 'ê' | 'ë' => "e",
        'ì' | 'í' | 'î' | 'ï' => "i",
        'ñ' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ø' => "o",
        'ö' => "oe",
        'ù' | 'ú' | 'û' => "u",
        'ü' => "ue",
        'ß' => "ss",
        _ => "",
    }
}

const NOISE: &[&str] = &[
    "fc", "sc", "sv", "vfb", "vfl", "tsg", "fsv", "cf", "ac", "as", "afc", "bk", "fk", "sk", "cd", "ud",
    "sd", "rc", "club", "de", "da", "do", "1", "04", "05", "1899", "1846", "1848", "1900", "1910", "e",
    // Women's teams: "Chelsea (W)", "Chelsea FC Women", "Real Madrid Femenino".
    "w", "women", "womens", "ladies", "femenino", "femeni", "frauen", "feminine", "femminile", "wfc",
];

pub fn normalize(name: &str) -> Vec<String> {
    let mut s = String::new();
    for c in name.to_lowercase().chars() {
        let f = fold(c);
        if !f.is_empty() {
            s.push_str(f);
        } else if c.is_alphanumeric() {
            s.push(c);
        } else {
            s.push(' ');
        }
    }
    // "muenchen" and "munchen" must match: vowels with an umlaut are also reduced without the 'e'.
    let s = s.replace("ae", "a").replace("oe", "o").replace("ue", "u");
    s.split_whitespace().filter(|t| !NOISE.contains(t)).map(String::from).collect()
}

fn bigrams(s: &str) -> Vec<(char, char)> {
    let c: Vec<char> = s.chars().collect();
    c.windows(2).map(|w| (w[0], w[1])).collect()
}

pub fn similarity(a: &str, b: &str) -> f64 {
    let (ta, tb) = (normalize(a), normalize(b));
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let (ja, jb) = (ta.join(""), tb.join(""));
    if ja == jb {
        return 1.0;
    }
    let mut best: f64 = 0.0;
    // A token at the start or end of the other one ("gladbach" in "monchengladbach", "bayern").
    for x in &ta {
        for y in &tb {
            if x.len() >= 4 && y.len() >= 4 && (x.starts_with(y.as_str()) || y.starts_with(x.as_str()) || x.ends_with(y.as_str()) || y.ends_with(x.as_str())) {
                best = best.max(0.85);
            }
        }
    }
    let (ba, bb) = (bigrams(&ja), bigrams(&jb));
    if !ba.is_empty() && !bb.is_empty() {
        let mut used = vec![false; bb.len()];
        let mut hit = 0;
        for g in &ba {
            if let Some(i) = bb.iter().enumerate().position(|(i, h)| !used[i] && h == g) {
                used[i] = true;
                hit += 1;
            }
        }
        best = best.max(2.0 * hit as f64 / (ba.len() + bb.len()) as f64);
    }
    best
}

struct Fm {
    day: i64,
    home_id: i64,
    home: String,
    away_id: i64,
    away: String,
}

/// Matches of a league with ids below `below` (all of them, or only those of a better source).
fn known_matches(conn: &Connection, league: &str, below: i64) -> Vec<Fm> {
    let mut st = conn
        .prepare("SELECT utc, home_id, home, away_id, away FROM matches WHERE league=?1 AND id<?2")
        .unwrap();
    st.query_map(params![league, below], |r| {
        Ok(Fm { day: r.get::<_, i64>(0)? / 86400, home_id: r.get(1)?, home: r.get(2)?, away_id: r.get(3)?, away: r.get(4)? })
    })
    .unwrap()
    .flatten()
    .collect()
}

/// Votes the pairing for every outside match (day, home, away) and stores the map.
fn vote(conn: &Connection, source: &str, fm: &[Fm], ext: &[(i64, String, String)]) {
    let mut by_day: HashMap<i64, Vec<&Fm>> = HashMap::new();
    for m in fm {
        by_day.entry(m.day).or_default().push(m);
    }
    // The pairs of names are few and repeat all season long: each one is compared only once.
    let mut seen: HashMap<(&str, &str), f64> = HashMap::new();
    let mut votes: HashMap<String, HashMap<i64, u32>> = HashMap::new();
    for (day, h, a) in ext {
        let mut best: Option<(&Fm, f64)> = None;
        for d in [day - 1, *day, day + 1] {
            for m in by_day.get(&d).into_iter().flatten() {
                let s = [(h.as_str(), m.home.as_str()), (a.as_str(), m.away.as_str())].into_iter().map(|k| *seen.entry(k).or_insert_with(|| similarity(k.0, k.1))).sum::<f64>();
                if best.is_none_or(|(_, b)| s > b) {
                    best = Some((m, s));
                }
            }
        }
        if let Some((m, s)) = best {
            if s >= 0.6 {
                *votes.entry(h.clone()).or_default().entry(m.home_id).or_default() += 1;
                *votes.entry(a.clone()).or_default().entry(m.away_id).or_default() += 1;
            }
        }
    }
    for (name, v) in votes {
        if let Some((&team, _)) = v.iter().max_by_key(|(_, &c)| c) {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO team_map VALUES(?1,?2,?3)",
                params![source, name, team],
            );
        }
    }
}

/// Map for a source with a calendar of its own (`ext_games`): it only holds within the league ("Arsenal" is also a
/// women's team).
pub fn vote_ext(conn: &Connection, source: &str, league: &str, below: i64, games: &[(i64, String, String)]) -> HashMap<String, i64> {
    vote(conn, source, &known_matches(conn, league, below), games);
    map(conn, source)
}

/// Maps of football-data.co.uk and Understat.
pub fn rebuild(conn: &Connection, league: &League) {
    let fm = known_matches(conn, league.key, i64::MAX);
    if fm.is_empty() || league.fd.is_empty() {
        return;
    }
    let ext: Vec<(i64, String, String)> = {
        let mut st = conn.prepare("SELECT date, home, away FROM fd WHERE div=?1").unwrap();
        st.query_map(params![league.fd], |r| {
            let date: String = r.get(0)?;
            Ok((date, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })
        .unwrap()
        .flatten()
        .filter_map(|(d, h, a)| {
            let day = chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok()?.and_hms_opt(12, 0, 0)?.and_utc().timestamp() / 86400;
            Some((day, h, a))
        })
        .collect()
    };
    vote(conn, "fdcouk", &fm, &ext);

    if let Some(us) = league.understat {
        let ext: Vec<(i64, String, String)> = {
            let mut st = conn.prepare("SELECT utc, home, away FROM us_matches WHERE league=?1 AND utc IS NOT NULL").unwrap();
            st.query_map(params![us], |r| Ok((r.get::<_, i64>(0)? / 86400, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
                .unwrap()
                .flatten()
                .collect()
        };
        vote(conn, "understat", &fm, &ext);
    }
}

pub fn map(conn: &Connection, source: &str) -> HashMap<String, i64> {
    let mut st = conn.prepare("SELECT name, team_id FROM team_map WHERE source=?1").unwrap();
    st.query_map(params![source], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
}
