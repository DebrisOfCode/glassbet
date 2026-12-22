//! Bets on a score. The key of a bet ("1x2:1", "ou:2.5:o", "hcp:-1:X") says when it wins, so the same score matrix gives the
//! chance of one bet and of several on the same match together. The interface makes names and tables out of the keys.

use serde::Serialize;

#[derive(Serialize, Clone)]
pub struct Market {
    pub key: String,
    pub p: f64,
    /// Chance of getting the stake back (draw no bet, whole handicap and total lines).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push: Option<f64>,
    /// Odds that neither win nor lose in the long run.
    pub fair: f64,
    /// Odds of the bookmaker and the chance they imply without the margin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub book: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub book_p: Option<f64>,
}

impl Market {
    pub fn new(key: impl Into<String>, p: f64) -> Market {
        let p = p.clamp(0.0, 1.0);
        Market { key: key.into(), p, push: None, fair: if p > 0.0 { 1.0 / p } else { 0.0 }, book: None, book_p: None }
    }

    /// With a refund the fair odds satisfy p·odds + push = 1.
    pub fn refund(mut self, push: f64) -> Market {
        if push > 0.0 {
            self.push = Some(push);
            self.fair *= 1.0 - push;
        }
        self
    }
}

/// Markets shown together. `section`: the tab they belong to.
#[derive(Serialize, Clone)]
pub struct Group {
    pub id: String,
    pub section: u8,
    pub markets: Vec<Market>,
}

impl Group {
    pub fn new(id: impl Into<String>, section: u8, markets: Vec<Market>) -> Group {
        Group { id: id.into(), section, markets }
    }
}

/// Puts the odds of the bookmaker next to their outcome.
pub fn attach(groups: &mut [Group], key: &str, odds: f64, p: f64) {
    for m in groups.iter_mut().flat_map(|g| g.markets.iter_mut()).filter(|m| m.key == key) {
        (m.book, m.book_p) = (Some(odds), Some(p));
    }
}

/// Who is ahead: "1", "X" or "2".
pub fn sign<T: PartialOrd>(home: T, away: T) -> &'static str {
    if home > away {
        "1"
    } else if home < away {
        "2"
    } else {
        "X"
    }
}

fn over(line: &str, side: &str) -> Option<impl Fn(i64) -> bool> {
    let (line, over) = (line.parse::<f64>().ok()?, side == "o");
    Some(move |v: i64| if over { v as f64 > line } else { (v as f64) < line })
}

fn both_score(side: &str) -> impl Fn(i64, i64) -> bool {
    let yes = side == "y";
    move |h, a| (h > 0 && a > 0) == yes
}

/// "2" → 2..=2, "1-5" → 1..=5, "3+" → from 3 up.
fn band(s: &str) -> Option<std::ops::RangeInclusive<i64>> {
    let n = |s: &str| s.parse::<i64>().ok();
    Some(match (s.strip_suffix('+'), s.split_once('-')) {
        (Some(from), _) => n(from)?..=i64::MAX,
        (_, Some((from, to))) => n(from)?..=n(to)?,
        _ => n(s)?..=n(s)?,
    })
}

pub type Bet<'a> = Box<dyn Fn(i64, i64) -> bool + 'a>;

/// When a bet wins, given the score; `None` if the key is not known. Refunds are up to the caller.
pub fn bet(key: &str) -> Option<Bet<'_>> {
    let parts: Vec<&str> = key.split(':').collect();
    Some(match *parts.as_slice() {
        ["1x2" | "ml" | "dnb" | "dc", s] => Box::new(move |h, a| s.contains(sign(h, a))),
        ["tie", s] => {
            let yes = s == "y";
            Box::new(move |h, a| (h == a) == yes)
        }
        ["ou", l, s] => {
            let f = over(l, s)?;
            Box::new(move |h, a| f(h + a))
        }
        ["tou", side, l, s] => {
            let (f, home) = (over(l, s)?, side == "h");
            Box::new(move |h, a| f(if home { h } else { a }))
        }
        ["hcp", l, s] => {
            let l: f64 = l.parse().ok()?;
            Box::new(move |h, a| sign(h as f64 + l, a as f64) == s)
        }
        ["gg", s] => Box::new(both_score(s)),
        ["sc", side, s] => {
            let (home, yes) = (side == "h", s == "y");
            Box::new(move |h, a| (if home { h } else { a } > 0) == yes)
        }
        ["cs", side] => {
            let home = side == "h";
            Box::new(move |h, a| if home { h > a && a == 0 } else { a > h && h == 0 })
        }
        ["mg", "x"] => Box::new(|h, a| h == a),
        ["mg", s] => {
            let (home, by) = (s.starts_with('h'), band(s.get(1..)?)?);
            Box::new(move |h, a| by.contains(&if home { h - a } else { a - h }))
        }
        ["wm", side, s] => {
            let (home, by) = (side == "1", band(s)?);
            Box::new(move |h, a| by.contains(&if home { h - a } else { a - h }))
        }
        ["re", "other"] => Box::new(|h, a| h > 4 || a > 4),
        ["re" | "rem", list] => {
            let n = |s: &str| s.parse::<i64>().ok();
            let scores: Vec<(i64, i64)> = list.split(',').filter_map(|s| s.split_once('-')).filter_map(|(h, a)| Some((n(h)?, n(a)?))).collect();
            Box::new(move |h, a| scores.contains(&(h, a)))
        }
        ["sum", s] => {
            let of = band(s)?;
            Box::new(move |h, a| of.contains(&(h + a)))
        }
        ["pd", s] => {
            let even = s == "even";
            Box::new(move |h, a| ((h + a) % 2 == 0) == even)
        }
        ["c1ou" | "cdou", r, l, s] => {
            let f = over(l, s)?;
            Box::new(move |h, a| r.contains(sign(h, a)) && f(h + a))
        }
        ["c1gg" | "cdgg", r, s] => {
            let f = both_score(s);
            Box::new(move |h, a| r.contains(sign(h, a)) && f(h, a))
        }
        ["cggou", g, l, s] => {
            let (f, both) = (over(l, s)?, both_score(g));
            Box::new(move |h, a| both(h, a) && f(h + a))
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_say_when_a_bet_wins() {
        let cases = [
            ("1x2:1", (2, 1), true), ("1x2:X", (2, 1), false), ("dc:X2", (1, 1), true), ("dc:12", (1, 1), false), ("ou:2.5:o", (2, 1), true),
            ("ou:3:o", (2, 1), false), ("ou:3:u", (2, 1), false), ("tou:a:0.5:u", (2, 0), true), ("hcp:-1:X", (2, 1), true), ("hcp:-3.5:2", (90, 88), true),
            ("gg:n", (3, 0), true), ("sc:a:y", (3, 0), false), ("cs:h", (3, 0), true), ("mg:h3+", (3, 0), true), ("mg:a1", (0, 1), true), ("mg:a1", (0, 2), false),
            ("wm:2:6-10", (80, 88), true), ("wm:1:26+", (100, 70), true), ("re:other", (5, 0), true), ("rem:1-0,2-0", (2, 0), true), ("sum:5+", (3, 3), true),
            ("sum:4", (3, 2), false), ("pd:even", (0, 0), true), ("c1ou:1:2.5:u", (2, 0), true), ("cdgg:1X:y", (1, 1), true), ("cggou:n:1.5:o", (2, 0), true), ("tie:y", (70, 70), true),
        ];
        for (key, (h, a), wins) in cases {
            assert_eq!(bet(key).unwrap()(h, a), wins, "{key} {h}-{a}");
        }
        for key in ["", "1x2", "ou:x:o", "new:1"] {
            assert!(bet(key).is_none(), "{key}");
        }
    }

    #[test]
    fn refunds_lower_the_fair_odds() {
        let m = Market::new("dnb:1", 0.5).refund(0.25);
        assert!((m.p * m.fair + m.push.unwrap() - 1.0).abs() < 1e-12);
    }
}
