//! Basketball: ESPN for NBA and WNBA, the official API for the EuroLeague.

use super::{args, ids, json, Ask, Got, Pass, CLOSING_DAYS, DAY, HOUR, MINUTE, ONCE};
use crate::db;
use crate::leagues::{self, League, Sport};
use crate::net::Fetch;
use crate::sources::{espn, euroleague};
use rusqlite::params;

/// Past seasons to keep besides the current one.
const SEASONS_BACK: usize = 3;
const ESPN_SEASONS_BACK: usize = 2;

impl Pass<'_> {
    /// Current seasons: calendars, results by quarter, odds.
    pub(super) async fn basket_now(&self) {
        for l in self.of(Sport::Basket) {
            let season = leagues::season_for(l);
            if self.euroleague(l, &season, 2 * HOUR).await | self.espn_months(l, &season, true, false).await {
                self.changed();
            }
        }
    }

    pub(super) async fn basket_history(&self) {
        for l in self.of(Sport::Basket) {
            let mut season = leagues::season_for(l);
            let mut new = self.espn_months(l, &season, false, false).await;
            for back in 1..=SEASONS_BACK {
                season = leagues::previous(&season).unwrap_or_default();
                new |= self.euroleague(l, &season, ONCE).await;
                if back <= ESPN_SEASONS_BACK {
                    new |= self.espn_months(l, &season, false, false).await;
                }
            }
            if let Some(slug) = l.espn {
                // Conferences: they decide the play-offs.
                let ask = Ask { source: "espn", key: format!("standings:{slug}"), url: espn::standings_url(slug), max_age: DAY, step: "bk_standings", args: args![l.name], spare: false };
                if let Got::New(body) = self.get(ask).await {
                    espn::ingest_standings(&self.db(), l.key, slug, &json(&body));
                }
            }
            if new {
                self.changed();
            }
        }
    }

    async fn euroleague(&self, l: &'static League, season: &str, max_age: i64) -> bool {
        let (Some(comp), Some(year)) = (l.euroleague, leagues::start_year(season)) else { return false };
        let ask = Ask {
            source: "euroleague", key: format!("games:{comp}:{year}"), url: euroleague::games_url(comp, year), max_age, step: "calendar", args: args![l.name, season], spare: false,
        };
        let Got::New(body) = self.get(ask).await else { return false };
        euroleague::ingest(&self.db(), l.key, comp, year, season, &json(&body)) > 0
    }

    /// Next 36 hours: injuries, ESPN's forecast, fresh odds and how much the missing players weigh.
    pub(super) async fn basket_upcoming(&self) {
        for l in self.of(Sport::Basket) {
            let Some(slug) = l.espn else { continue };
            let now = db::now();
            let up = ids(
                &self.db(),
                "SELECT id, utc FROM bk_games WHERE league=?1 AND status='sched' AND utc BETWEEN ?2-3*3600 AND ?2+36*3600 ORDER BY utc",
                params![l.key, now],
            );
            let mut new = false;
            for (i, (gid, utc)) in up.iter().enumerate() {
                let eid = gid - espn::GAME_OFFSET;
                let max_age = match utc - now {
                    t if t < 3 * HOUR => 20 * MINUTE,
                    t if t < 12 * HOUR => HOUR,
                    _ => 3 * HOUR,
                };
                let ask = Ask { source: "espn", key: format!("summary:{eid}"), url: espn::summary_url(l, slug, eid), max_age, step: "bk_upcoming", args: args![i + 1, up.len()], spare: false };
                match self.get(ask).await {
                    Got::New(body) => {
                        espn::ingest_summary(&self.db(), *gid, slug, &json(&body));
                        new = true;
                    }
                    Got::Same => {}
                    Got::Out => break,
                }
            }

            let players: Vec<(i64, String)> = {
                let c = self.db();
                let mut st = c
                    .prepare(
                        "SELECT DISTINCT i.player_id, IFNULL(i.name,'') FROM bk_injuries i JOIN bk_games g ON g.id=i.game_id
                         WHERE g.league=?1 AND g.status='sched' AND g.utc BETWEEN ?2-3*3600 AND ?2+36*3600",
                    )
                    .unwrap();
                let v = st.query_map(params![l.key, now], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
                v
            };
            for (i, (pid, name)) in players.iter().enumerate() {
                let ask = Ask {
                    source: "espn", key: format!("athlete:{slug}:{pid}"), url: espn::athlete_url(slug, *pid), max_age: DAY, step: "bk_injuries", args: args![i + 1, players.len()], spare: false,
                };
                match self.get(ask).await {
                    Got::New(body) => {
                        espn::ingest_athlete(&self.db(), l.key, *pid, name, &json(&body));
                        new = true;
                    }
                    Got::Same => {}
                    Got::Out => break,
                }
            }
            if new {
                self.changed();
            }
        }
    }

    /// Closing odds of the games played (current season and the one before), latest first.
    pub(super) async fn basket_archive(&self) {
        for l in self.of(Sport::Basket) {
            let Some(slug) = l.espn else { continue };
            let games = ids(
                &self.db(),
                "SELECT id, utc FROM bk_games WHERE league=?1 AND status='ft' AND closing_at IS NULL AND phase<>'pre' AND utc>?2 ORDER BY utc DESC",
                params![l.key, db::now() - CLOSING_DAYS * DAY],
            );
            let mut new = false;
            for (i, (gid, _)) in games.iter().enumerate() {
                if !self.has_time() {
                    break;
                }
                if !self.sh.net.open(&self.db(), "espn", true) {
                    break;
                }
                self.step("bk_closing", args![i + 1, games.len()]);
                let eid = gid - espn::GAME_OFFSET;
                match self.sh.net.get(&self.sh.conn, "espn", &format!("odds:{eid}"), &espn::core_odds_url(slug, eid), true).await {
                    Fetch::Ok(body) => {
                        espn::ingest_core_odds(&self.db(), *gid, &json(&body));
                        new = true;
                    }
                    Fetch::Out => break,
                    // No odds in the archive for this game: it is marked, so as not to ask again every day.
                    Fetch::Failed(Some(why)) if why == "HTTP 404" => {
                        let _ = self.db().execute("UPDATE bk_games SET closing_at=?2 WHERE id=?1", params![gid, db::now()]);
                    }
                    Fetch::Failed(_) => {}
                }
            }
            if new {
                self.changed();
            }
        }
    }
}
