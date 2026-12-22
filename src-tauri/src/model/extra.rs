//! Markets that need more than the score: corners, cards, sendings-off, penalties, time of the first goal, first and last
//! team to score, extra time.

use super::bets::{Group, Market};
use super::goals::{matrix, prob};
use super::LeagueModel;
use serde::Serialize;

/// Negative binomial with mean `mu` and variance/mean `d` (Poisson when d is about 1).
pub fn nb(mu: f64, d: f64, n: usize) -> Vec<f64> {
    let mut v = vec![0.0; n];
    if mu <= 0.0 {
        v[0] = 1.0;
        return v;
    }
    if d <= 1.01 {
        v[0] = (-mu).exp();
        for k in 1..n {
            v[k] = v[k - 1] * mu / k as f64;
        }
    } else {
        let r = mu / (d - 1.0);
        let p = r / (r + mu);
        v[0] = p.powf(r);
        for k in 1..n {
            v[k] = v[k - 1] * (k as f64 - 1.0 + r) / k as f64 * (1.0 - p);
        }
    }
    let s: f64 = v.iter().sum();
    v.iter_mut().for_each(|x| *x /= s);
    v
}

/// Distribution of the sum of two counts.
fn sum(a: &[f64], b: &[f64]) -> Vec<f64> {
    let mut c = vec![0.0; a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            c[i + j] += x * y;
        }
    }
    c
}

/// Under and Over of a count, line by line.
fn under_over(prefix: &str, d: &[f64], lines: &[f64]) -> Vec<Market> {
    let over = |line: f64| d.iter().enumerate().filter(|(k, _)| *k as f64 > line).map(|(_, p)| p).sum::<f64>();
    lines.iter().flat_map(|&l| [Market::new(format!("{prefix}|{l}:u"), 1.0 - over(l)), Market::new(format!("{prefix}|{l}:o"), over(l))]).collect()
}

fn yes_no(prefix: &str, p: f64) -> Vec<Market> {
    vec![Market::new(format!("{prefix}|y"), p), Market::new(format!("{prefix}|n"), 1.0 - p)]
}

#[derive(Serialize, Clone, Default)]
pub struct Expect {
    pub corners_home: f64,
    pub corners_away: f64,
    pub yellow_home: f64,
    pub yellow_away: f64,
    /// Of the two teams together.
    pub red_total: f64,
    pub penalties: f64,
    pub referee_factor_cards: f64,
    pub referee_factor_pens: f64,
    pub referee_factor_red: f64,
}

#[derive(Serialize, Clone)]
pub struct Referee {
    pub matches: f64,
    pub yellow_pm: Option<f64>,
    pub red_total: Option<f64>,
    pub pen_total: Option<f64>,
}

/// Referee against the league average, pulled towards 1 while the referee has few matches.
fn ref_factor(rate: Option<f64>, league_rate: f64, matches: f64, k: f64) -> f64 {
    match rate {
        Some(r) if league_rate > 0.0 && matches > 0.0 => ((matches * (r / league_rate) + k) / (matches + k)).clamp(0.5, 1.8),
        _ => 1.0,
    }
}

pub fn stat_groups(lm: &LeagueModel, h: i64, a: i64, at: i64, rf: Option<&Referee>) -> (Vec<Group>, Expect) {
    let mut g = Vec::new();
    let mut add = |id: &str, markets: Vec<Market>| g.push(Group::new(id, 5, markets));
    let mut ex = Expect::default();
    let per_match = |total: Option<f64>, r: &Referee| total.map(|t| t / r.matches.max(1.0));

    // --- Corners: how many a team wins × how many the other concedes.
    let c_avg = lm.league_avg(|s| s.corners_for, None);
    if c_avg > 0.0 {
        let won = |t| lm.team_avg(t, at, |s| s.corners_for, c_avg) / c_avg;
        let conceded = |t| lm.team_avg(t, at, |s| s.corners_against, c_avg) / c_avg;
        let lh = lm.league_avg(|s| s.corners_for, Some(true)) * won(h) * conceded(a);
        let la = lm.league_avg(|s| s.corners_for, Some(false)) * won(a) * conceded(h);
        (ex.corners_home, ex.corners_away) = (lh, la);
        let d = lm.corner_dispersion;
        let (dh, da) = (nb(lh, d, 25), nb(la, d, 25));
        add("corners-ou", under_over("corners", &sum(&dh, &da), &[7.5, 8.5, 9.5, 10.5, 11.5, 12.5]));
        let more = |x: &[f64], y: &[f64]| -> f64 { x.iter().enumerate().map(|(i, p)| p * y[..i].iter().sum::<f64>()).sum() };
        let (p1, p2) = (more(&dh, &da), more(&da, &dh));
        add("corners-1x2", vec![Market::new("corners1x2|1", p1), Market::new("corners1x2|X", 1.0 - p1 - p2), Market::new("corners1x2|2", p2)]);
        add("corners-team", [under_over("cornersh", &dh, &[3.5, 4.5, 5.5, 6.5]), under_over("cornersa", &da, &[2.5, 3.5, 4.5, 5.5])].concat());
        let first_half = lm.league_avg(|s| s.corners_for_1h, None);
        if first_half > 0.0 {
            let share = (first_half / c_avg).clamp(0.3, 0.6);
            add("corners-1h", under_over("corners1h", &sum(&nb(lh * share, d, 15), &nb(la * share, d, 15)), &[3.5, 4.5, 5.5]));
        }
    }

    // --- Cards: yellows a team gets × yellows its opponents get, then the referee.
    let y_avg = lm.league_avg(|s| s.yellow, None);
    if y_avg > 0.0 {
        let own = |t| lm.team_avg(t, at, |s| s.yellow, y_avg) / y_avg;
        let caused = |t| lm.team_avg(t, at, |s| s.yellow_opp, y_avg) / y_avg;
        let fy = rf.map_or(1.0, |r| ref_factor(r.yellow_pm, lm.yellow_rate, r.matches, 8.0));
        let fr = rf.map_or(1.0, |r| ref_factor(per_match(r.red_total, r), lm.red_rate, r.matches, 15.0));
        (ex.referee_factor_cards, ex.referee_factor_red) = (fy, fr);
        let yh = lm.league_avg(|s| s.yellow, Some(true)) * own(h) * caused(a) * fy;
        let ya = lm.league_avg(|s| s.yellow, Some(false)) * own(a) * caused(h) * fy;
        (ex.yellow_home, ex.yellow_away) = (yh, ya);
        let reds = lm.red_rate * fr;
        ex.red_total = reds;
        let yd = sum(&nb(yh, lm.card_dispersion, 16), &nb(ya, lm.card_dispersion, 16));
        // The bookmaker's rules: a yellow is one card or 10 points, a red is two cards or 25 points.
        let mut cards = vec![0.0; yd.len() + 8];
        let mut points = vec![0.0; yd.len() * 10 + 100];
        for (y, py) in yd.iter().enumerate() {
            let mut pr = (-reds).exp();
            for r in 0..4 {
                cards[y + 2 * r] += py * pr;
                points[10 * y + 25 * r] += py * pr;
                pr *= reds / (r + 1) as f64;
            }
        }
        add("cards-ou", under_over("cards", &cards, &[2.5, 3.5, 4.5, 5.5, 6.5]));
        add("cards-pts", under_over("cardpts", &points, &[25.5, 35.5, 45.5, 55.5, 65.5]));
        add("red", yes_no("red", 1.0 - (-reds).exp()));
    }

    // --- Penalties awarded: half the two teams, half the league.
    let fp = rf.map_or(1.0, |r| ref_factor(per_match(r.pen_total, r), lm.pen_rate, r.matches, 15.0));
    ex.referee_factor_pens = fp;
    let won = |t: i64| lm.team_avg(t, at, |s| s.pens_for, lm.pen_rate / 2.0);
    ex.penalties = ((won(h) + won(a)) * 0.5 + lm.pen_rate * 0.5) * fp;
    add("penalty", yes_no("pen", 1.0 - (-ex.penalties).exp()));
    (g, ex)
}

/// First and last goal, time of the first goal and extra time, from the final expected goals.
pub fn goal_times(lm: &LeagueModel, lh: f64, la: f64) -> Vec<Group> {
    let tot = lh + la;
    let some = 1.0 - (-tot).exp();
    // Goals fall at a steady pace: whoever scores more is as likely to score first as last.
    let team = |key: &str| vec![
        Market::new(format!("{key}|h"), lh / tot * some), Market::new(format!("{key}|none"), 1.0 - some), Market::new(format!("{key}|a"), la / tot * some),
    ];
    let mut still_nil = 1.0;
    let mut first: Vec<Market> = lm
        .minute_bands
        .iter()
        .enumerate()
        .map(|(band, share)| {
            let none = (-tot * share).exp();
            let m = Market::new(format!("fgmin|{band}"), still_nil * (1.0 - none));
            still_nil *= none;
            m
        })
        .collect();
    first.push(Market::new("fgmin|none", still_nil));

    // Extra time: 30 minutes at a slightly slower pace (tired, careful teams).
    let et = matrix(lh * 30.0 / 90.0 * 0.85, la * 30.0 / 90.0 * 0.85, 0.0);
    let extra = ["1x2:1", "1x2:X", "1x2:2", "ou:0.5:u", "ou:0.5:o", "ou:1.5:u", "ou:1.5:o"].map(|k| Market::new(format!("et|{k}"), prob(&et, k)));
    vec![
        Group::new("first-team", 5, team("firstteam")), Group::new("last-team", 5, team("lastteam")), Group::new("first-goal-min", 5, first),
        Group::new("et", 7, extra.to_vec()),
    ]
}
