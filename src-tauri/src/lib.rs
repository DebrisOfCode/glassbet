pub mod cli;
mod db;
mod leagues;
mod model;
mod net;
mod sources;
mod sync;

use chrono::Datelike;
use leagues::{League, Sport};
use model::basket::{self, BkModel};
use model::{analysis, backtest, bk_season, season, LeagueModel, Quick};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{Manager, State};

/// Simulated seasons behind the outrights.
const SIMS: usize = 20_000;

/// Models built so far, one for each league. While one is being built only those who need that league wait.
struct Cache<M>(Mutex<HashMap<&'static str, Slot<M>>>);
type Slot<M> = Arc<Mutex<Option<Arc<M>>>>;

impl<M> Cache<M> {
    fn get(&self, key: &'static str, fresh: impl Fn(&M) -> bool, build: impl FnOnce() -> Result<M, String>) -> Result<Arc<M>, String> {
        let slot = self.0.lock().unwrap().entry(key).or_default().clone();
        let mut slot = slot.lock().unwrap();
        if let Some(m) = slot.as_ref().filter(|m| fresh(m)) {
            return Ok(m.clone());
        }
        let m = Arc::new(build()?);
        *slot = Some(m.clone());
        Ok(m)
    }
}

struct App {
    sync: Arc<sync::Shared>,
    models: Cache<LeagueModel>,
    bk_models: Cache<BkModel>,
    db_path: PathBuf,
}

/// Errors are codes the interface translates ("err.<code>"), or the message of the library that failed.
fn text(e: impl ToString) -> String {
    e.to_string()
}

impl App {
    fn new(sync: Arc<sync::Shared>, db_path: PathBuf) -> Self {
        App { sync, models: Cache(Mutex::default()), bk_models: Cache(Mutex::default()), db_path }
    }

    /// The connection for quick questions, shared by all commands.
    fn read(&self) -> MutexGuard<'_, Connection> {
        self.sync.read.lock().unwrap()
    }

    /// A connection of its own, for commands that read a lot.
    fn archive(&self) -> Result<Connection, String> {
        db::open_read(&self.db_path).map_err(text)
    }

    fn league(&self, key: &str) -> Result<&'static League, String> {
        leagues::by_key(key).ok_or_else(|| "league".into())
    }

    fn model(&self, l: &'static League) -> Result<Arc<LeagueModel>, String> {
        let v = model::version(&self.read(), l);
        self.models.get(l.key, |m| m.version == v, || Ok(model::build(&self.archive()?, l)))
    }

    fn bk_model(&self, l: &'static League) -> Result<Arc<BkModel>, String> {
        let v = basket::version(&self.read(), l);
        self.bk_models.get(l.key, |m| m.version == v, || Ok(basket::build(&self.archive()?, l)))
    }

    fn market_weight(&self) -> f64 {
        db::get_setting(&self.read(), "market_weight").and_then(|s| s.parse().ok()).unwrap_or(0.5)
    }
}

#[derive(Serialize)]
struct LeagueRow {
    key: &'static str,
    name: &'static str,
    sport: Sport,
    women: bool,
    enabled: bool,
    matches: i64,
    detailed: i64,
    /// How the model did on past seasons.
    #[serde(flatten)]
    past: leagues::Past,
    suggested: bool,
}

#[tauri::command(async)]
fn leagues(app: State<App>) -> Vec<LeagueRow> {
    let conn = app.read();
    let on: Vec<&str> = sync::chosen(&conn).unwrap_or_default().iter().map(|l| l.key).collect();
    let month = chrono::Local::now().month();
    leagues::LEAGUES
        .iter()
        .map(|l| {
            let sql = if l.sport == Sport::Basket {
                "SELECT COUNT(*), IFNULL(SUM(status='ft'),0) FROM bk_games WHERE league=?1"
            } else {
                "SELECT COUNT(*), IFNULL(SUM(details_final),0) FROM matches WHERE league=?1"
            };
            let (matches, detailed): (i64, i64) = conn.query_row(sql, params![l.key], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0));
            LeagueRow {
                key: l.key, name: l.name, sport: l.sport, women: l.women, enabled: on.contains(&l.key), matches, detailed,
                past: leagues::past(l), suggested: leagues::suggested(l, month),
            }
        })
        .collect()
}

#[tauri::command(async)]
fn set_leagues(app: State<App>, keys: Vec<String>) {
    db::set_setting(&app.read(), "leagues", &serde_json::to_string(&keys).unwrap_or_default());
    app.sync.restart();
}

#[derive(Serialize)]
struct Fixture {
    sport: Sport,
    id: i64,
    league: &'static str,
    league_name: &'static str,
    round: Option<String>,
    utc: i64,
    home: String,
    away: String,
    status: String,
    hg: Option<i64>,
    ag: Option<i64>,
    lineup: Option<String>,
    #[serde(flatten)]
    forecast: Quick,
}

/// Upcoming and recent matches with their main probabilities: the same ones the full analysis ends with.
#[tauri::command(async)]
fn fixtures(app: State<App>, back_days: i64, ahead_days: i64) -> Result<Vec<Fixture>, String> {
    let app: &App = &app;
    let list = sync::chosen(&app.read()).unwrap_or_default();
    let mw = app.market_weight();
    let now = db::now();
    let span = (now - back_days * 86400, now + ahead_days * 86400);
    // In parallel: the first time each league has its model to build.
    let all = model::parallel(&list, |l| league_fixtures(app, l, span, mw));
    let mut out: Vec<Fixture> = all.into_iter().collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect();
    out.sort_by_key(|f| f.utc);
    Ok(out)
}

fn league_fixtures(app: &App, l: &'static League, span: (i64, i64), mw: f64) -> Result<Vec<Fixture>, String> {
    let conn = app.archive()?;
    let list = |sql: &str| -> Result<Vec<Fixture>, String> {
        let mut st = conn.prepare(sql).map_err(text)?;
        let rows = st.query_map(params![l.key, span.0, span.1], |r| {
            Ok(Fixture {
                sport: l.sport, id: r.get(0)?, league: l.key, league_name: l.name, round: r.get(1)?, utc: r.get(2)?, home: r.get(3)?, away: r.get(4)?,
                status: r.get(5)?, hg: r.get(6)?, ag: r.get(7)?, lineup: r.get(8)?, forecast: Quick::default(),
            })
        });
        // Named, so that the rows are dropped before the statement they borrow.
        #[allow(clippy::let_and_return)]
        let all = rows.map_err(text)?.collect::<Result<_, _>>().map_err(text);
        all
    };
    let mut out;
    if l.sport == Sport::Basket {
        let m = app.bk_model(l)?;
        let desk = basket::Desk::new(&conn, &m, mw);
        out = list(
            "SELECT id, round, utc, home, away, status, hs, as_, NULL FROM bk_games
             WHERE league=?1 AND utc BETWEEN ?2 AND ?3 AND status<>'canc' AND phase<>'pre' ORDER BY utc",
        )?;
        out.iter_mut().for_each(|f| f.forecast = desk.quick(f.id).unwrap_or_default());
    } else {
        let lm = app.model(l)?;
        let desk = analysis::Desk::new(&conn, &lm, mw);
        out = list(
            "SELECT m.id, m.round, m.utc, m.home, m.away, m.status, m.hg, m.ag, i.lineup_type FROM matches m LEFT JOIN match_info i ON i.match_id=m.id
             WHERE m.league=?1 AND m.utc BETWEEN ?2 AND ?3 AND m.status<>'canc' ORDER BY m.utc",
        )?;
        out.iter_mut().for_each(|f| f.forecast = desk.quick(f.id).unwrap_or_default());
    }
    Ok(out)
}

/// Current id and league of a match (basketball ids start from 2e12).
fn locate(app: &App, id: i64) -> Result<(i64, &'static League), String> {
    let conn = app.read();
    let (id, sql) = if id >= sources::espn::GAME_OFFSET {
        (id, "SELECT league FROM bk_games WHERE id=?1")
    } else {
        (sources::ext::current_id(&conn, id), "SELECT league FROM matches WHERE id=?1")
    };
    let key: String = conn.query_row(sql, params![id], |r| r.get(0)).map_err(|_| "match")?;
    Ok((id, app.league(&key)?))
}

#[tauri::command(async)]
fn analyze(app: State<App>, id: i64) -> Result<serde_json::Value, String> {
    let mw = app.market_weight();
    let (id, l) = locate(&app, id)?;
    let v = if l.sport == Sport::Basket {
        let m = app.bk_model(l)?;
        basket::analyze(&app.read(), &m, id, mw).map(serde_json::to_value)
    } else {
        let lm = app.model(l)?;
        analysis::analyze(&app.read(), &lm, id, mw).map(serde_json::to_value)
    };
    v.ok_or("analysis")?.map_err(text)
}

#[tauri::command(async)]
fn set_odds(app: State<App>, id: i64, market: String, odds: Option<f64>) {
    let conn = app.read();
    match odds.filter(|o| *o > 1.0) {
        Some(o) => {
            let _ = conn.execute("INSERT OR REPLACE INTO user_odds VALUES(?1,?2,?3)", params![id, market, o]);
        }
        None => {
            let _ = conn.execute("DELETE FROM user_odds WHERE match_id=?1 AND market=?2", params![id, market]);
        }
    }
}

#[derive(Deserialize)]
struct Leg {
    match_id: i64,
    key: String,
    odds: f64,
}

#[derive(Serialize)]
struct LegOut {
    match_id: i64,
    key: String,
    event: String,
    p: f64,
    odds: f64,
    ev: f64,
}

#[derive(Serialize)]
struct SlipOut {
    legs: Vec<LegOut>,
    p: f64,
    p_independent: f64,
    odds: f64,
    ev: f64,
    kelly: f64,
    correlated: Vec<String>,
    approx: bool,
}

/// Rates a slip: joint probability (exact among outcomes on the score of the same match), total odds, expected value and
/// Kelly stake (a quarter of it).
#[tauri::command(async)]
fn slip(app: State<App>, legs: Vec<Leg>) -> Result<SlipOut, String> {
    let mw = app.market_weight();
    let mut by_match: HashMap<i64, Vec<&Leg>> = HashMap::new();
    for l in &legs {
        by_match.entry(l.match_id).or_default().push(l);
    }
    let (mut p, mut p_ind, mut odds) = (1.0, 1.0, 1.0);
    let mut out = Vec::new();
    let mut correlated = Vec::new();
    let mut approx = false;
    for (mid, ls) in &by_match {
        let keys: Vec<String> = ls.iter().map(|l| l.key.clone()).collect();
        let (id, league) = locate(&app, *mid)?;
        // Outcomes, name of the event and joint probability, by sport.
        let (groups, event, (pj, ap)) = if league.sport == Sport::Basket {
            let m = app.bk_model(league)?;
            let a = basket::analyze(&app.read(), &m, id, mw).ok_or("analysis")?;
            let j = basket::joint_prob(&m, &a, &keys);
            (a.groups, format!("{} – {}", a.home.name, a.away.name), j)
        } else {
            let lm = app.model(league)?;
            let a = analysis::analyze(&app.read(), &lm, id, mw).ok_or("analysis")?;
            let j = analysis::joint(&a, &keys);
            (a.groups, format!("{} – {}", a.home.name, a.away.name), j)
        };
        for l in ls {
            let mk = groups.iter().flat_map(|g| g.markets.iter()).find(|m| m.key == l.key);
            let pl = mk.map(|m| m.p + m.push.unwrap_or(0.0) / l.odds.max(1.01)).unwrap_or(0.0);
            let single = mk.map_or(0.0, |m| m.p);
            p_ind *= single;
            odds *= l.odds;
            out.push(LegOut { match_id: *mid, key: l.key.clone(), event: event.clone(), p: single, odds: l.odds, ev: pl * l.odds - 1.0 });
        }
        if keys.len() > 1 {
            correlated.push(event.clone());
        }
        approx |= ap;
        p *= pj;
    }
    let ev = p * odds - 1.0;
    let b = odds - 1.0;
    let kelly = if b > 0.0 { (ev / b).max(0.0) * 0.25 } else { 0.0 };
    Ok(SlipOut { legs: out, p, p_independent: p_ind, odds, ev, kelly, correlated, approx })
}

#[tauri::command(async)]
fn outrights(app: State<App>, league: String) -> Result<serde_json::Value, String> {
    let l = app.league(&league)?;
    let v = if l.sport == Sport::Basket {
        let m = app.bk_model(l)?;
        let plan = bk_season::Plan::load(&app.archive()?, &m);
        serde_json::to_value(plan.run(SIMS))
    } else {
        let m = app.model(l)?;
        let plan = season::Plan::load(&app.archive()?, &m);
        serde_json::to_value(plan.run(SIMS))
    };
    v.map_err(text)
}

#[tauri::command(async)]
fn backtest(app: State<App>, league: String, days: i64) -> Result<serde_json::Value, String> {
    let l = app.league(&league)?;
    let v = if l.sport == Sport::Basket {
        let m = app.bk_model(l)?;
        serde_json::to_value(basket::backtest(&app.archive()?, &m, days))
    } else {
        let m = app.model(l)?;
        let plan = backtest::Plan::load(&app.archive()?, &m, days);
        serde_json::to_value(plan.run())
    };
    v.map_err(text)
}

#[tauri::command(async)]
fn sync_status(app: State<App>) -> sync::Status {
    let mut st = app.sync.status.lock().unwrap().clone();
    let conn = app.read();
    st.setup = sync::chosen(&conn).is_none();
    st.pending = sync::pending(&conn);
    st.budgets = sync::budgets(&conn);
    st
}

#[tauri::command(async)]
fn sync_now(app: State<App>) {
    net::retry_now(&app.read());
    app.sync.net.forget_down();
    app.sync.restart();
}

/// Empties the downloaded archive and starts again. Chosen leagues, odds typed in and recorded forecasts stay.
#[tauri::command]
async fn clear_archive(app: State<'_, App>) -> Result<Storage, String> {
    app.sync.clear_archive().await?;
    app.models.0.lock().unwrap().clear();
    app.bk_models.0.lock().unwrap().clear();
    Ok(storage_of(&app))
}

#[derive(Serialize)]
struct Storage {
    path: String,
    bytes: u64,
    tables: Vec<(String, i64)>,
    market_weight: f64,
}

#[tauri::command(async)]
fn storage(app: State<App>) -> Storage {
    storage_of(&app)
}

fn storage_of(app: &App) -> Storage {
    let conn = app.read();
    let tables = [
        "raw", "matches", "ext_games", "stats", "events", "shots", "lineup", "fd", "us_matches", "team_fixtures", "espn_odds", "bk_games", "bk_odds", "bk_injuries",
        "bk_players", "predictions",
    ]
    .iter()
    .map(|t| (t.to_string(), conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap_or(0)))
    .collect();
    drop(conn);
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let bytes = size(&app.db_path) + size(&app.db_path.with_extension("db-wal"));
    Storage { path: app.db_path.display().to_string(), bytes, tables, market_weight: app.market_weight() }
}

#[tauri::command(async)]
fn set_market_weight(app: State<App>, weight: f64) {
    db::set_setting(&app.read(), "market_weight", &weight.clamp(0.0, 1.0).to_string());
}

fn open(path: &Path) -> rusqlite::Result<sync::Shared> {
    Ok(sync::Shared::new(db::open(path)?, db::open(path)?))
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // `GLASSBET_DATA`: another data folder, to try the app without touching the real archive.
            let dir = std::env::var_os("GLASSBET_DATA").map(PathBuf::from).map_or_else(|| app.path().app_data_dir(), Ok)?;
            std::fs::create_dir_all(&dir)?;
            let path = dir.join("glassbet.db");
            let shared = Arc::new(open(&path)?);
            app.manage(App::new(shared.clone(), path));
            tauri::async_runtime::spawn(sync::run(app.handle().clone(), shared));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            leagues, set_leagues, fixtures, analyze, set_odds, slip, outrights, backtest, sync_status, sync_now, storage, clear_archive,
            set_market_weight
        ])
        .run(tauri::generate_context!())
        .expect("GlassBet could not start");
}
