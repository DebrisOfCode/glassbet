//! Walk-forward check: for every match day of the last seasons the model is fitted only on what came before, then compared
//! with the result and with the closing odds.

use super::analysis::{book_for, fair, Book};
use super::elo::Elo;
use super::goals::outcome;
use super::LeagueModel;
use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(Serialize, Default, Clone)]
pub struct Score {
    /// Code the interface translates ("model", "market", "blend", "elo").
    pub id: String,
    pub n: usize,
    pub brier: f64,
    pub logloss: f64,
    pub accuracy: f64,
    pub brier_ou: Option<f64>,
    /// Over/Under 2.5 called right.
    pub accuracy_ou: Option<f64>,
    pub n_ou: usize,
}

#[derive(Serialize)]
pub struct Calib {
    pub bin: f64,
    pub predicted: f64,
    pub observed: f64,
    pub n: usize,
}

#[derive(Serialize)]
pub struct Backtest {
    pub league: String,
    pub from: i64,
    pub to: i64,
    pub scores: Vec<Score>,
    pub calibration: Vec<Calib>,
    /// Level stakes at closing odds when the model sees at least 5% of value.
    pub value_bets: usize,
    pub value_roi: f64,
    /// Same with model and market half each, from 3% of value.
    pub blend_bets: usize,
    pub blend_roi: f64,
    pub live_predictions: usize,
    pub live_brier: Option<f64>,
}

#[derive(Default, Clone, Copy)]
struct Acc {
    n: usize,
    brier: f64,
    ll: f64,
    hit: usize,
    n_ou: usize,
    brier_ou: f64,
    hit_ou: usize,
}

impl Acc {
    fn add(&mut self, p: [f64; 3], o: usize, pou: Option<f64>, over: bool) {
        self.n += 1;
        for (i, pi) in p.iter().enumerate() {
            self.brier += (pi - (i == o) as i32 as f64).powi(2);
        }
        self.ll -= p[o].max(1e-6).ln();
        let best = (0..3).max_by(|&a, &b| p[a].total_cmp(&p[b])).unwrap();
        self.hit += (best == o) as usize;
        if let Some(po) = pou {
            self.n_ou += 1;
            self.brier_ou += (po - over as i32 as f64).powi(2);
            self.hit_ou += ((po > 0.5) == over) as usize;
        }
    }
    fn merge(&mut self, o: Acc) {
        self.n += o.n;
        self.brier += o.brier;
        self.ll += o.ll;
        self.hit += o.hit;
        self.n_ou += o.n_ou;
        self.brier_ou += o.brier_ou;
        self.hit_ou += o.hit_ou;
    }
    fn score(&self, id: &str) -> Score {
        let n = self.n.max(1) as f64;
        let ou = |v: f64| (self.n_ou > 0).then(|| v / self.n_ou as f64);
        Score {
            id: id.into(), n: self.n, brier: self.brier / n, logloss: self.ll / n, accuracy: self.hit as f64 / n,
            brier_ou: ou(self.brier_ou), accuracy_ou: ou(self.hit_ou as f64), n_ou: self.n_ou,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Bets {
    n: usize,
    profit: f64,
}

impl Bets {
    fn add(&mut self, profit: f64) {
        self.n += 1;
        self.profit += profit;
    }
    fn roi(&self) -> f64 {
        self.profit / self.n.max(1) as f64
    }
}

#[derive(Default)]
struct Sums {
    model: Acc,
    elo: Acc,
    market: Acc,
    blend: Acc,
    /// Home win by tenths of forecast: sum of the forecasts, times it happened, matches.
    bins: [(f64, f64, usize); 10],
    value: Bets,
    mixed: Bets,
}

struct Game {
    utc: i64,
    h: i64,
    a: i64,
    hg: i64,
    ag: i64,
    season: String,
    book: Option<Book>,
}

/// Matches and closing odds, read in one go: the check then runs without holding the archive.
pub struct Plan<'a> {
    lm: &'a LeagueModel,
    from: i64,
    games: Vec<Game>,
    live: (i64, Option<f64>),
}

impl<'a> Plan<'a> {
    pub fn load(conn: &Connection, lm: &'a LeagueModel, days: i64) -> Plan<'a> {
        let from = crate::db::now() - days * 86400;
        let mut st = conn
            .prepare("SELECT id, utc, home_id, away_id, hg, ag, season FROM matches WHERE league=?1 AND status='ft' AND hg IS NOT NULL AND utc>=?2 ORDER BY utc")
            .unwrap();
        let games = st
            .query_map(params![lm.league.key, from], |r| {
                let (id, utc, h): (i64, i64, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
                Ok(Game { utc, h, a: r.get(3)?, hg: r.get(4)?, ag: r.get(5)?, season: r.get(6)?, book: book_for(conn, lm, id, h, utc, false, true) })
            })
            .unwrap()
            .flatten()
            .collect();
        // Forecasts the app really made before kick-off: the last one of each match.
        let live = conn
            .query_row(
                "SELECT COUNT(*), AVG((p.p_home - (m.hg>m.ag))*(p.p_home - (m.hg>m.ag)) + (p.p_draw - (m.hg=m.ag))*(p.p_draw - (m.hg=m.ag)) + (p.p_away - (m.hg<m.ag))*(p.p_away - (m.hg<m.ag)))
                 FROM predictions p JOIN matches m ON m.id=p.match_id
                 WHERE m.league=?1 AND m.status='ft' AND p.made_at=(SELECT MAX(made_at) FROM predictions q WHERE q.match_id=p.match_id AND q.made_at<m.utc)",
                params![lm.league.key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, None));
        Plan { lm, from, games, live }
    }

    /// Matches of the same day share the fit.
    fn day(&self, games: &[Game]) -> Sums {
        let mut s = Sums::default();
        let lm = self.lm;
        let fits = lm.fit(games[0].utc / 86400 * 86400, &games[0].season);
        for g in games {
            let b = lm.base(&fits, g.h, g.a);
            let y = outcome(b.home, b.away, fits.goals.rho);
            let o = match g.hg.cmp(&g.ag) {
                std::cmp::Ordering::Greater => 0,
                std::cmp::Ordering::Equal => 1,
                std::cmp::Ordering::Less => 2,
            };
            let over = g.hg + g.ag > 2;
            s.model.add(y.p, o, Some(y.over25), over);
            let bin = &mut s.bins[((y.p[0] * 10.0) as usize).min(9)];
            bin.0 += y.p[0];
            bin.1 += (o == 0) as i32 as f64;
            bin.2 += 1;

            // Elo with the ratings of before the match (the share of draws looks at the whole history).
            if let Some(dr) = lm.fd_name.get(&g.h).and_then(|x| lm.elo.before(g.utc / 86400, x)).map(Elo::gap) {
                s.elo.add(lm.elo.probs(dr), o, None, over);
            }
            let Some((book, k)) = g.book.as_ref().and_then(|b| Some((b, fair(&b.odds_1x2)?))) else { continue };
            let k_over = book.odds_ou.and_then(|x| fair(&x)).map(|v| v[0]);
            s.market.add([k[0], k[1], k[2]], o, k_over, over);
            let half: [f64; 3] = std::array::from_fn(|i| 0.5 * y.p[i] + 0.5 * k[i]);
            s.blend.add(half, o, k_over.map(|x| 0.5 * x + 0.5 * y.over25), over);
            for i in 0..3 {
                let odds = book.odds_1x2[i];
                let profit = if i == o { odds - 1.0 } else { -1.0 };
                if y.p[i] * odds > 1.05 {
                    s.value.add(profit);
                }
                if half[i] * odds > 1.03 {
                    s.mixed.add(profit);
                }
            }
        }
        s
    }

    pub fn run(self) -> Backtest {
        let days: Vec<&[Game]> = self.games.chunk_by(|a, b| a.utc / 86400 == b.utc / 86400 && a.season == b.season).collect();
        let mut s = Sums::default();
        for p in super::parallel(&days, |games| self.day(games)) {
            s.model.merge(p.model);
            s.elo.merge(p.elo);
            s.market.merge(p.market);
            s.blend.merge(p.blend);
            for (a, b) in s.bins.iter_mut().zip(p.bins) {
                *a = (a.0 + b.0, a.1 + b.1, a.2 + b.2);
            }
            for (a, b) in [(&mut s.value, p.value), (&mut s.mixed, p.mixed)] {
                *a = Bets { n: a.n + b.n, profit: a.profit + b.profit };
            }
        }
        let mut scores = vec![s.model.score("model")];
        if s.market.n > 0 {
            scores.push(s.market.score("market"));
            scores.push(s.blend.score("blend"));
        }
        if s.elo.n > 0 {
            scores.push(s.elo.score("elo"));
        }
        let calibration = s.bins.iter().enumerate().filter(|(_, b)| b.2 > 0);
        Backtest {
            league: self.lm.league.name.into(),
            from: self.games.first().map_or(self.from, |g| g.utc),
            to: self.games.last().map_or_else(crate::db::now, |g| g.utc),
            scores,
            calibration: calibration.map(|(i, b)| Calib { bin: i as f64 / 10.0, predicted: b.0 / b.2 as f64, observed: b.1 / b.2 as f64, n: b.2 }).collect(),
            value_bets: s.value.n,
            value_roi: s.value.roi(),
            blend_bets: s.mixed.n,
            blend_roi: s.mixed.roi(),
            live_predictions: self.live.0 as usize,
            live_brier: self.live.1,
        }
    }
}
