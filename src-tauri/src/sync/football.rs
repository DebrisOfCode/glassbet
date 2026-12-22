//! Football: FotMob is the main source; ESPN, OpenLigaDB and football-data.co.uk complete it and, if it stops, replace it.

use super::{args, ids, json, Ask, Got, Pass, DAY, HOUR, MINUTE, ONCE};
use crate::db;
use crate::leagues::{self, League, Sport};
use crate::sources::{espn, ext, fdcouk, fotmob, fpl, openligadb, openmeteo, teams, understat};
use rusqlite::params;

/// Past seasons to keep besides the current one.
const SEASONS_BACK: usize = 3;
/// Archive of football-data.co.uk (light: one CSV per season), used for Elo, ratings and checks.
const CSV_SEASONS_BACK: usize = 6;
/// ESPN scoreboards of past seasons: older corners and cards no longer weigh on the averages.
const ESPN_SEASONS_BACK: usize = 2;
/// ESPN closing odds of the leagues without football-data: as far back as the check on past matches goes.
const CLOSING_DAYS: i64 = 400;

/// How often to download the page of an upcoming match again, by how far off it is.
fn upcoming_max_age(secs_to_kickoff: i64) -> i64 {
    match secs_to_kickoff {
        s if s < 2 * HOUR => 15 * MINUTE, // official line-ups
        s if s < DAY => 2 * HOUR,
        s if s < 3 * DAY => 8 * HOUR,
        _ => DAY,
    }
}

fn seasons_before(season: &str, n: usize) -> Vec<String> {
    std::iter::successors(leagues::previous(season), |s| leagues::previous(s)).take(n).collect()
}

impl Pass<'_> {
    /// Current seasons: odds, calendars, results.
    pub(super) async fn football_now(&self) {
        let list = self.of(Sport::Football);
        // Odds of the upcoming matches of every men's league: a single file.
        let divs: Vec<&str> = list.iter().map(|l| l.fd).filter(|d| !d.is_empty()).collect();
        if !divs.is_empty() {
            let ask = Ask { source: "fdcouk", key: "fixtures".into(), url: fdcouk::FIXTURES_URL.into(), max_age: 3 * HOUR, step: "quotes", args: vec![], spare: false };
            if let Got::New(body) = self.get(ask).await {
                fdcouk::ingest(&self.db(), "fixtures", &body, Some(&divs));
            }
        }
        for l in list {
            let mut new = self.fotmob_calendar(l).await;
            let season = leagues::season_now(&self.db(), l);
            new |= self.espn_months(l, &season, true, false).await;
            new |= self.openligadb(l, &season, 3 * HOUR).await;
            if new {
                self.link(l);
            }
        }
    }

    /// Past seasons and the rest of the current one, plus the CSVs: from here the models work out how strong the teams are.
    pub(super) async fn football_history(&self) {
        for l in self.of(Sport::Football) {
            let season = leagues::season_now(&self.db(), l);
            let mut new = self.csv(l, &season).await;
            new |= self.understat(l, &season).await;
            new |= self.espn_months(l, &season, false, false).await;
            for old in seasons_before(&season, SEASONS_BACK) {
                new |= self.fotmob_season(l, &old).await;
                // A season FotMob does not give is taken from the other sources.
                let missing = self
                    .db()
                    .query_row("SELECT COUNT(*)=0 FROM matches WHERE league=?1 AND season=?2 AND id<?3", params![l.key, old, ext::BACKUP], |r| r.get(0))
                    .unwrap_or(false);
                if missing {
                    new |= self.espn_months(l, &old, false, false).await;
                    new |= self.openligadb(l, &old, ONCE).await;
                }
            }
            if new {
                self.link(l);
            }
        }
    }

    /// After any news: links the sources to each other and tells the interface.
    fn link(&self, l: &'static League) {
        {
            let c = self.db();
            ext::link(&c, l);
            teams::rebuild(&c, l);
        }
        self.changed();
    }

    /// Last part of the address of a league on FotMob: learnt from the first page read.
    fn fotmob_url(&self, l: &League, season: Option<&str>) -> String {
        let slug = db::get_setting(&self.db(), &format!("fotmob_slug:{}", l.fotmob)).unwrap_or_else(|| l.key.to_string());
        fotmob::league_url(l.fotmob, &slug, season)
    }

    async fn fotmob_calendar(&self, l: &'static League) -> bool {
        let now = db::now();
        let playing: bool = self
            .db()
            .query_row("SELECT EXISTS(SELECT 1 FROM matches WHERE league=?1 AND status IN ('sched','live') AND utc BETWEEN ?2 AND ?3)", params![l.key, now - 4 * HOUR, now - 90 * MINUTE], |r| r.get(0))
            .unwrap_or(false);
        let ask = Ask {
            source: "fotmob", key: format!("league:{}:now", l.fotmob), url: self.fotmob_url(l, None), max_age: if playing { 40 * MINUTE } else { 3 * HOUR },
            step: "calendar", args: args![l.name, leagues::season_for(l)], spare: false,
        };
        let Got::New(body) = self.get(ask).await else { return false };
        let v = json(&body);
        let c = self.db();
        if let Some(slug) = v["details"]["seopath"].as_str() {
            db::set_setting(&c, &format!("fotmob_slug:{}", l.fotmob), slug);
        }
        let seasons = fotmob::seasons(&v);
        let season = seasons.first().cloned().unwrap_or_else(|| leagues::season_for(l));
        fotmob::ingest_league(&c, l.key, &season, &v);
        db::set_setting(&c, &format!("seasons:{}", l.key), &serde_json::to_string(&seasons).unwrap_or_default());
        true
    }

    async fn fotmob_season(&self, l: &'static League, season: &str) -> bool {
        let ask = Ask {
            source: "fotmob", key: format!("league:{}:{season}", l.fotmob), url: self.fotmob_url(l, Some(season)), max_age: ONCE, step: "calendar",
            args: args![l.name, season], spare: false,
        };
        let Got::New(body) = self.get(ask).await else { return false };
        let v = json(&body);
        // If the season asked for does not exist, FotMob answers with the current one: it is dropped.
        v["details"]["selectedSeason"].as_str().unwrap_or(season) == season && fotmob::ingest_league(&self.db(), l.key, season, &v) > 0
    }

    /// Men's and women's Bundesliga: a season in one request.
    async fn openligadb(&self, l: &'static League, season: &str, max_age: i64) -> bool {
        let Some(year) = leagues::start_year(season) else { return false };
        for code in openligadb::codes(l.key) {
            let key = format!("{code}:{year}");
            let ask = Ask { source: "openligadb", url: openligadb::url(code, year), key: key.clone(), max_age, step: "openligadb", args: args![l.name, season], spare: false };
            match self.get(ask).await {
                Got::New(body) => {
                    let games = openligadb::games(season, &json(&body));
                    // The code changes over the years: a wrong one answers with an empty list.
                    if !games.is_empty() {
                        return ext::save(&self.db(), "openligadb", l.key, None, &games);
                    }
                }
                Got::Same => {
                    let empty = db::raw_body(&self.db(), "openligadb", &key).is_none_or(|b| b.len() < 10);
                    if !empty {
                        return false;
                    }
                }
                Got::Out => return false,
            }
        }
        false
    }

    /// football-data.co.uk: results, statistics, xG and closing odds.
    async fn csv(&self, l: &'static League, current: &str) -> bool {
        if l.fd.is_empty() {
            return false;
        }
        let mut new = false;
        for (back, season) in std::iter::once(current.to_string()).chain(seasons_before(current, CSV_SEASONS_BACK)).enumerate() {
            let Some(code) = leagues::fd_season(&season) else { break };
            let ask = Ask {
                source: "fdcouk", key: format!("{}:{code}", l.fd), url: fdcouk::season_url(&code, l.fd), max_age: if back == 0 { 12 * HOUR } else { ONCE },
                step: "csv", args: args![l.name, season], spare: false,
            };
            match self.get(ask).await {
                Got::New(body) => new |= fdcouk::ingest(&self.db(), &code, &body, Some(&[l.fd])) > 0,
                Got::Same => {}
                Got::Out => break,
            }
        }
        new
    }

    async fn understat(&self, l: &'static League, current: &str) -> bool {
        let Some(name) = l.understat else { return false };
        let mut new = false;
        for (back, season) in std::iter::once(current.to_string()).chain(seasons_before(current, SEASONS_BACK)).enumerate() {
            let Some(year) = leagues::start_year(&season) else { break };
            let ask = Ask {
                source: "understat", key: format!("{name}:{year}"), url: understat::url(name, year), max_age: if back == 0 { 12 * HOUR } else { ONCE }, step: "xg",
                args: args![l.name, season], spare: false,
            };
            match self.get(ask).await {
                Got::New(body) => new |= understat::ingest(&self.db(), name, &season, &json(&body)) > 0,
                Got::Same => {}
                Got::Out => break,
            }
        }
        new
    }

    /// SQL list "'a','b'" of the chosen leagues, and a condition for their current seasons.
    fn football_scope(&self) -> (String, String) {
        let c = self.db();
        let list = self.of(Sport::Football);
        let keys: Vec<String> = list.iter().map(|l| format!("'{}'", l.key)).collect();
        let cur: Vec<String> = list.iter().map(|l| format!("(league='{}' AND season='{}')", l.key, leagues::season_now(&c, l))).collect();
        (keys.join(","), if cur.is_empty() { "0".into() } else { cur.join(" OR ") })
    }

    /// Upcoming matches: line-ups, players out, referee, rest, weather.
    pub(super) async fn football_upcoming(&self) {
        let (keys, _) = self.football_scope();
        let now = db::now();
        let up = ids(
            &self.db(),
            &format!("SELECT id, utc FROM matches WHERE status IN ('sched','live') AND utc BETWEEN ?1-3*3600 AND ?1+7*86400 AND league IN ({keys}) ORDER BY utc"),
            params![now],
        );
        let mut new = false;
        for (i, (mid, utc)) in up.iter().enumerate() {
            let args = args![i + 1, up.len()];
            let got = self.fotmob_match(*mid, upcoming_max_age(utc - now), "upcoming", args.clone(), false).await;
            new |= matches!(got, Got::New(_));
            // Without FotMob, ESPN has the official line-ups too, an hour before kick-off.
            if matches!(got, Got::Out) && utc - now < 75 * MINUTE {
                new |= self.espn_match(*mid, 10 * MINUTE, "upcoming", args, false).await;
            }
        }
        if self.list.iter().any(|l| l.key == "premier") {
            let ask = Ask { source: "fpl", key: "bootstrap".into(), url: fpl::URL.into(), max_age: 2 * HOUR, step: "fpl", args: vec![], spare: false };
            if let Got::New(body) = self.get(ask).await {
                let c = self.db();
                let season = leagues::by_key("premier").map(|l| leagues::season_now(&c, l)).unwrap_or_default();
                fpl::ingest(&c, &season, &json(&body));
                new = true;
            }
        }
        new |= self.weather().await;
        new |= self.team_calendars(&keys).await;
        if new {
            self.changed();
        }
    }

    /// Page of a match on FotMob. `Out` for stand-in rows as well, which FotMob does not know.
    async fn fotmob_match(&self, mid: i64, max_age: i64, step: &'static str, args: Vec<String>, spare: bool) -> Got {
        if mid >= ext::BACKUP {
            return Got::Out;
        }
        let got = self.get(Ask { source: "fotmob", key: format!("match:{mid}"), url: fotmob::match_url(mid), max_age, step, args, spare }).await;
        if let Got::New(body) = &got {
            fotmob::ingest_match(&self.db(), mid, &json(body));
        }
        got
    }

    /// ESPN page of a match: line-ups, statistics, closing odds.
    async fn espn_match(&self, mid: i64, max_age: i64, step: &'static str, args: Vec<String>, spare: bool) -> bool {
        let (l, eid) = {
            let c = self.db();
            let key: String = c.query_row("SELECT league FROM matches WHERE id=?1", params![mid], |r| r.get(0)).unwrap_or_default();
            (leagues::by_key(&key), ext::espn_id(&c, mid))
        };
        let (Some(l), Some(eid)) = (l, eid) else { return false };
        let Some(slug) = l.espn else { return false };
        let ask = Ask { source: "espn", key: format!("sum:{eid}"), url: espn::summary_url(l, slug, eid), max_age, step, args, spare };
        let Got::New(body) = self.get(ask).await else { return false };
        espn::ingest_soccer_summary(&self.db(), l, mid, eid, &json(&body));
        true
    }

    /// Open-Meteo weather for the upcoming matches FotMob gives none for.
    async fn weather(&self) -> bool {
        let mut needs = Vec::new();
        for l in self.of(Sport::Football) {
            let without = openmeteo::needed(&self.db(), l.key, 6 * HOUR);
            for mut n in without {
                if let (None, Some(city)) = (n.at, &n.city) {
                    let key = format!("geo:{}:{city}", leagues::country_code(l));
                    let ask = Ask { source: "openmeteo", url: openmeteo::city_url(city, leagues::country_code(l)), key: key.clone(), max_age: ONCE, step: "weather", args: vec![], spare: false };
                    let body = match self.get(ask).await {
                        Got::New(b) => Some(b),
                        _ => db::raw_body(&self.db(), "openmeteo", &key),
                    };
                    n.at = body.and_then(|b| openmeteo::city(&json(&b)));
                }
                needs.extend(n.at.is_some().then_some(n));
            }
        }
        let mut new = false;
        for (i, part) in needs.chunks(openmeteo::BATCH).enumerate() {
            let places: Vec<(f64, f64)> = part.iter().filter_map(|n| n.at).collect();
            let ask = Ask { source: "openmeteo", key: format!("forecast:{i}"), url: openmeteo::forecast_url(&places), max_age: 0, step: "weather", args: vec![], spare: false };
            if let Got::New(body) = self.get(ask).await {
                openmeteo::ingest(&self.db(), part, &json(&body));
                new = true;
            }
        }
        new
    }

    /// Full calendar of the teams playing in the next 7 days: rest and cups.
    async fn team_calendars(&self, keys: &str) -> bool {
        let teams: Vec<i64> = {
            let c = self.db();
            let sql = |side: &str| format!("SELECT {side}_id FROM matches WHERE status='sched' AND utc BETWEEN ?1 AND ?1+7*86400 AND id<{} AND league IN ({keys})", ext::BACKUP);
            let mut st = c.prepare(&format!("{} UNION {}", sql("home"), sql("away"))).unwrap();
            let v = st.query_map(params![db::now()], |r| r.get(0)).unwrap().flatten().collect();
            v
        };
        let mut new = false;
        for (i, tid) in teams.iter().enumerate() {
            let ask = Ask { source: "fotmob", key: format!("team:{tid}"), url: fotmob::team_url(*tid), max_age: DAY, step: "teams", args: args![i + 1, teams.len()], spare: false };
            match self.get(ask).await {
                Got::New(body) => {
                    fotmob::ingest_team(&self.db(), *tid, &json(&body));
                    new = true;
                }
                Got::Same => {}
                Got::Out => break,
            }
        }
        new
    }

    /// With the budget left over: details of the matches played, latest first, and closing odds.
    pub(super) async fn football_archive(&self) {
        let (keys, current) = self.football_scope();
        self.fotmob_details(&keys, &current, "season").await;
        for l in self.of(Sport::Football) {
            let season = leagues::season_now(&self.db(), l);
            let mut new = false;
            for old in seasons_before(&season, ESPN_SEASONS_BACK) {
                new |= self.espn_months(l, &old, false, true).await;
            }
            if new {
                self.link(l);
            }
        }
        self.espn_closing().await;
        self.fotmob_details(&keys, &format!("NOT ({current})"), "archive").await;
    }

    async fn fotmob_details(&self, keys: &str, when: &str, step: &'static str) {
        let done = ids(
            &self.db(),
            &format!("SELECT id, details_at IS NULL FROM matches WHERE status='ft' AND details_final=0 AND id<{} AND ({when}) AND league IN ({keys}) ORDER BY utc DESC", ext::BACKUP),
            [],
        );
        let mut new = false;
        for (i, (mid, bare)) in done.iter().enumerate() {
            if !self.has_time() {
                break;
            }
            let args = args![i + 1, done.len()];
            let got = self.fotmob_match(*mid, 0, step, args.clone(), true).await;
            new |= matches!(got, Got::New(_));
            if matches!(got, Got::Out) {
                // FotMob has stopped: for the current season the line-ups (minutes played) come from ESPN.
                if step != "season" {
                    break;
                }
                if *bare == 1 {
                    new |= self.espn_match(*mid, ONCE, step, args, true).await;
                }
            }
        }
        if new {
            self.changed();
        }
    }

    /// ESPN closing odds of the leagues football-data.co.uk does not cover.
    async fn espn_closing(&self) {
        let list: Vec<String> = self.of(Sport::Football).iter().filter(|l| l.fd.is_empty() && l.espn.is_some()).map(|l| format!("'{}'", l.key)).collect();
        if list.is_empty() {
            return;
        }
        let games = ids(
            &self.db(),
            &format!(
                "SELECT g.match_id, g.utc FROM ext_games g LEFT JOIN espn_odds o ON o.event_id=g.ext_id LEFT JOIN raw r ON r.source='espn' AND r.key='sum:'||g.ext_id
                 WHERE g.source='espn' AND g.status='ft' AND g.match_id IS NOT NULL AND o.event_id IS NULL AND r.key IS NULL AND g.utc>?1 AND g.league IN ({})
                 ORDER BY g.utc DESC",
                list.join(",")
            ),
            params![db::now() - CLOSING_DAYS * DAY],
        );
        let mut new = false;
        for (i, (mid, _)) in games.iter().enumerate() {
            if !self.has_time() {
                break;
            }
            new |= self.espn_match(*mid, ONCE, "closing", args![i + 1, games.len()], true).await;
        }
        if new {
            self.changed();
        }
    }
}
