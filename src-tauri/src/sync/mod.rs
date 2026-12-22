//! Background sync. Every round spends the day's budget in order of priority:
//!
//! 1. current seasons: calendars, results and odds;
//! 2. past seasons: calendars, CSVs and xG, from which the models work out how strong the teams are;
//! 3. upcoming matches: line-ups, players out, referee, weather and injuries, more often close to the start;
//! 4. archive, with what is left: details of the matches played and closing odds.
//!
//! Each source has its own budget and pauses: if one stops, the others go on. The archive works in shifts of ten minutes:
//! between one and the next the upcoming matches are checked again. Whatever arrives stays in the local database: today's
//! requests are not repeated tomorrow.

mod basket;
mod football;

use crate::db;
use crate::leagues::{self, League, Sport};
use crate::net::{self, Fetch, Net, SOURCES};
use crate::sources::{espn, euroleague, ext, fotmob};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

const MINUTE: i64 = 60;
const HOUR: i64 = 3600;
const DAY: i64 = 86400;
/// Data that never changes again: downloaded only once.
const ONCE: i64 = i64::MAX;
/// Length of an archive shift.
const SLICE: Duration = Duration::from_secs(10 * 60);
/// Closing odds of basketball: older games no longer weigh on anything.
const CLOSING_DAYS: i64 = 800;

pub struct Shared {
    pub conn: Mutex<Connection>,
    /// Connection of the commands of the interface (the database is in WAL mode: reads run alongside).
    pub read: Mutex<Connection>,
    pub net: Net,
    pub status: Mutex<Status>,
    wake: tokio::sync::Notify,
    /// Request to clear the archive: the sync loop does it, so that it is not writing at the time.
    clear: Mutex<Option<tokio::sync::oneshot::Sender<Result<(), String>>>>,
}

impl Shared {
    pub fn new(conn: Connection, read: Connection) -> Self {
        Shared {
            conn: Mutex::new(conn), read: Mutex::new(read), net: Net::new(), wake: tokio::sync::Notify::new(), clear: Mutex::default(),
            // The first round starts with the app.
            status: Mutex::new(Status { running: true, ..Status::default() }),
        }
    }

    /// Leaves the current round and starts another from the most urgent things.
    pub fn restart(&self) {
        self.status.lock().unwrap().running = true;
        self.net.stop();
        self.wake.notify_one();
    }

    pub async fn clear_archive(&self) -> Result<(), String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        *self.clear.lock().unwrap() = Some(tx);
        self.restart();
        rx.await.map_err(|e| e.to_string())?
    }
}

#[derive(Clone, Serialize, Default)]
pub struct Status {
    pub running: bool,
    /// First run: waiting for the leagues to be chosen.
    pub setup: bool,
    pub offline: bool,
    pub step: String,
    pub args: Vec<String>,
    pub last_error: Option<SourceError>,
    pub budgets: Vec<BudgetRow>,
    pub pending: Pending,
    pub next_run: Option<i64>,
}

#[derive(Clone, Serialize)]
pub struct SourceError {
    pub source: String,
    pub key: String,
    pub why: String,
}

#[derive(Clone, Serialize)]
pub struct BudgetRow {
    pub source: &'static str,
    pub used: i64,
    pub limit: i64,
    /// End of the pause after a refusal, with the reason.
    pub paused: Option<i64>,
    pub why: Option<String>,
}

#[derive(Clone, Serialize, Default)]
pub struct Pending {
    pub upcoming: i64,
    pub season: i64,
    pub archive: i64,
    /// Basketball games played with no closing odds from ESPN's archive yet.
    pub closing: i64,
}

/// Leagues chosen; `None` until the choice is made (first run).
pub fn chosen(conn: &Connection) -> Option<Vec<&'static League>> {
    let keys: Vec<String> = serde_json::from_str(&db::get_setting(conn, "leagues")?).ok()?;
    Some(leagues::LEAGUES.iter().filter(|l| keys.iter().any(|k| k == l.key)).collect())
}

pub fn budgets(conn: &Connection) -> Vec<BudgetRow> {
    SOURCES
        .iter()
        .map(|s| {
            let pause = net::paused(conn, s);
            BudgetRow { source: s, used: db::budget_used(conn, s), limit: net::limits(s).per_day, paused: pause.as_ref().map(|p| p.until), why: pause.map(|p| p.why) }
        })
        .collect()
}

pub fn pending(conn: &Connection) -> Pending {
    let now = db::now();
    let mut p = Pending::default();
    for l in chosen(conn).unwrap_or_default() {
        if l.sport == Sport::Basket {
            p.closing += conn
                .query_row(
                    "SELECT COUNT(*) FROM bk_games WHERE league=?1 AND status='ft' AND closing_at IS NULL AND phase<>'pre' AND id<?2 AND utc>?3",
                    params![l.key, euroleague::GAME_OFFSET, now - CLOSING_DAYS * DAY],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0);
            continue;
        }
        let season = leagues::season_now(conn, l);
        let q = |sql: &str| conn.query_row(&format!("SELECT COUNT(*) FROM matches WHERE league=?3 AND id<{} AND {sql}", ext::BACKUP), params![now, season, l.key], |r| r.get::<_, i64>(0)).unwrap_or(0);
        p.upcoming += q("status='sched' AND utc BETWEEN ?1 AND ?1+7*86400 AND details_at IS NULL AND ?2=?2");
        p.season += q("status='ft' AND details_final=0 AND season=?2 AND ?1=?1");
        p.archive += q("status='ft' AND details_final=0 AND season<>?2 AND ?1=?1");
    }
    p
}

/// A reading to do if the local copy is missing or older than `max_age` seconds.
struct Ask {
    source: &'static str,
    key: String,
    url: String,
    max_age: i64,
    /// Activity the app shows while downloading.
    step: &'static str,
    args: Vec<String>,
    /// Archive work: only uses the budget left over.
    spare: bool,
}

enum Got {
    New(String),
    /// The local copy is still good, or this request failed: go on.
    Same,
    /// The source has stopped for now: no point in asking it anything else in this round.
    Out,
}

macro_rules! args {
    ($($x:expr),*) => { vec![$($x.to_string()),*] };
}
use args;

/// Answer already checked by `net`: if it got here, it is valid JSON.
fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_default()
}

/// One sync round.
pub struct Pass<'a> {
    app: Option<&'a AppHandle>,
    sh: &'a Shared,
    list: Vec<&'static League>,
    started: Instant,
    /// There is archive work left: the next round starts at once.
    more: AtomicBool,
}

impl<'a> Pass<'a> {
    pub fn new(app: Option<&'a AppHandle>, sh: &'a Shared, list: Vec<&'static League>) -> Self {
        Pass { app, sh, list, started: Instant::now(), more: AtomicBool::new(false) }
    }

    pub async fn run(&self) {
        self.results().await;
        self.football_upcoming().await;
        self.basket_upcoming().await;
        self.football_archive().await;
        self.basket_archive().await;
    }

    /// Calendars and results, current and past: what it takes to rate the teams.
    pub async fn results(&self) {
        self.football_now().await;
        self.basket_now().await;
        self.football_history().await;
        self.basket_history().await;
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.sh.conn.lock().unwrap()
    }

    fn of(&self, sport: Sport) -> Vec<&'static League> {
        self.list.iter().copied().filter(|l| l.sport == sport).collect()
    }

    fn step(&self, step: &str, args: Vec<String>) {
        let (budgets, pending) = {
            let c = self.db();
            (budgets(&c), pending(&c))
        };
        let st = {
            let mut st = self.sh.status.lock().unwrap();
            (st.step, st.args, st.budgets, st.pending) = (step.to_string(), args, budgets, pending);
            // As soon as a server answers the connection is back, even if the round still has a long way to go.
            st.offline &= !self.sh.net.answered();
            st.clone()
        };
        if let Some(app) = self.app {
            let _ = app.emit("sync", st);
        }
    }

    /// Tells the interface that there is new data.
    fn changed(&self) {
        if let Some(app) = self.app {
            let _ = app.emit("data-changed", ());
        }
    }

    async fn get(&self, a: Ask) -> Got {
        {
            let c = self.db();
            if db::raw_age(&c, a.source, &a.key).is_some_and(|x| x < a.max_age) {
                return Got::Same;
            }
            if !self.sh.net.open(&c, a.source, a.spare) {
                return Got::Out;
            }
        }
        self.step(a.step, a.args);
        match self.sh.net.get(&self.sh.conn, a.source, &a.key, &a.url, a.spare).await {
            Fetch::Ok(body) => Got::New(body),
            Fetch::Out => Got::Out,
            Fetch::Failed(why) => {
                if let Some(why) = why {
                    self.sh.status.lock().unwrap().last_error = Some(SourceError { source: a.source.into(), key: a.key, why });
                }
                Got::Same
            }
        }
    }

    /// Is there still time for the archive in this round? If not, the next one resumes right here.
    fn has_time(&self) -> bool {
        let ok = self.started.elapsed() < SLICE && !self.sh.net.stopping();
        if !ok {
            self.more.store(true, SeqCst);
        }
        ok
    }

    /// ESPN's monthly scoreboards of a season. `near`: only the months around today. True if something arrived.
    async fn espn_months(&self, l: &'static League, season: &str, near: bool, spare: bool) -> bool {
        let Some(slug) = l.espn else { return false };
        let now = db::now();
        let table = if l.sport == Sport::Basket { "bk_games WHERE 1" } else { "ext_games WHERE source='espn'" };
        let next: i64 = self
            .db()
            .query_row(&format!("SELECT MIN(utc) FROM {table} AND league=?1 AND status IN ('sched','live') AND utc>?2"), params![l.key, now - 4 * HOUR], |r| r.get::<_, Option<i64>>(0))
            .ok()
            .flatten()
            .unwrap_or(ONCE);
        let mut new = false;
        for m in espn::months(l, season) {
            let (from, to) = espn::month_bounds(&m);
            if near && (from > now + 20 * DAY || to < now - 3 * DAY) {
                continue;
            }
            if spare && !self.has_time() {
                break;
            }
            let key = format!("month:{slug}:{m}");
            let read = db::raw_age(&self.db(), "espn", &key).map(|a| now - a);
            let ask = Ask {
                source: "espn", url: espn::month_url(l, slug, &m), key, max_age: month_max_age(from, to, read, now, next), step: "month",
                args: args![l.name, m], spare,
            };
            match self.get(ask).await {
                Got::New(body) => {
                    let v = json(&body);
                    let c = self.db();
                    if l.sport == Sport::Basket {
                        espn::ingest_bk_scoreboard(&c, l.key, slug, l.calendar_year, &v);
                        // The month replaces the day-by-day readings of earlier versions.
                        let _ = c.execute("DELETE FROM raw WHERE source='espn' AND key LIKE ?1", params![format!("bk:{slug}:{m}__")]);
                    } else {
                        espn::ingest_soccer_month(&c, l, &m, &v);
                    }
                    new = true;
                }
                Got::Same => {}
                Got::Out => break,
            }
        }
        new
    }
}

/// How often to read a month of the scoreboard again. A month that is over is read only once, a couple of days after its
/// end; the current one often if there is play on (`next`: next match to finish), future ones rarely.
fn month_max_age(from: i64, to: i64, read: Option<i64>, now: i64, next: i64) -> i64 {
    let settled = to + 2 * DAY;
    if settled < now {
        return if read.is_some_and(|t| t > settled) { ONCE } else { 0 };
    }
    if from > now + 7 * DAY {
        return if from < now + 40 * DAY { 12 * HOUR } else { 4 * DAY };
    }
    match next.saturating_sub(now) {
        t if t < 2 * HOUR => 25 * MINUTE,
        t if t < DAY => 90 * MINUTE,
        _ => 6 * HOUR,
    }
}

fn ids(conn: &Connection, sql: &str, p: impl rusqlite::Params) -> Vec<(i64, i64)> {
    let mut st = conn.prepare(sql).unwrap();
    st.query_map(p, |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
}

fn emit_status(app: &AppHandle, sh: &Shared) {
    let (budgets, pending) = {
        let c = sh.conn.lock().unwrap();
        (budgets(&c), pending(&c))
    };
    let st = {
        let mut st = sh.status.lock().unwrap();
        (st.budgets, st.pending) = (budgets, pending);
        st.clone()
    };
    let _ = app.emit("sync", st);
}

/// Brings an archive made by an earlier version up to date: compresses the responses and reads again what those versions
/// left out (points deducted, new WNBA teams, cup finals). `progress` gets how many responses are done.
pub fn upgrade(sh: &Shared, mut progress: impl FnMut(usize)) -> rusqlite::Result<()> {
    if db::version(&sh.conn.lock().unwrap()) >= db::VERSION {
        return Ok(());
    }
    let mut done = 0;
    loop {
        // A few at a time: whoever needs the archive in the meantime does not wait long.
        let c = sh.conn.lock().unwrap();
        let n = db::compress(&c, 25, |source, key, body| read_again(&c, source, key, body))?;
        if n == 0 {
            break;
        }
        done += n;
        drop(c);
        progress(done);
    }
    let (c, _read) = (sh.conn.lock().unwrap(), sh.read.lock().unwrap());
    if done > 0 {
        db::shrink(&c)?;
    }
    db::set_version(&c);
    Ok(())
}

fn read_again(conn: &Connection, source: &str, key: &str, body: &str) {
    let mut parts = key.split(':');
    let (kind, id, when) = (parts.next(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    match (source, kind) {
        ("fotmob", Some("league")) => {
            let Some(l) = leagues::LEAGUES.iter().find(|l| l.fotmob > 0 && l.fotmob.to_string() == id) else { return };
            let v = json(body);
            let season = if when == "now" { fotmob::seasons(&v).into_iter().next() } else { Some(when.to_string()) };
            if let Some(season) = season {
                fotmob::save_info(conn, l.key, &season, &v);
            }
        }
        // Months that are over: the current one is about to be read again anyway.
        ("espn", Some("month")) if *when < *chrono::Local::now().format("%Y%m").to_string() => {
            if let Some(l) = leagues::LEAGUES.iter().find(|l| l.sport == Sport::Basket && l.espn == Some(id)) {
                espn::ingest_bk_scoreboard(conn, l.key, id, l.calendar_year, &json(body));
            }
        }
        _ => {}
    }
}

pub async fn run(app: AppHandle, sh: std::sync::Arc<Shared>) {
    let _ = upgrade(&sh, |n| {
        if n % 500 == 0 {
            let mut st = sh.status.lock().unwrap();
            (st.step, st.args) = ("compress".into(), args![n]);
            let _ = app.emit("sync", st.clone());
        }
    });
    let _ = app.emit("data-changed", ());
    loop {
        // The stop is cleared first, then whoever asked for it is looked up: this way no request is lost.
        sh.net.begin();
        let clear = sh.clear.lock().unwrap().take();
        if let Some(done) = clear {
            let r = {
                let (c, _read) = (sh.conn.lock().unwrap(), sh.read.lock().unwrap());
                db::clear(&c).map_err(|e| e.to_string())
            };
            let _ = done.send(r);
            let _ = app.emit("data-changed", ());
        }
        let list = chosen(&sh.conn.lock().unwrap());
        {
            let mut st = sh.status.lock().unwrap();
            (st.running, st.setup, st.next_run) = (list.is_some(), list.is_none(), None);
            st.last_error = None;
        }
        let Some(list) = list else {
            emit_status(&app, &sh);
            sh.wake.notified().await;
            continue;
        };

        let pass = Pass::new(Some(&app), &sh, list);
        pass.run().await;
        if sh.net.stopping() {
            continue;
        }
        sh.status.lock().unwrap().offline = sh.net.offline();
        if pass.more.load(SeqCst) && !sh.net.offline() {
            continue;
        }

        // Next round: at once if there is no connection, soon if a match is about to start, otherwise later.
        let now = db::now();
        let soon: Option<i64> = sh
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT MIN(t) FROM (SELECT MIN(utc) t FROM matches WHERE status='sched' AND utc > ?1
                                     UNION ALL SELECT MIN(utc) FROM bk_games WHERE status='sched' AND utc > ?1)",
                params![now],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        let wait = match soon {
            _ if sh.net.offline() => MINUTE,
            Some(t) if t - now < 2 * HOUR => 10 * MINUTE,
            _ => 20 * MINUTE,
        };
        {
            let mut st = sh.status.lock().unwrap();
            (st.running, st.step, st.next_run) = (false, String::new(), Some(now + wait));
            st.args.clear();
        }
        emit_status(&app, &sh);
        pass.changed();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(wait as u64)) => {}
            _ = sh.wake.notified() => {}
        }
        if sh.net.offline() {
            sh.net.forget_down();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month_that_is_over_is_read_once() {
        let (from, to) = espn::month_bounds("202611");
        let after = to + 5 * DAY;
        assert_eq!(month_max_age(from, to, None, after, ONCE), 0);
        assert_eq!(month_max_age(from, to, Some(to - DAY), after, ONCE), 0, "read before it was over: read it again");
        assert_eq!(month_max_age(from, to, Some(to + 3 * DAY), after, ONCE), ONCE);
        let during = from + 10 * DAY;
        assert_eq!(month_max_age(from, to, Some(during), during, during + HOUR), 25 * MINUTE);
        assert_eq!(month_max_age(from, to, Some(during), during, during + 3 * DAY), 6 * HOUR);
        assert_eq!(month_max_age(from, to, None, from - 90 * DAY, ONCE), 4 * DAY);
    }

    #[test]
    fn months_of_a_season() {
        let of = |k: &str, s: &str| espn::months(leagues::by_key(k).unwrap(), s);
        assert_eq!(of("nba", "2026/2027"), ["202610", "202611", "202612", "202701", "202702", "202703", "202704", "202705", "202706"]);
        assert_eq!(of("seriea", "2026/2027").len(), 12);
        assert_eq!((of("wnba", "2026")[0].as_str(), of("wnba", "2026").len()), ("202603", 9));
    }
}
