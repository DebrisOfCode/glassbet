//! Tools without a window, for development: `glassbet --selftest`, `--rank` and `--check`, each followed by an archive.

use crate::leagues::{League, Sport, LEAGUES};
use crate::model::{analysis, backtest, basket, bk_season, season};
use crate::{db, open, storage_of, sync, App};
use rusqlite::params;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

fn start(path: &Path) -> sync::Shared {
    let sh = open(path).expect("archive");
    let t = Instant::now();
    if db::version(&sh.conn.lock().unwrap()) < db::VERSION {
        sync::upgrade(&sh, |_| ()).expect("upgrade");
        println!("archive upgraded in {:?}", t.elapsed());
    }
    sh
}

/// The leagues of `GLASSBET_LEAGUES` ("seriea,nba"), if there is one.
fn asked() -> Option<Vec<String>> {
    std::env::var("GLASSBET_LEAGUES").ok().map(|k| k.split(',').map(String::from).collect())
}

fn choose(sh: &sync::Shared, keys: &[String]) {
    db::set_setting(&sh.conn.lock().unwrap(), "leagues", &serde_json::to_string(keys).unwrap());
}

/// One pass of the synchronizer on a separate archive, then for each league the analysis of the next match, the check of
/// the past ones and the outrights. `GLASSBET_LEAGUES` picks the leagues, `GLASSBET_OFFLINE` skips the pass.
pub fn selftest(path: &Path) {
    let sh = start(path);
    if let Some(keys) = asked() {
        choose(&sh, &keys);
    }
    let list = sync::chosen(&sh.conn.lock().unwrap()).unwrap_or_default();
    let days = days(400);
    if online() {
        let t = Instant::now();
        tauri::async_runtime::block_on(sync::Pass::new(None, &sh, list.clone()).run());
        println!("pass in {:?}", t.elapsed());
    }
    if let Some(e) = &sh.status.lock().unwrap().last_error {
        println!("last error: {} {}: {}", e.source, e.key, e.why);
    }
    for b in sync::budgets(&sh.conn.lock().unwrap()) {
        println!("{:>12}: {} requests{}", b.source, b.used, b.why.map(|w| format!(", paused ({w})")).unwrap_or_default());
    }
    let app = App::new(Arc::new(sh), path.to_path_buf());
    let st = storage_of(&app);
    for (t, n) in &st.tables {
        println!("{t:>40}: {n}");
    }
    for l in list {
        if l.sport == Sport::Basket { basketball(&app, l, path, days) } else { football(&app, l, path, days) }
    }
}

fn football(app: &App, l: &'static League, path: &Path, days: i64) {
    let t = Instant::now();
    let lm = app.model(l).unwrap();
    println!(
        "\n== {} in {:?}: {} matches with goals, {} with xG, {} with odds, Elo {} teams, football-data {} teams, first half {:.3}, penalties per match {:.3}, rho {:.3}",
        l.name, t.elapsed(), lm.goals.len(), lm.xg.len(), lm.odds.len(), lm.elo.rating.len(), lm.fd_name.len(), lm.first_half_share, lm.pen_rate, lm.now.goals.rho
    );
    let next: Option<i64> = app.read().query_row("SELECT id FROM matches WHERE league=?1 AND status='sched' ORDER BY utc LIMIT 1", params![l.key], |r| r.get(0)).ok();
    if let Some(id) = next {
        let t = Instant::now();
        let a = analysis::analyze(&app.read(), &lm, id, 0.5).unwrap();
        println!("{} - {}  goals {:.2}-{:.2} in {:?}", a.home.name, a.away.name, a.lambda_home, a.lambda_away, t.elapsed());
        let _ = std::fs::write(path.with_file_name(format!("analysis-{}.json", l.key)), serde_json::to_string(&a).unwrap());
        for m in &a.methods {
            println!("  {:<10} 1 {:.3} X {:.3} 2 {:.3} over 2.5 {:?}", m.id, m.p1, m.px, m.p2, m.over25.map(|x| (x * 1000.0).round() / 1000.0));
        }
        for w in &a.warnings {
            println!("  ! {w}");
        }
        let n: usize = a.groups.iter().map(|g| g.markets.len()).sum();
        println!("  groups {}, outcomes {}, players {}, absent {}, referee {:?}", a.groups.len(), n, a.players.len(), a.absents.len(), a.referee);
    }
    let t = Instant::now();
    let bt = backtest::Plan::load(&app.read(), &lm, days).run();
    for s in &bt.scores {
        println!("  check {:<8} n {} brier {:.4} logloss {:.4} right {:.3} over/under {:?}", s.id, s.n, s.brier, s.logloss, s.accuracy, s.brier_ou);
    }
    println!("  value bets {} ROI {:.3}, blend {} ROI {:.3} in {:?}", bt.value_bets, bt.value_roi, bt.blend_bets, bt.blend_roi, t.elapsed());
    let t = Instant::now();
    let o = season::Plan::load(&app.read(), &lm).run(crate::SIMS);
    let _ = std::fs::write(path.with_file_name(format!("outrights-{}.json", l.key)), serde_json::to_string(&o).unwrap());
    println!("  outrights in {:?}", t.elapsed());
    for t in o.teams.iter().take(6) {
        println!(
            "  {:>2} {:<22} {} points in {} ({:.1} by xG), then {:.2} a match: {:.1} ({}-{}), title {:.3}, top 4 {:.3}, relegation {:.3}",
            t.position, t.name, t.points, t.played, t.xg_points.unwrap_or(f64::NAN), t.rate.unwrap_or(0.0), t.exp_points, t.low, t.high, t.p_title, t.p_top4, t.p_relegation
        );
    }
    for s in o.scorers.iter().take(3) {
        println!("  {} ({}) {} goals, {:.1} expected, top scorer {:.3}", s.name, s.team, s.goals, s.exp_goals, s.p_top);
    }
}

fn basketball(app: &App, l: &'static League, path: &Path, days: i64) {
    let t = Instant::now();
    let m = app.bk_model(l).unwrap();
    println!(
        "\n== {} in {:?}: {} games, average {:.1}, home {:+.2}, spread {:.2} and {:.2}, quarters {:?}, overtime {:.3}, Elo {} teams",
        l.name, t.elapsed(), m.games.len(), m.long.mu, m.long.hfa, m.sigma_e, m.sigma_p, m.shares.map(|x| (x * 1000.0).round() / 1000.0), m.ot_rate, m.elo.rating.len()
    );
    let next: Option<i64> = app
        .read()
        .query_row("SELECT id FROM bk_games WHERE league=?1 AND status='sched' AND phase<>'pre' ORDER BY utc LIMIT 1", params![l.key], |r| r.get(0))
        .ok();
    if let Some(id) = next {
        let t = Instant::now();
        let a = basket::analyze(&app.read(), &m, id, 0.5).unwrap();
        println!("{} - {}  {:.1}-{:.1} (margin {:+.1}, total {:.1}, overtime {:.3}) in {:?}", a.home.name, a.away.name, a.exp_home, a.exp_away, a.margin, a.total, a.p_ot, t.elapsed());
        let _ = std::fs::write(path.with_file_name(format!("analysis-{}.json", l.key)), serde_json::to_string(&a).unwrap());
        for x in &a.methods {
            println!("  {:<10} home {:.3} margin {:?} total {:?}", x.id, x.p1, x.margin.map(|v| (v * 10.0).round() / 10.0), x.total.map(|v| (v * 10.0).round() / 10.0));
        }
        for w in &a.warnings {
            println!("  ! {w}");
        }
        let n: usize = a.groups.iter().map(|g| g.markets.len()).sum();
        println!("  groups {}, outcomes {}, injuries {}", a.groups.len(), n, a.injuries.len());
        let keys = vec!["ot|ml:1".to_string(), format!("ot|ou:{}:o", a.total.floor() + 0.5)];
        println!("  joint {:?}: {:?}", keys, basket::joint_prob(&m, &a, &keys));
    }
    let t = Instant::now();
    let bt = basket::backtest(&app.read(), &m, days);
    let _ = std::fs::write(path.with_file_name(format!("check-{}.json", l.key)), serde_json::to_string(&bt).unwrap());
    for s in &bt.scores {
        println!("  check {:<8} n {} brier {:.4} logloss {:.4} right {:.3} error on margin {:?} total {:?}", s.id, s.n, s.brier, s.logloss, s.accuracy, s.mae_margin, s.mae_total);
    }
    println!("  winner {} ROI {:.3}, handicap {} ROI {:.3}, total {} ROI {:.3} in {:?}", bt.value_bets, bt.value_roi, bt.ats_bets, bt.ats_roi, bt.ou_bets, bt.ou_roi, t.elapsed());
    let t = Instant::now();
    let o = bk_season::Plan::load(&app.read(), &m).run(crate::SIMS);
    let _ = std::fs::write(path.with_file_name(format!("outrights-{}.json", l.key)), serde_json::to_string(&o).unwrap());
    println!("  outrights in {:?}", t.elapsed());
    for t in o.teams.iter().take(5) {
        println!(
            "  {:>2} {:<24} {:?} {}-{} ({:.1} by points), then {:.3}: {:.1} ({}-{}), first {:.3}, play-offs {:.3}",
            t.position, t.name, t.group, t.wins, t.losses, t.worth.unwrap_or(f64::NAN), t.rate.unwrap_or(0.0), t.exp_wins, t.low, t.high, t.p_first, t.p_top
        );
    }
}

/// `GLASSBET_DAYS`: how far back the check goes.
fn days(usual: i64) -> i64 {
    std::env::var("GLASSBET_DAYS").ok().and_then(|d| d.parse().ok()).unwrap_or(usual)
}

/// `GLASSBET_OFFLINE`: only what is already in the archive.
fn online() -> bool {
    std::env::var_os("GLASSBET_OFFLINE").is_none()
}

/// Replays the last seasons of every league (`GLASSBET_DAYS`, two by default) on results and odds only: the percentages
/// and the suggested leagues of `leagues.rs` come from here. Downloads what is missing.
pub fn rank(path: &Path) {
    let sh = start(path);
    choose(&sh, &LEAGUES.iter().map(|l| l.key.to_string()).collect::<Vec<_>>());
    if online() {
        tauri::async_runtime::block_on(sync::Pass::new(None, &sh, LEAGUES.iter().collect()).results());
    }
    let app = App::new(Arc::new(sh), path.to_path_buf());
    let days = days(800);
    let head = format!("{:>6} {:>7} {:>7} {:>7}", "n", "winner", "o/u 2.5", "error");
    println!("{:<14} {head} | market {head}", "league");
    for l in LEAGUES {
        // For each method: name, matches, winners and Over/Unders called right, Brier score of the two bets on one scale.
        let scores: Vec<(String, usize, [f64; 3])> = if l.sport == Sport::Basket {
            let m = app.bk_model(l).unwrap();
            basket::backtest(&app.read(), &m, days).scores.into_iter().map(|s| (s.id, s.n, [s.accuracy, 0.0, s.brier])).collect()
        } else {
            let m = app.model(l).unwrap();
            let all = backtest::Plan::load(&app.read(), &m, days).run().scores;
            all.into_iter().map(|s| (s.id, s.n, [s.accuracy, s.accuracy_ou.unwrap_or(0.0), s.brier + 2.0 * s.brier_ou.unwrap_or(0.0)])).collect()
        };
        let of = |id: &str| {
            let (n, [w, ou, e]) = scores.iter().find(|s| s.0 == id).map_or((0, [0.0; 3]), |s| (s.1, s.2));
            format!("{n:>6} {w:>7.4} {ou:>7.4} {e:>7.4}")
        };
        println!("{:<14} {} | market {}", l.key, of("model"), of("market"));
    }
}

/// How the outrights would have done on the finished seasons of an archive, stopped at five moments each. Offline.
/// `GLASSBET_DOUBT` tries another uncertainty on the strength of basketball teams.
pub fn check(path: &Path) {
    let app = App::new(Arc::new(start(path)), path.to_path_buf());
    let asked = asked();
    let picked = |sport: Sport| LEAGUES.iter().filter(|l| l.sport == sport && asked.as_ref().is_none_or(|a| a.iter().any(|k| k == l.key))).collect::<Vec<_>>();
    let doubt = std::env::var("GLASSBET_DOUBT").ok().and_then(|v| v.parse().ok());
    let mut total = [[season::Check::default(); 5]; 2];
    println!("{:<14} seasons | title: log-loss, Brier | top 4 | relegation | inside the range | leader: forecast, real", "league");
    let line = |name: &str, all: &[season::Check]| {
        let s = all.iter().fold(season::Check::default(), |a, b| a + *b);
        println!(
            "{name:<14} {:>3} | {:.3} {:.3} | {:.3} | {:.3} | {:.3} | {:.3} {:.3}",
            s.seasons / 5.0, s.title / s.seasons, s.brier / s.seasons, s.top4 / s.teams, s.relegation / s.teams, s.inside / s.teams, s.leader.0 / s.seasons, s.leader.1 / s.seasons
        );
    };
    for l in picked(Sport::Football) {
        let m = app.model(l).unwrap();
        let mut sum = [season::Check::default(); 5];
        for s in season::check(&app.read(), &m) {
            sum.iter_mut().zip(s).for_each(|(a, b)| *a = *a + b);
        }
        if sum[0].seasons > 0.0 {
            line(l.key, &sum);
            total[l.women as usize].iter_mut().zip(sum).for_each(|(a, b)| *a = *a + b);
        }
    }
    for (name, t) in ["men", "women"].iter().zip(&total).filter(|(_, t)| t[0].seasons > 0.0) {
        line(name, t);
        t.iter().zip(season::MOMENTS).for_each(|(c, f)| line(&format!("  at {:.0}%", f * 100.0), &[*c, *c, *c, *c, *c]));
    }
    println!("\n{:<14} seasons | play-offs | first | inside the range | error on the share of wins", "league");
    for l in picked(Sport::Basket) {
        let m = app.bk_model(l).unwrap();
        let seasons = bk_season::check(&app.read(), &m, doubt);
        for (i, f) in season::MOMENTS.iter().enumerate() {
            let c = seasons.iter().fold(bk_season::Check::default(), |a, b| a + b[i]);
            println!("{:<11}{:>3.0}% {:>3} | {:.3} | {:.3} | {:.3} | {:.4}", l.key, f * 100.0, c.seasons, c.top / c.teams, c.first / c.teams, c.inside / c.teams, (c.error / c.teams).sqrt());
        }
    }
}
