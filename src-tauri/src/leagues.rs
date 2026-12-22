//! Supported leagues and the codes each source uses for them.

use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Sport {
    Football,
    Basket,
}

/// How teams level on points at the end of the season are ranked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tie {
    GoalDifference,
    HeadToHead,
    /// Head-to-head, but the title and the last safe place are decided by a play-off (Serie A).
    PlayOff,
}

/// What follows the regular season.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    /// Nothing: the first of the table is the champion.
    Table,
    /// The first `n` play knock-out matches for the title.
    Knockout(u8),
    /// Greece: the first four meet twice more for the title and the last six for survival, all keeping their points.
    Groups,
}

#[derive(Clone, Copy)]
pub struct League {
    pub key: &'static str,
    pub name: &'static str,
    pub country: &'static str,
    pub sport: Sport,
    pub women: bool,
    /// League id on FotMob (0 = not covered).
    pub fotmob: u32,
    /// Division code of football-data.co.uk ("" = not covered).
    pub fd: &'static str,
    /// League name on Understat (only the main ones are covered).
    pub understat: Option<&'static str>,
    /// ESPN code: scoreboard, statistics and DraftKings odds for football, everything for the NBA and the WNBA.
    pub espn: Option<&'static str>,
    /// Competition code on the official EuroLeague API ("E" EuroLeague, "U" EuroCup).
    pub euroleague: Option<&'static str>,
    /// Seasons named after one year ("2026") instead of two ("2026/2027").
    pub calendar_year: bool,
    /// Relegation places (football) or direct play-off places (basketball). For football FotMob's table has the last word.
    pub spots: u8,
    pub tie: Tie,
    pub finish: Finish,
    /// Football: how often the team just above the relegation places goes down through the relegation play-off (0 = there is
    /// none). From past editions, pulled towards one half where they are few.
    pub play_off_loss: f64,
    /// Basketball: last place that still goes to the play-in (0 = there is none), and whether places count by conference.
    pub play_in: u8,
    pub conferences: bool,
    /// Regulation minutes (basketball: 48 NBA, 40 FIBA and WNBA).
    pub minutes: u8,
}

const fn football(key: &'static str, name: &'static str, country: &'static str, fotmob: u32, fd: &'static str, understat: Option<&'static str>, espn: &'static str, spots: u8) -> League {
    League {
        key, name, country, sport: Sport::Football, women: false, fotmob, fd, understat, espn: Some(espn), euroleague: None,
        calendar_year: false, spots, tie: Tie::GoalDifference, finish: Finish::Table, play_off_loss: 0.0, play_in: 0, conferences: false,
        minutes: 90,
    }
}

const fn women(key: &'static str, name: &'static str, country: &'static str, fotmob: u32, espn: Option<&'static str>, spots: u8) -> League {
    League {
        key, name, country, sport: Sport::Football, women: true, fotmob, fd: "", understat: None, espn, euroleague: None,
        calendar_year: false, spots, tie: Tie::GoalDifference, finish: Finish::Table, play_off_loss: 0.0, play_in: 0, conferences: false,
        minutes: 90,
    }
}

const fn basket(key: &'static str, name: &'static str, country: &'static str, espn: Option<&'static str>, euroleague: Option<&'static str>, minutes: u8, women: bool, spots: u8, play_in: u8) -> League {
    League {
        key, name, country, sport: Sport::Basket, women, fotmob: 0, fd: "", understat: None, espn, euroleague,
        calendar_year: false, spots, tie: Tie::GoalDifference, finish: Finish::Table, play_off_loss: 0.0, play_in, conferences: false,
        minutes,
    }
}

const fn calendar_year(mut l: League) -> League {
    l.calendar_year = true;
    l
}

const fn tie(mut l: League, tie: Tie) -> League {
    l.tie = tie;
    l
}

const fn finish(mut l: League, finish: Finish) -> League {
    l.finish = finish;
    l
}

const fn conferences(mut l: League) -> League {
    l.conferences = true;
    l
}

const fn play_off(mut l: League, loss: f64) -> League {
    l.play_off_loss = loss;
    l
}

pub const LEAGUES: &[League] = &[
    play_off(football("bundesliga", "Bundesliga", "Germany", 54, "D1", Some("Bundesliga"), "ger.1", 2), 0.25),
    play_off(tie(football("primeira", "Primeira Liga", "Portugal", 61, "P1", None, "por.1", 2), Tie::HeadToHead), 0.65),
    play_off(football("eredivisie", "Eredivisie", "Netherlands", 57, "N1", None, "ned.1", 2), 0.75),
    football("premier", "Premier League", "England", 47, "E0", Some("EPL"), "eng.1", 3),
    tie(football("laliga", "La Liga", "Spain", 87, "SP1", Some("La_liga"), "esp.1", 3), Tie::HeadToHead),
    tie(football("seriea", "Serie A", "Italy", 55, "I1", Some("Serie_A"), "ita.1", 3), Tie::PlayOff),
    play_off(football("ligue1", "Ligue 1", "France", 53, "F1", Some("Ligue_1"), "fra.1", 2), 0.55),
    tie(football("superlig", "Süper Lig", "Turkey", 71, "T1", None, "tur.1", 3), Tie::HeadToHead),
    finish(tie(football("greece", "Super League", "Greece", 135, "G1", None, "gre.1", 2), Tie::HeadToHead), Finish::Groups),
    // Women's football: football-data.co.uk does not cover it, ESPN lacks Frauen-Bundesliga and Serie A Femminile.
    play_off(women("wsl", "Women's Super League", "England", 9227, Some("eng.w.1"), 1), 0.5),
    finish(calendar_year(women("nwsl", "NWSL", "United States", 9134, Some("usa.nwsl"), 0)), Finish::Knockout(8)),
    tie(women("ligaf", "Liga F", "Spain", 9907, Some("esp.w.1"), 2), Tie::HeadToHead),
    women("frauenbl", "Frauen-Bundesliga", "Germany", 9676, None, 2),
    finish(tie(women("premiereligue", "Première Ligue", "France", 9677, Some("fra.w.1"), 2), Tie::HeadToHead), Finish::Knockout(4)),
    tie(women("serieaf", "Serie A Femminile", "Italy", 10178, None, 1), Tie::HeadToHead),
    // Basketball.
    conferences(basket("nba", "NBA", "United States", Some("nba"), None, 48, false, 6, 10)),
    calendar_year(basket("wnba", "WNBA", "United States", Some("wnba"), None, 40, true, 8, 0)),
    basket("euroleague", "EuroLeague", "Europe", None, Some("E"), 40, false, 6, 10),
];

/// How the model did over the last two seasons, replayed on results and past odds only (`glassbet --rank`).
#[derive(Serialize)]
pub struct Past {
    /// Winners it called right (1X2 in football) and Over/Under 2.5.
    pub winner: f64,
    pub over_under: Option<f64>,
    /// How far its probabilities were from what happened (Brier score of the two bets; it compares leagues of the same
    /// kind). It says more than the outcomes called right: those depend a lot on chance.
    pub error: f64,
}

/// December 2026.
const PAST: &[(&str, f64, Option<f64>, f64)] = &[
    ("bundesliga", 0.532, Some(0.643), 1.038),
    ("primeira", 0.547, Some(0.572), 1.035),
    ("eredivisie", 0.534, Some(0.614), 1.047),
    ("premier", 0.488, Some(0.584), 1.094),
    ("laliga", 0.534, Some(0.606), 1.042),
    ("seriea", 0.553, Some(0.532), 1.071),
    ("ligue1", 0.539, Some(0.567), 1.065),
    ("superlig", 0.562, Some(0.578), 1.043),
    ("greece", 0.552, Some(0.545), 1.048),
    ("wsl", 0.624, Some(0.599), 0.993),
    ("nwsl", 0.524, Some(0.498), 1.116),
    ("ligaf", 0.579, Some(0.590), 1.007),
    ("frauenbl", 0.687, Some(0.617), 0.914),
    ("premiereligue", 0.650, Some(0.574), 0.926),
    ("serieaf", 0.556, Some(0.573), 1.058),
    ("nba", 0.668, None, 0.213),
    ("wnba", 0.656, None, 0.212),
    ("euroleague", 0.624, None, 0.222),
];

pub fn past(l: &League) -> Past {
    let row = PAST.iter().find(|p| p.0 == l.key);
    row.map_or(Past { winner: 0.0, over_under: None, error: f64::MAX }, |p| Past { winner: p.1, over_under: p.2, error: p.3 })
}

/// Leagues to highlight on the first run: those where the probabilities have been closest to the results, among the ones
/// with matches to come in this month (1-12). Two of the men's nine, one women's and one basketball: more would slow the
/// archive down.
pub fn suggested(l: &League, month: u32) -> bool {
    let summer = (6..=9).contains(&month);
    let playing = |x: &League| if x.calendar_year { summer } else { !summer || x.sport == Sport::Football };
    let group = |x: &League| (x.sport, x.sport == Sport::Football && x.women);
    let places = if group(l) == (Sport::Football, false) { 2 } else { 1 };
    playing(l) && LEAGUES.iter().filter(|x| group(x) == group(l) && playing(x) && past(x).error < past(l).error).count() < places
}

pub fn by_key(key: &str) -> Option<&'static League> {
    LEAGUES.iter().find(|l| l.key == key)
}

/// ISO code of the country, to look the stadium cities up.
pub fn country_code(l: &League) -> &'static str {
    match l.country {
        "Germany" => "DE",
        "Portugal" => "PT",
        "Netherlands" => "NL",
        "England" => "GB",
        "Spain" => "ES",
        "Italy" => "IT",
        "France" => "FR",
        "Turkey" => "TR",
        "Greece" => "GR",
        _ => "US",
    }
}

/// "2026/2027" → "2627" (season code of football-data.co.uk).
pub fn fd_season(season: &str) -> Option<String> {
    let (a, b) = season.split_once('/')?;
    Some(format!("{}{}", a.get(2..4)?, b.get(2..4)?))
}

/// "2026/2027" or "2026" → "2026" (first year).
pub fn start_year(season: &str) -> Option<&str> {
    season.split('/').next().filter(|y| y.len() == 4)
}

/// Season before: "2026/2027" → "2025/2026", "2026" → "2025".
pub fn previous(season: &str) -> Option<String> {
    match season.split_once('/') {
        Some((a, b)) => {
            let a: i32 = a.parse().ok()?;
            let b: i32 = b.parse().ok()?;
            Some(format!("{}/{}", a - 1, b - 1))
        }
        None => Some((season.parse::<i32>().ok()? - 1).to_string()),
    }
}

/// Current season by the European calendar (it starts in July).
pub fn current_season() -> String {
    use chrono::Datelike;
    let now = chrono::Local::now();
    let y = if now.month() >= 7 { now.year() } else { now.year() - 1 };
    format!("{}/{}", y, y + 1)
}

/// Current season of a league. Calendar-year leagues move to the new year only in March (until then the season just closed
/// is still the interesting one).
pub fn season_for(l: &League) -> String {
    use chrono::Datelike;
    let now = chrono::Local::now();
    if l.calendar_year {
        return (if now.month() >= 3 { now.year() } else { now.year() - 1 }).to_string();
    }
    // NBA and EuroLeague start in autumn: from September the new season counts.
    if l.sport == Sport::Basket {
        let y = if now.month() >= 9 { now.year() } else { now.year() - 1 };
        return format!("{}/{}", y, y + 1);
    }
    current_season()
}

/// Current season as the source calls it: for football the latest one FotMob lists, otherwise the one from the calendar.
pub fn season_now(conn: &rusqlite::Connection, l: &League) -> String {
    crate::db::get_setting(conn, &format!("seasons:{}", l.key))
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .and_then(|v| v.into_iter().next())
        .unwrap_or_else(|| season_for(l))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggested_leagues() {
        assert!(LEAGUES.iter().all(|l| past(l).winner > 0.0), "every league has its measure");
        let top = |month| LEAGUES.iter().filter(|l| suggested(l, month)).map(|l| l.key).collect::<Vec<_>>();
        assert_eq!(top(12), ["bundesliga", "primeira", "frauenbl", "nba"]);
        assert_eq!(top(7), ["bundesliga", "primeira", "frauenbl", "wnba"]);
    }

    #[test]
    fn seasons() {
        assert_eq!(fd_season("2026/2027").as_deref(), Some("2627"));
        assert_eq!(previous("2026/2027").as_deref(), Some("2025/2026"));
        assert_eq!(previous("2026").as_deref(), Some("2025"));
        assert!(LEAGUES.iter().filter(|l| l.sport == Sport::Football).all(|l| country_code(l) != "US" || l.country == "United States"));
    }
}
