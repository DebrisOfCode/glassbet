//! HTTP client: each source has a daily budget, a minimum gap between requests and a pause when it refuses.
//! The sync loop (`sync/`) spends the budget every day but never goes over it: the sources need no keys and must be
//! treated with respect.

use crate::db;
use crate::sources::{espn, fotmob, fpl, understat};
use chrono::Timelike;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct Limits {
    pub per_day: i64,
    pub gap: Duration,
}

/// Sources in the order the Data page shows them.
pub const SOURCES: &[&str] = &["fotmob", "fdcouk", "espn", "openligadb", "understat", "fpl", "openmeteo", "euroleague"];

pub fn limits(source: &str) -> Limits {
    let (per_day, gap) = match source {
        "fotmob" => (2000, 2000),
        "fdcouk" => (200, 700),
        "espn" => (4000, 450),
        "openligadb" => (100, 1500),
        "understat" => (120, 2500),
        "fpl" => (24, 2000),
        "openmeteo" => (100, 1000),
        "euroleague" => (120, 1500),
        _ => (100, 2000),
    };
    // Tests and maintenance: a smaller budget, so as not to use up the day's.
    let per_day = std::env::var("GLASSBET_BUDGET").ok().and_then(|v| v.parse().ok()).unwrap_or(per_day);
    Limits { per_day, gap: Duration::from_millis(gap) }
}

/// Requests a source can still spend today. Archive work (`spare`) leaves some for the upcoming matches: a quarter in the
/// morning, less and less towards midnight, so that by the end of the day everything has been spent.
fn allowance(source: &str, spare: bool) -> i64 {
    let day = limits(source).per_day;
    if !spare {
        return day;
    }
    let left = 1.0 - chrono::Local::now().num_seconds_from_midnight() as f64 / 86400.0;
    day - (day as f64 * 0.25 * left) as i64
}

// ---------------------------------------------------------------- pauses

/// First pause, after two refusals in a row; then it doubles up to `PAUSE_MAX`.
const PAUSE_MIN: i64 = 30 * 60;
const PAUSE_MAX: i64 = 12 * 3600;
/// How long to wait when the server cannot be reached at all.
const DOWN: Duration = Duration::from_secs(10 * 60);
/// How long to wait before asking again for an address that failed.
const RETRY: Duration = Duration::from_secs(2 * 3600);

/// Pause of a source that refuses. It is kept from one run of the app to the next.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Pause {
    pub until: i64,
    /// Pauses in a row, with no good answer in between.
    pub times: u32,
    pub why: String,
}

fn saved_pause(conn: &Connection, source: &str) -> Option<Pause> {
    db::get_setting(conn, &format!("pause:{source}")).and_then(|s| serde_json::from_str(&s).ok())
}

/// Pause still running.
pub fn paused(conn: &Connection, source: &str) -> Option<Pause> {
    saved_pause(conn, source).filter(|p| p.until > db::now())
}

fn pause_len(times: u32) -> i64 {
    (PAUSE_MIN << times.min(5)).min(PAUSE_MAX)
}

fn save_pause(conn: &Connection, source: &str, p: &Pause) {
    db::set_setting(conn, &format!("pause:{source}"), &serde_json::to_string(p).unwrap_or_default());
}

/// "Update now": every paused source gets another try at once. If it refuses again, the pause resumes, longer.
pub fn retry_now(conn: &Connection) {
    for s in SOURCES {
        if let Some(p) = saved_pause(conn, s) {
            save_pause(conn, s, &Pause { until: 0, ..p });
        }
    }
}

// ---------------------------------------------------------------- client

pub enum Fetch {
    Ok(String),
    /// Nothing from this source for now: budget spent, pause, round interrupted. No point in insisting.
    Out,
    /// Only this address did not answer (or it had already failed a short while ago: `None`).
    Failed(Option<String>),
}

enum Answer {
    Good(String),
    /// The source will not or cannot answer, with the seconds it asked to wait.
    Refused(String, Option<i64>),
    Bad(String),
    /// The server was not reached.
    Lost(String),
}

#[derive(Default)]
struct Seen {
    last: Option<Instant>,
    refused: u32,
    lost: u32,
    down: Option<Instant>,
}

pub struct Net {
    client: reqwest::Client,
    seen: Mutex<HashMap<&'static str, Seen>>,
    failed: Mutex<HashMap<String, Instant>>,
    stop: AtomicBool,
    stopped: tokio::sync::Notify,
    /// In this round: answers received, and requests that never reached a server.
    hits: AtomicU32,
    lost: AtomicU32,
}

/// The app says it is an automated client, not a browser. Nothing about who uses it.
const UA: &str = "Mozilla/5.0 (compatible; personal-stats/1.0)";

/// Checks the answer and makes it lighter before it is kept. A body other than the expected one (an error page passed off
/// as a good answer) does not enter the archive.
fn digest(source: &str, key: &str, body: String) -> Option<String> {
    match source {
        // Of a FotMob page only the data is kept, not the HTML.
        "fotmob" => fotmob::page_data(&body).map(|v| v.to_string()),
        "fdcouk" => body.trim_start_matches('\u{feff}').starts_with("Div,").then_some(body),
        "fpl" => fpl::slim(&body),
        "espn" if key.starts_with("month:") => espn::slim(&body),
        _ => serde_json::from_str::<serde::de::IgnoredAny>(&body).is_ok().then_some(body),
    }
}

impl Net {
    pub fn new() -> Self {
        let client = reqwest::Client::builder().user_agent(UA).timeout(Duration::from_secs(40)).build().expect("HTTP client");
        Net {
            client, seen: Mutex::default(), failed: Mutex::default(), stop: AtomicBool::new(false), stopped: tokio::sync::Notify::new(),
            hits: AtomicU32::new(0), lost: AtomicU32::new(0),
        }
    }

    /// Start of a round.
    pub fn begin(&self) {
        self.stop.store(false, SeqCst);
        self.hits.store(0, SeqCst);
        self.lost.store(0, SeqCst);
    }

    /// Stops the current round, even halfway through a request.
    pub fn stop(&self) {
        self.stop.store(true, SeqCst);
        self.stopped.notify_waiters();
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(SeqCst)
    }

    async fn until_stop(&self) {
        let n = self.stopped.notified();
        tokio::pin!(n);
        n.as_mut().enable();
        if !self.stopping() {
            n.await;
        }
    }

    /// At least one answer arrived in this round.
    pub fn answered(&self) -> bool {
        self.hits.load(SeqCst) > 0
    }

    /// No server answered in this round: there is no connection.
    pub fn offline(&self) -> bool {
        !self.answered() && self.lost.load(SeqCst) > 0
    }

    /// Forgets the waits for unreachable servers (the connection may be back).
    pub fn forget_down(&self) {
        self.seen.lock().unwrap().values_mut().for_each(|s| (s.down, s.lost) = (None, 0));
        self.failed.lock().unwrap().clear();
    }

    /// Can this source be asked for something right now?
    pub fn open(&self, conn: &Connection, source: &str, spare: bool) -> bool {
        !self.stopping()
            && !self.seen.lock().unwrap().get(source).is_some_and(|s| s.down.is_some_and(|t| t > Instant::now()))
            && db::budget_used(conn, source) < allowance(source, spare)
            && paused(conn, source).is_none()
    }

    /// Downloads `url`, counts the request in the budget and stores the answer in `raw` under `key`.
    pub async fn get(&self, conn: &Mutex<Connection>, source: &'static str, key: &str, url: &str, spare: bool) -> Fetch {
        if !self.open(&conn.lock().unwrap(), source, spare) {
            return Fetch::Out;
        }
        let id = format!("{source} {key}");
        if self.failed.lock().unwrap().get(&id).is_some_and(|t| t.elapsed() < RETRY) {
            return Fetch::Failed(None);
        }
        let wait = {
            let seen = self.seen.lock().unwrap();
            seen.get(source).and_then(|s| s.last).map(|t| limits(source).gap.saturating_sub(t.elapsed())).unwrap_or_default()
        };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = self.until_stop() => return Fetch::Out,
        }
        self.seen.lock().unwrap().entry(source).or_default().last = Some(Instant::now());
        db::budget_add(&conn.lock().unwrap(), source, 1);
        let answer = tokio::select! {
            a = self.ask(source, key, url) => a,
            _ = self.until_stop() => return Fetch::Out,
        };

        let c = conn.lock().unwrap();
        let mut seen = self.seen.lock().unwrap();
        let s = seen.entry(source).or_default();
        if let Answer::Lost(why) = answer {
            // The request never really left: it does not count.
            db::budget_add(&c, source, -1);
            self.lost.fetch_add(1, SeqCst);
            s.lost += 1;
            if s.lost >= 3 {
                s.down = Some(Instant::now() + DOWN);
            }
            return Fetch::Failed(Some(why));
        }
        self.hits.fetch_add(1, SeqCst);
        s.lost = 0;
        match answer {
            Answer::Good(body) => {
                s.refused = 0;
                if saved_pause(&c, source).is_some() {
                    db::del_setting(&c, &format!("pause:{source}"));
                }
                db::save_raw(&c, source, key, 200, &body);
                Fetch::Ok(body)
            }
            Answer::Refused(why, after) => {
                s.refused += 1;
                let times = saved_pause(&c, source).map_or(0, |p| p.times);
                // A single refusal may be chance; after a pause already served, it is not.
                if s.refused >= 2 || times > 0 || after.is_some() {
                    let secs = after.unwrap_or(0).clamp(0, 86400).max(pause_len(times));
                    save_pause(&c, source, &Pause { until: db::now() + secs, times: times + 1, why: why.clone() });
                    s.refused = 0;
                }
                Fetch::Failed(Some(why))
            }
            Answer::Bad(why) => {
                self.failed.lock().unwrap().insert(id, Instant::now());
                Fetch::Failed(Some(why))
            }
            Answer::Lost(_) => unreachable!(),
        }
    }

    async fn ask(&self, source: &str, key: &str, url: &str) -> Answer {
        let mut req = self.client.get(url).header("Accept-Language", "en-US,en;q=0.8");
        if source == "understat" {
            req = req.header("X-Requested-With", "XMLHttpRequest").header("Referer", understat::referer(url));
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) if e.is_connect() => return Answer::Lost(e.to_string()),
            Err(e) => return Answer::Bad(e.to_string()),
        };
        let status = resp.status().as_u16();
        let after = resp.headers().get("retry-after").and_then(|h| h.to_str().ok()).and_then(|s| s.parse().ok());
        let body = match resp.text().await {
            Ok(b) => b,
            Err(e) => return Answer::Bad(e.to_string()),
        };
        match status {
            200 => digest(source, key, body).map_or_else(|| Answer::Refused("invalid".into(), None), Answer::Good),
            403 | 429 | 500.. => Answer::Refused(format!("HTTP {status}"), after),
            _ => Answer::Bad(format!("HTTP {status}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_double_up_to_the_limit() {
        assert_eq!((0..7).map(pause_len).collect::<Vec<_>>(), [1800, 3600, 7200, 14400, 28800, 43200, 43200]);
    }

    #[test]
    fn an_error_page_is_not_an_answer() {
        assert!(digest("understat", "EPL:2026", "<!DOCTYPE html><html></html>".into()).is_none());
        assert!(digest("understat", "EPL:2026", r#"{"dates":[]}"#.into()).is_some());
        assert!(digest("fdcouk", "D1:2627", "<html>".into()).is_none());
        assert!(digest("fdcouk", "D1:2627", "\u{feff}Div,Date\nD1,01/01/2026".into()).is_some());
        assert!(digest("fotmob", "match:1", "<html></html>".into()).is_none());
    }
}
