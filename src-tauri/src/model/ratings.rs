//! Attack and defence strength per team (multiplicative Poisson model, Maher / Dixon-Coles) with time decay: recent
//! matches weigh more. The same fit runs on goals, on xG and on the goals implied by closing odds; promoted teams start
//! from a lower prior.

use std::collections::HashMap;

#[derive(Clone, Copy)]
pub struct Obs {
    pub t: i64,
    pub h: i64,
    pub a: i64,
    pub gh: f64,
    pub ga: f64,
}

#[derive(Clone, Default)]
pub struct Ratings {
    pub base: f64,
    pub home: f64,
    pub att: HashMap<i64, f64>,
    pub def: HashMap<i64, f64>,
    /// "Equivalent" matches (sum of the weights) per team: how reliable the estimate is.
    pub weight: HashMap<i64, f64>,
    pub rho: f64,
    pub n_obs: usize,
}

impl Ratings {
    pub fn lambdas(&self, h: i64, a: i64) -> (f64, f64) {
        let att = |t| *self.att.get(&t).unwrap_or(&0.88);
        let def = |t| *self.def.get(&t).unwrap_or(&1.12);
        (self.base * self.home * att(h) * def(a), self.base * att(a) * def(h))
    }

    /// Weight of the team with less data between two.
    pub fn least_weight(&self, h: i64, a: i64) -> f64 {
        let w = |t| self.weight.get(&t).copied().unwrap_or(0.0);
        w(h).min(w(a))
    }
}

/// Dixon-Coles correction for low scores (0-0, 1-0, 0-1, 1-1).
pub fn tau(x: u32, y: u32, l: f64, m: f64, rho: f64) -> f64 {
    match (x, y) {
        (0, 0) => 1.0 - l * m * rho,
        (0, 1) => 1.0 + l * rho,
        (1, 0) => 1.0 + m * rho,
        (1, 1) => 1.0 - rho,
        _ => 1.0,
    }
}

/// Correlation of low scores when there is not enough data to estimate it.
pub const RHO: f64 = -0.05;
/// Below this weight a match no longer changes the result.
const MIN_WEIGHT: f64 = 1e-4;

/// `prior`: expected (attack, defence) of a team without data (promoted teams < 1 / > 1). `k`: how many matches the prior
/// is worth.
pub fn fit(obs: &[Obs], at: i64, half_life_days: f64, prior: &HashMap<i64, (f64, f64)>, k: f64, with_rho: bool) -> Ratings {
    let used: Vec<(&Obs, f64)> = obs
        .iter()
        .filter(|o| o.t < at)
        .map(|o| (o, 0.5f64.powf((at - o.t) as f64 / 86400.0 / half_life_days)))
        .filter(|x| x.1 > MIN_WEIGHT)
        .collect();
    let sw: f64 = used.iter().map(|x| x.1).sum();
    if sw < 1.0 {
        return Ratings { base: 1.35, home: 1.15, rho: RHO, ..Default::default() };
    }

    // Teams become indices: the backtest runs this fit hundreds of times.
    let mut ids: Vec<i64> = used.iter().flat_map(|(o, _)| [o.h, o.a]).collect();
    ids.sort_unstable();
    ids.dedup();
    let seen = ids.len();
    let mut unseen: Vec<i64> = prior.keys().copied().filter(|t| ids.binary_search(t).is_err()).collect();
    unseen.sort_unstable();
    ids.extend(unseen);
    let index: HashMap<i64, usize> = ids.iter().enumerate().map(|(i, t)| (*t, i)).collect();
    struct Row {
        h: usize,
        a: usize,
        gh: f64,
        ga: f64,
        w: f64,
    }
    let rows: Vec<Row> = used.iter().map(|(o, w)| Row { h: index[&o.h], a: index[&o.a], gh: o.gh, ga: o.ga, w: *w }).collect();
    let n = ids.len();
    let p: Vec<(f64, f64)> = ids.iter().map(|t| prior.get(t).copied().unwrap_or((1.0, 1.0))).collect();

    let mut base = rows.iter().map(|r| r.w * (r.gh + r.ga)).sum::<f64>() / (2.0 * sw);
    let mut home = 1.15;
    let mut att: Vec<f64> = p.iter().map(|x| x.0).collect();
    let mut def: Vec<f64> = p.iter().map(|x| x.1).collect();
    let k = k * base;
    for _ in 0..80 {
        let (mut num, mut den) = (0.0, 0.0);
        for r in &rows {
            num += r.w * r.gh;
            den += r.w * base * att[r.h] * def[r.a];
        }
        home = (num / den).clamp(0.9, 1.6);

        // Per team: goals scored or conceded, and how many an average team would have.
        let mut o_att = vec![(0.0, 0.0); n];
        let mut o_def = vec![(0.0, 0.0); n];
        for r in &rows {
            let (wh, wa) = (r.w * base * home, r.w * base);
            o_att[r.h].0 += r.w * r.gh;
            o_att[r.h].1 += wh * def[r.a];
            o_att[r.a].0 += r.w * r.ga;
            o_att[r.a].1 += wa * def[r.h];
            o_def[r.a].0 += r.w * r.gh;
            o_def[r.a].1 += wh * att[r.h];
            o_def[r.h].0 += r.w * r.ga;
            o_def[r.h].1 += wa * att[r.a];
        }
        let before = (att.clone(), def.clone());
        for t in 0..n {
            att[t] = ((o_att[t].0 + k * p[t].0) / (o_att[t].1 + k)).clamp(0.2, 4.0);
            def[t] = ((o_def[t].0 + k * p[t].1) / (o_def[t].1 + k)).clamp(0.2, 4.0);
        }
        // Geometric mean 1 for attack and defence: the level of the league stays in `base`.
        for m in [&mut att, &mut def] {
            let g = (m[..seen].iter().map(|v| v.ln()).sum::<f64>() / seen as f64).exp();
            m.iter_mut().for_each(|v| *v /= g);
            base *= g;
        }
        let moved = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f64::max);
        if moved(&att, &before.0).max(moved(&def, &before.1)) < 1e-7 {
            break;
        }
    }

    let mut rho = 0.0;
    if with_rho {
        // Only scores up to 1-1 say something about it.
        let low: Vec<(u32, u32, f64, f64, f64)> = rows
            .iter()
            .filter(|r| r.gh <= 1.0 && r.ga <= 1.0)
            .map(|r| (r.gh as u32, r.ga as u32, base * home * att[r.h] * def[r.a], base * att[r.a] * def[r.h], r.w))
            .collect();
        let ll = |rho: f64| low.iter().map(|&(x, y, l, m, w)| w * tau(x, y, l, m, rho).max(1e-9).ln()).sum::<f64>();
        let grid = (0..=70).map(|i| -0.25 + i as f64 * 0.005);
        rho = grid.map(|r| (ll(r), r)).max_by(|a, b| a.0.total_cmp(&b.0)).map_or(RHO, |x| x.1);
    }

    let mut weight = vec![0.0; n];
    for r in &rows {
        weight[r.h] += r.w;
        weight[r.a] += r.w;
    }
    let by_id = |v: Vec<f64>| ids.iter().copied().zip(v).collect::<HashMap<i64, f64>>();
    Ratings { base, home, att: by_id(att), def: by_id(def), weight: by_id(weight), rho, n_obs: used.len() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Four teams, team 1 scores twice as much as the others: the fit must find it, and the prior must hold for a team
    /// that has not played yet.
    #[test]
    fn finds_the_strong_team_and_keeps_the_prior() {
        let mut obs = Vec::new();
        for round in 0..12 {
            for h in 1..=4 {
                for a in 1..=4 {
                    if h != a {
                        let g = |t: i64| if t == 1 { 2.4 } else { 1.2 };
                        obs.push(Obs { t: round * 86400, h, a, gh: g(h) * 1.2, ga: g(a) });
                    }
                }
            }
        }
        let prior = HashMap::from([(9, (0.85, 1.15))]);
        let r = fit(&obs, 13 * 86400, 240.0, &prior, 3.0, true);
        assert!(r.att[&1] > 1.7 * r.att[&2], "{:?}", r.att);
        assert!((r.home - 1.2).abs() < 0.02, "home {}", r.home);
        let (l, m) = r.lambdas(1, 2);
        assert!((l - 2.88).abs() < 0.15 && (m - 1.2).abs() < 0.1, "{l} {m}");
        assert!(r.att[&9] < 0.95 && r.def[&9] > 1.05);
        assert_eq!(r.least_weight(1, 9), 0.0);
    }

    #[test]
    fn ignores_the_future() {
        let obs: Vec<Obs> = (0..40).map(|i| Obs { t: i * 86400, h: i % 5, a: (i + 1) % 5, gh: 1.0, ga: if i < 20 { 1.0 } else { 9.0 } }).collect();
        let r = fit(&obs, 20 * 86400, 240.0, &HashMap::new(), 3.0, false);
        assert_eq!(r.n_obs, 20);
        assert!(r.base < 1.1);
    }
}
