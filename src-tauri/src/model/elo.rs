//! Elo ratings worked out locally on the football-data.co.uk archive (ClubElo closed its API). The 1X2 probabilities come
//! from how past matches with a similar Elo gap ended, so draws follow the league and not a fixed formula.

use std::collections::HashMap;

pub struct Game {
    pub day: i64,
    pub home: String,
    pub away: String,
    pub gh: i32,
    pub ga: i32,
}

pub struct Elo {
    pub rating: HashMap<String, f64>,
    /// Elo gap (home advantage included) and result (0 = 1, 1 = X, 2 = 2) of past matches.
    history: Vec<(f64, usize)>,
    /// Ratings of the two teams before each match (day, home team): past matches must not see the future.
    pre: HashMap<(i64, String), (f64, f64)>,
}

const K: f64 = 22.0;
const HOME: f64 = 60.0;

impl Elo {
    pub fn build(games: &mut [Game]) -> Elo {
        games.sort_by_key(|g| g.day);
        let mut rating: HashMap<String, f64> = HashMap::new();
        let mut history = Vec::new();
        let mut pre = HashMap::new();
        let first_day = games.first().map_or(0, |g| g.day);
        for g in games.iter() {
            // A team new to the league (promoted) starts below the average.
            for team in [&g.home, &g.away] {
                if !rating.contains_key(team) {
                    let start = if rating.is_empty() { 1500.0 } else { rating.values().sum::<f64>() / rating.len() as f64 - 90.0 };
                    rating.insert(team.clone(), start);
                }
            }
            let before = (rating[&g.home], rating[&g.away]);
            let gap = Elo::gap(before);
            pre.insert((g.day, g.home.clone()), before);
            let (score, result) = match g.gh.cmp(&g.ga) {
                std::cmp::Ordering::Greater => (1.0, 0),
                std::cmp::Ordering::Equal => (0.5, 1),
                std::cmp::Ordering::Less => (0.0, 2),
            };
            // After the first season the ratings have settled: only then results are collected.
            if g.day - first_day > 300 {
                history.push((gap, result));
            }
            let goals = (g.gh - g.ga).abs() as f64;
            let margin = if goals <= 1.0 { 1.0 } else { (goals + 1.0).ln() * 1.2 };
            let delta = K * margin * (score - 1.0 / (1.0 + 10f64.powf(-gap / 400.0)));
            *rating.get_mut(&g.home).unwrap() += delta;
            *rating.get_mut(&g.away).unwrap() -= delta;
        }
        Elo { rating, history, pre }
    }

    /// Ratings of the two teams before a past match.
    pub fn before(&self, day: i64, home: &str) -> Option<(f64, f64)> {
        [day, day - 1, day + 1].iter().find_map(|d| self.pre.get(&(*d, home.to_string())).copied())
    }

    /// Ratings of the two teams as of today.
    pub fn today(&self, home: &str, away: &str) -> Option<(f64, f64)> {
        Some((*self.rating.get(home)?, *self.rating.get(away)?))
    }

    /// How far the home team is ahead, home advantage included.
    pub fn gap((home, away): (f64, f64)) -> f64 {
        home + HOME - away
    }

    /// 1X2 probabilities for an Elo gap: past matches count more the closer their gap was.
    pub fn probs(&self, gap: f64) -> [f64; 3] {
        let width = 55.0;
        let mut sum = [1.0, 0.8, 0.9]; // a small base, so that nothing is impossible
        for &(d, result) in &self.history {
            sum[result] += (-0.5 * ((d - gap) / width).powi(2)).exp();
        }
        let s: f64 = sum.iter().sum();
        sum.map(|v| v / s)
    }
}
