//! Score matrix (Dixon-Coles) and every bet type that depends on goals only.

use super::bets::{bet, sign, Group, Market};
use super::ratings::tau;

/// Goals of each team in the matrix: 0 to 10.
pub const N: usize = 11;
pub type Matrix = Vec<Vec<f64>>;

fn poisson<const K: usize>(l: f64) -> [f64; K] {
    let mut v = [0.0; K];
    v[0] = (-l).exp();
    for k in 1..K {
        v[k] = v[k - 1] * l / k as f64;
    }
    v
}

pub fn matrix(l: f64, m: f64, rho: f64) -> Matrix {
    let (x, y) = (poisson::<N>(l), poisson::<N>(m));
    let mut mx: Matrix = (0..N).map(|h| (0..N).map(|a| x[h] * y[a] * tau(h as u32, a as u32, l, m, rho).max(0.0)).collect()).collect();
    let s: f64 = mx.iter().flatten().sum();
    mx.iter_mut().flatten().for_each(|v| *v /= s);
    mx
}

/// The probabilities everything else starts from.
#[derive(Clone, Copy, Debug)]
pub struct Outcome {
    /// Home win, draw, away win.
    pub p: [f64; 3],
    pub over25: f64,
    /// Both teams score.
    pub gg: f64,
}

impl Outcome {
    /// Average points of the home and of the away team.
    pub fn points(&self) -> (f64, f64) {
        (3.0 * self.p[0] + self.p[1], 3.0 * self.p[2] + self.p[1])
    }
}

/// Same numbers as `matrix`, without building it: odds are turned into goals and seasons simulated thousands of times.
pub fn outcome(l: f64, m: f64, rho: f64) -> Outcome {
    let (x, y) = (poisson::<N>(l), poisson::<N>(m));
    // Independent goals first: a side wins when the other scores less.
    let (mut p, mut below_x, mut below_y) = ([0.0; 3], 0.0, 0.0);
    for k in 0..N {
        p[0] += x[k] * below_y;
        p[1] += x[k] * y[k];
        p[2] += y[k] * below_x;
        below_x += x[k];
        below_y += y[k];
    }
    let mut under = x[0] * (y[0] + y[1] + y[2]) + x[1] * (y[0] + y[1]) + x[2] * y[0];
    let mut gg = (below_x - x[0]) * (below_y - y[0]);
    // Then the four low scores Dixon-Coles corrects.
    let fix = |h: usize, a: usize| x[h] * y[a] * (tau(h as u32, a as u32, l, m, rho).max(0.0) - 1.0);
    let (d00, d10, d01, d11) = (fix(0, 0), fix(1, 0), fix(0, 1), fix(1, 1));
    p[0] += d10;
    p[1] += d00 + d11;
    p[2] += d01;
    under += d00 + d10 + d01 + d11;
    gg += d11;
    let s: f64 = p.iter().sum();
    Outcome { p: p.map(|v| v / s), over25: 1.0 - under / s, gg: gg / s }
}

/// Chance of the scores that satisfy a condition.
pub fn chance(m: &Matrix, wins: impl Fn(i64, i64) -> bool) -> f64 {
    let cells = m.iter().enumerate().flat_map(|(h, row)| row.iter().enumerate().map(move |(a, v)| (h as i64, a as i64, v)));
    cells.filter(|&(h, a, _)| wins(h, a)).map(|c| c.2).sum()
}

pub fn prob(m: &Matrix, key: &str) -> f64 {
    bet(key).map_or(0.0, |wins| chance(m, wins))
}

/// Markets with this prefix, one for each key.
fn markets<K: AsRef<str>>(m: &Matrix, prefix: &str, keys: impl IntoIterator<Item = K>) -> Vec<Market> {
    keys.into_iter().map(|k| Market::new(format!("{prefix}|{}", k.as_ref()), prob(m, k.as_ref()))).collect()
}

/// "tou:h" and the lines → "tou:h:0.5:u", "tou:h:0.5:o"…
fn under_over(key: &str, lines: &[&str]) -> Vec<String> {
    lines.iter().flat_map(|l| ["u", "o"].map(|s| format!("{key}:{l}:{s}"))).collect()
}

fn base_groups(m: &Matrix, prefix: &str, section: u8, lines: &[&str]) -> Vec<Group> {
    let g = |id: &str, markets: Vec<Market>| Group::new(format!("{prefix}-{id}"), section, markets);
    let push = prob(m, "1x2:X");
    vec![
        g("1x2", markets(m, prefix, ["1x2:1", "1x2:X", "1x2:2"])),
        g("dc", markets(m, prefix, ["dc:1X", "dc:X2", "dc:12"])),
        g("ou", markets(m, prefix, under_over("ou", lines))),
        g("gg", markets(m, prefix, ["gg:y", "gg:n"])),
        g("hcp", markets(m, prefix, [-2, -1, 1, 2].iter().flat_map(|l| ["1", "X", "2"].map(|s| format!("hcp:{l}:{s}"))))),
        g("dnb", markets(m, prefix, ["dnb:1", "dnb:2"]).into_iter().map(|k| k.refund(push)).collect()),
    ]
}

fn exact_scores(m: &Matrix, prefix: &str, top: i64) -> Vec<Market> {
    markets(m, prefix, (0..=top).flat_map(|h| (0..=top).map(move |a| format!("re:{h}-{a}"))))
}

/// Every market on the final score.
pub fn full_time(m: &Matrix) -> Vec<Group> {
    let mut g = base_groups(m, "ft", 1, &["0.5", "1.5", "2.5", "3.5", "4.5", "5.5", "6.5"]);
    let mut add = |id: &str, section: u8, markets: Vec<Market>| g.push(Group::new(id, section, markets));
    let ft = |keys: &[&str]| markets(m, "ft", keys);

    // 3. Each team.
    for side in ["h", "a"] {
        add(&format!("ft-tou-{side}"), 3, markets(m, "ft", under_over(&format!("tou:{side}"), &["0.5", "1.5", "2.5", "3.5"])));
    }
    add("ft-sc", 3, ft(&["sc:h:y", "sc:h:n", "sc:a:y", "sc:a:n"]));
    add("ft-cs", 3, ft(&["cs:h", "cs:a"]));
    add("ft-mg", 3, ft(&["mg:h1", "mg:h2", "mg:h3+", "mg:x", "mg:a1", "mg:a2", "mg:a3+"]));

    // 4. Exact scores and combinations.
    let mut exact = exact_scores(m, "ft", 4);
    exact.extend(ft(&["re:other"]));
    add("ft-re", 4, exact);
    add("ft-rem", 4, ft(&["rem:1-0,2-0,3-0", "rem:2-1,3-1,3-2", "rem:0-0,1-1,2-2,3-3", "rem:1-1,2-2,3-3", "rem:0-1,0-2,0-3", "rem:1-2,1-3,2-3"]));
    let lines = ["1.5", "2.5", "3.5"];
    let (one, double) = (["1", "X", "2"], ["1X", "X2", "12"]);
    let both = |key: &str, of: &[&str]| -> Vec<String> { of.iter().flat_map(|r| ["y", "n"].map(|s| format!("{key}:{r}:{s}"))).collect() };
    let totals = |key: &str, of: &[&str]| -> Vec<String> { of.iter().flat_map(|r| under_over(&format!("{key}:{r}"), &lines)).collect() };
    add("ft-c1ou", 4, markets(m, "ft", totals("c1ou", &one)));
    add("ft-c1gg", 4, markets(m, "ft", both("c1gg", &one)));
    add("ft-cd", 4, markets(m, "ft", totals("cdou", &double).into_iter().chain(both("cdgg", &double))));
    // Both teams to score with under 1.5 goals cannot happen.
    add("ft-cggou", 4, markets(m, "ft", totals("cggou", &["y", "n"]).iter().filter(|k| *k != "cggou:y:1.5:u")));

    // 5. Number of goals.
    add("ft-sum", 5, ft(&["sum:0", "sum:1", "sum:2", "sum:3", "sum:4", "sum:5+"]));
    add("ft-pd", 5, ft(&["pd:even", "pd:odd"]));
    g
}

/// The same markets on each half, and those that need both. The model takes the two halves as independent.
pub fn halves(m1: &Matrix, m2: &Matrix) -> Vec<Group> {
    let mut g = Vec::new();
    for (prefix, m) in [("h1", m1), ("h2", m2)] {
        g.extend(base_groups(m, prefix, 2, &["0.5", "1.5", "2.5", "3.5"]));
        g.push(Group::new(format!("{prefix}-re"), 4, exact_scores(m, prefix, 3)));
    }

    // Half time / full time: what matters of each half is who won it and by how much.
    let margins = |m: &Matrix| {
        let mut v = [0.0; 2 * N - 1];
        m.iter().enumerate().for_each(|(h, row)| row.iter().enumerate().for_each(|(a, p)| v[N - 1 + h - a] += p));
        v
    };
    let (d1, d2) = (margins(m1), margins(m2));
    let signs = ["1", "X", "2"];
    let mut table = [[0.0; 3]; 3];
    for (i, p) in d1.iter().enumerate() {
        for (j, q) in d2.iter().enumerate() {
            let of = |d: usize, zero: usize| signs.iter().position(|s| *s == sign(d, zero)).unwrap();
            table[of(i, N - 1)][of(i + j, 2 * (N - 1))] += p * q;
        }
    }
    let half_full = (0..9).map(|i| Market::new(format!("htft|{}/{}", signs[i / 3], signs[i % 3]), table[i / 3][i % 3])).collect();
    g.push(Group::new("htft", 4, half_full));

    let yes_no = |key: &str, p: f64| [Market::new(format!("{key}:y"), p), Market::new(format!("{key}:n"), 1.0 - p)];
    let twice = |key: &str| prob(m1, key) * prob(m2, key);
    g.push(Group::new("both-halves", 3, ["h", "a"].iter().flat_map(|s| yes_no(&format!("bh|{s}"), twice(&format!("sc:{s}:y")))).collect()));
    g.push(Group::new("win-both", 3, vec![Market::new("wb|h", twice("1x2:1")), Market::new("wb|a", twice("1x2:2"))]));
    let (mut totals, mut scores) = (Vec::new(), Vec::new());
    for (half, m) in [("1", m1), ("2", m2)] {
        for side in ["h", "a"] {
            totals.extend(under_over(&format!("tou:{side}"), &["0.5", "1.5", "2.5"]).iter().map(|k| Market::new(format!("h{half}tou|{}", &k[4..]), prob(m, k))));
            scores.push(Market::new(format!("hsc|{half}:{side}"), prob(m, &format!("sc:{side}:y"))));
        }
    }
    g.push(Group::new("team-half-ou", 3, totals));
    g.push(Group::new("team-half-sc", 3, scores));
    g
}

/// Reads the odds back: finds the (home, away) expected goals that give the same 1X2 and Over 2.5 probabilities once the
/// margin is gone. Pattern search on a log scale.
pub fn implied_lambdas(p1x2: [f64; 3], p_over: Option<f64>, rho: f64) -> (f64, f64) {
    let loss = |l: f64, m: f64| {
        let o = outcome(l.exp(), m.exp(), rho);
        (0..3).map(|i| (o.p[i] - p1x2[i]).powi(2)).sum::<f64>() + p_over.map_or(0.0, |po| (o.over25 - po).powi(2))
    };
    let (mut l, mut m) = (1.45f64.ln(), 1.15f64.ln());
    let mut step = 0.4;
    let mut best = loss(l, m);
    while step > 1e-4 {
        let mut improved = false;
        for (dl, dm) in [(step, 0.0), (-step, 0.0), (0.0, step), (0.0, -step), (step, step), (-step, -step), (step, -step), (-step, step)] {
            let e = loss(l + dl, m + dm);
            if e < best {
                best = e;
                l += dl;
                m += dm;
                improved = true;
            }
        }
        if !improved {
            step /= 2.0;
        }
    }
    (l.exp(), m.exp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_matches_the_matrix() {
        for (l, m, rho) in [(1.45, 1.15, -0.05), (0.4, 2.9, -0.12), (3.2, 0.3, 0.08), (1.0, 1.0, 0.0)] {
            let mx = matrix(l, m, rho);
            let o = outcome(l, m, rho);
            let want = ["1x2:1", "1x2:X", "1x2:2", "ou:2.5:o", "gg:y"].map(|k| prob(&mx, k));
            for (got, want) in [o.p[0], o.p[1], o.p[2], o.over25, o.gg].iter().zip(want) {
                assert!((got - want).abs() < 1e-12, "{got} {want}");
            }
        }
    }

    #[test]
    fn reads_the_odds_back() {
        for (l, m) in [(1.8, 0.9), (1.1, 1.3), (2.7, 0.6)] {
            let o = outcome(l, m, -0.05);
            let (x, y) = implied_lambdas(o.p, Some(o.over25), -0.05);
            assert!((x - l).abs() < 0.01 && (y - m).abs() < 0.01, "{x} {y}");
        }
    }

    #[test]
    fn markets_are_consistent() {
        let (m1, m2) = (matrix(0.7, 0.5, 0.0), matrix(0.8, 0.6, 0.0));
        let groups = [full_time(&matrix(1.5, 1.1, -0.05)), halves(&m1, &m2)].concat();
        let sum = |id: &str| groups.iter().find(|g| g.id == id).unwrap().markets.iter().map(|m| m.p).sum::<f64>();
        for id in ["ft-1x2", "h1-1x2", "ft-gg", "ft-mg", "ft-re", "ft-sum", "ft-pd", "htft"] {
            assert!((sum(id) - 1.0).abs() < 1e-9, "{id}: {}", sum(id));
        }
        for g in &groups {
            assert!(g.markets.iter().all(|m| m.p > 0.0 && m.fair >= 1.0), "{}", g.id);
        }
        // Home ahead at the break and at the end.
        let both = groups.iter().find(|g| g.id == "htft").unwrap().markets[0].p;
        let by_hand: f64 = (0..N).flat_map(|h| (0..h).map(move |a| (h, a))).map(|(h, a)| m1[h][a] * chance(&m2, |x, y| h as i64 + x > a as i64 + y)).sum();
        assert!((both - by_hand).abs() < 1e-12);
    }
}
