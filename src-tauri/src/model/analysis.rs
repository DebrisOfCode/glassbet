//! Full analysis of a match: expected goals from the ratings, context adjustments, comparison with Elo and market, final
//! expected goals and every bet type.

use super::bets::{self, Group};
use super::elo::Elo;
use super::extra::{self, Referee};
use super::goals;
use super::players::{self, PlayerLine, Side};
use super::season::Season;
use super::{is_past, Base, Fits, LeagueModel, Quick};
use crate::leagues::League;
use crate::sources::fpl;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Serialize, Clone)]
pub struct Adjust {
    /// Code the interface translates ("absences", "rest", "weather", "motivation"; basketball: "b2b", "injuries").
    pub id: &'static str,
    pub args: Vec<f64>,
    /// Effect on the goals of the two teams (factor), or on their points in basketball (difference).
    pub home_att: f64,
    pub away_att: f64,
}

#[derive(Serialize, Clone)]
pub struct MethodRow {
    /// Code the interface translates ("goals", "xg", "odds", "elo", "context", "market", "final").
    pub id: &'static str,
    pub args: Vec<f64>,
    /// Where the odds of the "market" row come from ("bfe", "ps", "avg", and "...c" for closing odds).
    pub source: Option<&'static str>,
    pub p1: f64,
    pub px: f64,
    pub p2: f64,
    pub over25: Option<f64>,
    pub gg: Option<f64>,
    pub lh: Option<f64>,
    pub la: Option<f64>,
}

#[derive(Serialize, Clone)]
pub struct Absent {
    pub name: String,
    pub home: bool,
    pub reason: String,
    pub expected_return: String,
    pub xg_share: f64,
}

#[derive(Serialize, Clone)]
pub struct FormItem {
    pub utc: i64,
    pub opponent: String,
    pub home: bool,
    pub gf: i64,
    pub ga: i64,
    pub xgf: Option<f64>,
    pub xga: Option<f64>,
}

#[derive(Serialize, Clone)]
pub struct TeamInfo {
    pub id: i64,
    pub name: String,
    pub attack_goals: f64,
    pub defense_goals: f64,
    pub attack_xg: Option<f64>,
    pub defense_xg: Option<f64>,
    pub attack_odds: Option<f64>,
    pub defense_odds: Option<f64>,
    pub elo: Option<f64>,
    pub rest_days: Option<f64>,
    pub next_days: Option<f64>,
    pub position: Option<usize>,
    pub points: Option<i32>,
    pub form: Vec<FormItem>,
    pub data_weight: f64,
}

#[derive(Serialize, Clone)]
pub struct Analysis {
    pub match_id: i64,
    pub league: String,
    pub league_name: &'static str,
    pub season: String,
    pub round: Option<String>,
    pub utc: i64,
    pub status: String,
    pub score: Option<(i64, i64)>,
    pub home: TeamInfo,
    pub away: TeamInfo,
    pub stadium: Option<String>,
    pub city: Option<String>,
    pub referee: Option<String>,
    pub referee_stats: Option<Referee>,
    pub weather: Option<Value>,
    pub lineup_type: Option<String>,
    pub absents: Vec<Absent>,
    pub methods: Vec<MethodRow>,
    pub adjustments: Vec<Adjust>,
    pub lambda_home: f64,
    pub lambda_away: f64,
    pub rho: f64,
    pub market_weight: f64,
    pub xg_weight: f64,
    pub odds_weight: f64,
    pub first_half_share: f64,
    pub expect: extra::Expect,
    pub groups: Vec<Group>,
    pub players: Vec<PlayerLine>,
    pub user_odds: Vec<(String, f64)>,
    pub warnings: Vec<&'static str>,
}

struct M {
    league: String,
    season: String,
    round: Option<String>,
    utc: i64,
    home_id: i64,
    home: String,
    away_id: i64,
    away: String,
    status: String,
    hg: Option<i64>,
    ag: Option<i64>,
}

fn load_match(conn: &Connection, id: i64) -> Option<M> {
    conn.query_row(
        "SELECT league, season, round, utc, home_id, home, away_id, away, status, hg, ag FROM matches WHERE id=?1",
        params![id],
        |r| Ok(M {
            league: r.get(0)?, season: r.get(1)?, round: r.get(2)?, utc: r.get(3)?, home_id: r.get(4)?, home: r.get(5)?,
            away_id: r.get(6)?, away: r.get(7)?, status: r.get(8)?, hg: r.get(9)?, ag: r.get(10)?,
        }),
    )
    .optional()
    .ok()
    .flatten()
}

/// Takes the bookmaker's margin out (proportionally).
pub fn fair(odds: &[f64]) -> Option<Vec<f64>> {
    if odds.iter().any(|o| *o <= 1.0) {
        return None;
    }
    let inv: Vec<f64> = odds.iter().map(|o| 1.0 / o).collect();
    let s: f64 = inv.iter().sum();
    Some(inv.iter().map(|x| x / s).collect())
}

pub struct Book {
    pub id: &'static str,
    pub odds_1x2: [f64; 3],
    pub odds_ou: Option<[f64; 2]>,
}

/// Columns of a bookmaker in football-data.co.uk: id, 1X2, Over/Under 2.5.
type Columns = (&'static str, [&'static str; 3], [&'static str; 2]);
/// Best first: the sharp prices, then the average of the market.
const CLOSING: [Columns; 3] = [
    ("psc", ["PSCH", "PSCD", "PSCA"], ["PC>2.5", "PC<2.5"]),
    ("bfec", ["BFECH", "BFECD", "BFECA"], ["BFEC>2.5", "BFEC<2.5"]),
    ("avgc", ["AvgCH", "AvgCD", "AvgCA"], ["AvgC>2.5", "AvgC<2.5"]),
];
const EARLY: [Columns; 3] = [
    ("bfe", ["BFEH", "BFED", "BFEA"], ["BFE>2.5", "BFE<2.5"]),
    ("ps", ["PSH", "PSD", "PSA"], ["P>2.5", "P<2.5"]),
    ("avg", ["AvgH", "AvgD", "AvgA"], ["Avg>2.5", "Avg<2.5"]),
];

fn columns<const K: usize>(row: &Value, keys: [&str; K]) -> Option<[f64; K]> {
    let v: Vec<f64> = keys.iter().filter_map(|k| row[*k].as_str()?.parse::<f64>().ok().filter(|x| *x > 1.0)).collect();
    v.try_into().ok()
}

/// Odds of a match from football-data.co.uk. `closing`: closing odds, for matches already played.
pub fn book_from_row(row: &Value, closing: bool) -> Option<Book> {
    let sets = if closing { &CLOSING } else { &EARLY };
    sets.iter().find_map(|(id, x12, ou)| Some(Book { id, odds_1x2: columns(row, *x12)?, odds_ou: columns(row, *ou) }))
}

/// 1X2 and Over 2.5 probabilities in the closing odds of a football-data.co.uk row (earlier odds if there are none), each
/// from the best bookmaker that has it.
pub fn closing(row: &Value) -> Option<([f64; 3], Option<f64>)> {
    let sets = || CLOSING.iter().chain(&EARLY);
    let p = sets().find_map(|s| fair(&columns(row, s.1)?))?;
    let over = sets().find_map(|s| fair(&columns(row, s.2)?)).map(|v| v[0]);
    Some(([p[0], p[1], p[2]], over))
}

/// Goals implied by the last odds ESPN showed before kick-off, by match.
pub fn espn_closing(conn: &Connection, league: &League) -> HashMap<i64, (f64, f64)> {
    let mut st = conn
        .prepare(
            "SELECT g.match_id, o.o1, o.ox, o.o2, o.line, o.o_over, o.o_under FROM ext_games g JOIN espn_odds o ON o.event_id=g.ext_id
             WHERE g.source='espn' AND g.league=?1 AND g.match_id IS NOT NULL AND o.o1 IS NOT NULL",
        )
        .unwrap();
    let f = |r: &rusqlite::Row, i: usize| r.get::<_, Option<f64>>(i).map(Option::unwrap_or_default);
    st.query_map(params![league.key], |r| Ok((r.get::<_, i64>(0)?, [f(r, 1)?, f(r, 2)?, f(r, 3)?], f(r, 4)?, [f(r, 5)?, f(r, 6)?])))
        .unwrap()
        .flatten()
        .filter_map(|(id, x12, line, ou)| {
            let p = fair(&x12)?;
            let over = fair(&ou).filter(|_| (line - 2.5).abs() < 0.01).map(|v| v[0]);
            Some((id, goals::implied_lambdas([p[0], p[1], p[2]], over, super::ratings::RHO)))
        })
        .collect()
}

/// DraftKings odds read from ESPN. The Over/Under counts only on the 2.5 line.
fn espn_book(conn: &Connection, id: i64) -> Option<Book> {
    let row: (Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>, Option<f64>) = conn
        .query_row(
            "SELECT o.o1, o.ox, o.o2, o.line, o.o_over, o.o_under FROM ext_games g JOIN espn_odds o ON o.event_id=g.ext_id WHERE g.source='espn' AND g.match_id=?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()
        .ok()
        .flatten()?;
    let (Some(a), Some(b), Some(c)) = (row.0, row.1, row.2) else { return None };
    let ou = match (row.3, row.4, row.5) {
        (Some(l), Some(o), Some(u)) if (l - 2.5).abs() < 0.01 => Some([o, u]),
        _ => None,
    };
    Some(Book { id: "dk", odds_1x2: [a, b, c], odds_ou: ou })
}

/// Odds of a match: football-data.co.uk (exchange or average of several bookmakers) and, where it has none, ESPN.
/// `fixtures`: upcoming matches too; `closing`: closing odds.
pub fn book_for(conn: &Connection, lm: &LeagueModel, id: i64, home_id: i64, utc: i64, fixtures: bool, closing: bool) -> Option<Book> {
    fd_row(conn, lm, home_id, utc, fixtures).and_then(|r| book_from_row(&r, closing)).or_else(|| espn_book(conn, id))
}

pub fn fd_row(conn: &Connection, lm: &LeagueModel, home_id: i64, utc: i64, fixtures: bool) -> Option<Value> {
    let name = lm.fd_name.get(&home_id).filter(|_| !lm.league.fd.is_empty())?;
    let day = chrono::DateTime::from_timestamp(utc, 0)?.date_naive();
    for d in [day, day.pred_opt()?, day.succ_opt()?] {
        let sql = if fixtures {
            "SELECT row FROM fd WHERE div=?1 AND date=?2 AND home=?3 ORDER BY season='fixtures' DESC LIMIT 1"
        } else {
            "SELECT row FROM fd WHERE div=?1 AND date=?2 AND home=?3 AND season<>'fixtures' LIMIT 1"
        };
        let row: Option<String> = conn
            .query_row(sql, params![lm.league.fd, d.format("%Y-%m-%d").to_string(), name], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        if let Some(r) = row {
            return serde_json::from_str(&r).ok();
        }
    }
    None
}

fn form(conn: &Connection, team: i64, before: i64) -> Vec<FormItem> {
    let mut st = conn
        .prepare(
            "SELECT m.utc, m.home_id, m.home, m.away, m.hg, m.ag, i.xg_h, i.xg_a FROM matches m
             LEFT JOIN match_info i ON i.match_id=m.id
             WHERE (m.home_id=?1 OR m.away_id=?1) AND m.status='ft' AND m.utc<?2 AND m.hg IS NOT NULL
             ORDER BY m.utc DESC LIMIT 6",
        )
        .unwrap();
    st.query_map(params![team, before], |r| {
        let home = r.get::<_, i64>(1)? == team;
        let (hg, ag): (i64, i64) = (r.get(4)?, r.get(5)?);
        let (xh, xa): (Option<f64>, Option<f64>) = (r.get(6)?, r.get(7)?);
        Ok(FormItem {
            utc: r.get(0)?,
            opponent: if home { r.get(3)? } else { r.get(2)? },
            home,
            gf: if home { hg } else { ag },
            ga: if home { ag } else { hg },
            xgf: if home { xh } else { xa },
            xga: if home { xa } else { xh },
        })
    })
    .unwrap()
    .flatten()
    .collect()
}

/// Matches of a team around a moment, cups included: when the one before was, or when the next one is.
fn nearest(conn: &Connection, team: i64, utc: i64, next: bool) -> Option<i64> {
    let (pick, side) = if next { ("MIN", ">?2+3600") } else { ("MAX", "<?2-3600") };
    let sql = format!(
        "SELECT {pick}(utc) FROM (SELECT utc FROM team_fixtures WHERE team_id=?1 AND utc{side}
         UNION ALL SELECT utc FROM matches WHERE home_id=?1 AND utc{side} UNION ALL SELECT utc FROM matches WHERE away_id=?1 AND utc{side})"
    );
    conn.prepare_cached(&sql).and_then(|mut st| st.query_row(params![team, utc], |r| r.get::<_, Option<i64>>(0))).ok().flatten()
}

/// What is known of a match besides the two teams.
#[derive(Default)]
struct Info {
    stadium: Option<String>,
    city: Option<String>,
    referee: Option<String>,
    record: Option<Referee>,
    weather: Option<Value>,
    lineup: Option<String>,
}

fn info(conn: &Connection, id: i64) -> Info {
    let row = |r: &rusqlite::Row| -> rusqlite::Result<(Info, Option<String>)> {
        let (yellow_pm, red_total, pen_total) = (r.get(4)?, r.get(5)?, r.get(6)?);
        let record = r.get::<_, Option<f64>>(3)?.map(|matches| Referee { matches, yellow_pm, red_total, pen_total });
        Ok((Info { stadium: r.get(0)?, city: r.get(1)?, referee: r.get(2)?, record, weather: None, lineup: r.get(8)? }, r.get(7)?))
    };
    let sql = "SELECT stadium, city, referee, ref_matches, ref_yellow_pm, ref_red_total, ref_pen_total, weather, lineup_type FROM match_info WHERE match_id=?1";
    let (mut info, weather) = conn.query_row(sql, params![id], row).optional().ok().flatten().unwrap_or_default();
    // Without FotMob's weather there is Open-Meteo's.
    let other = || conn.query_row("SELECT body FROM weather WHERE match_id=?1", params![id], |r| r.get::<_, String>(0)).optional().ok().flatten();
    info.weather = weather.or_else(other).and_then(|s| serde_json::from_str(&s).ok());
    info
}

/// How things stood before a match: ratings (`None`: today's) and table.
struct Moment {
    fits: Option<Fits>,
    table: Vec<(i64, i32, i32)>,
    down: usize,
}

/// Makes the forecasts of a league. Matches of the same day share ratings and table, so a whole list costs little more
/// than one match.
pub struct Desk<'a> {
    conn: &'a Connection,
    lm: &'a LeagueModel,
    market_weight: f64,
    moments: RefCell<HashMap<(String, i64), Rc<Moment>>>,
    shares: RefCell<HashMap<i64, Rc<HashMap<i64, f64>>>>,
}

/// Expected goals of a match and every step that leads there.
struct Forecast {
    m: M,
    past: bool,
    moment: Rc<Moment>,
    base: Base,
    info: Info,
    absents: Vec<Absent>,
    /// Days since the match before.
    rest: [Option<f64>; 2],
    adjustments: Vec<Adjust>,
    /// Expected goals after the context.
    context: (f64, f64),
    /// Elo of the two teams.
    elo: Option<(f64, f64)>,
    book: Option<Book>,
    /// Goals in the odds of the market.
    market: Option<(f64, f64)>,
    market_weight: f64,
    goals: (f64, f64),
}

impl<'a> Desk<'a> {
    pub fn new(conn: &'a Connection, lm: &'a LeagueModel, market_weight: f64) -> Desk<'a> {
        Desk { conn, lm, market_weight, moments: RefCell::default(), shares: RefCell::default() }
    }

    /// Ratings and table as of today for matches to come, as the day began for past ones: the same rule as the check on past
    /// matches.
    fn moment(&self, m: &M, past: bool) -> Rc<Moment> {
        let at = if past { m.utc / 86400 * 86400 } else { i64::MAX };
        let make = || {
            let season = Season::load(self.conn, self.lm.league, &m.season).at(at);
            Rc::new(Moment { fits: past.then(|| self.lm.fit(at, &m.season)), table: season.positions(), down: season.down })
        };
        self.moments.borrow_mut().entry((m.season.clone(), at)).or_insert_with(make).clone()
    }

    fn fits<'b>(&'b self, moment: &'b Moment) -> &'b Fits {
        moment.fits.as_ref().unwrap_or(&self.lm.now)
    }

    /// Share of the team's non-penalty xG made by each player (last 400 days).
    fn shares(&self, team: i64) -> Rc<HashMap<i64, f64>> {
        let make = || {
            let mut st = self
                .conn
                .prepare_cached(
                    "SELECT IFNULL(s.player_id,0), SUM(s.xg) FROM shots s JOIN matches m ON m.id=s.match_id
                     WHERE (m.home_id=?1 OR m.away_id=?1) AND s.team_id=?1 AND m.utc>=?2 AND s.situation<>'Penalty' GROUP BY 1",
                )
                .unwrap();
            let since = crate::db::now() - 400 * 86400;
            let made: Vec<(i64, f64)> = st.query_map(params![team, since], |r| Ok((r.get(0)?, r.get::<_, Option<f64>>(1)?.unwrap_or(0.0)))).unwrap().flatten().collect();
            let all = made.iter().map(|x| x.1).sum::<f64>().max(1e-9);
            Rc::new(made.into_iter().map(|(player, xg)| (player, xg / all)).collect())
        };
        self.shares.borrow_mut().entry(team).or_insert_with(make).clone()
    }

    fn forecast(&self, id: i64) -> Option<Forecast> {
        let (conn, lm) = (self.conn, self.lm);
        let m = load_match(conn, id)?;
        let (h, a) = (m.home_id, m.away_id);

        // --- 1. Ratings.
        let past = is_past(&m.status, m.utc);
        let moment = self.moment(&m, past);
        let fits = self.fits(&moment);
        let rho = fits.goals.rho;
        let base = lm.base(fits, h, a);
        let (mut lh, mut la) = (base.home, base.away);

        // --- 2. Context.
        let mut adjustments = Vec::new();
        let mut adjust = |id: &'static str, args: Vec<f64>, home_att: f64, away_att: f64| {
            lh *= home_att;
            la *= away_att;
            adjustments.push(Adjust { id, args, home_att, away_att });
        };
        let info = info(conn, id);

        // Absences: attack goes down with the xG the missing players make, defence with the value of the missing defenders.
        let (absents, att, def) = self.absences(id, h, a, past);
        // The replacement makes up for about 40% of what is lost.
        let less = att.map(|x| 1.0 - (x * 0.6).min(0.25));
        // With a weaker defence the others score more.
        let more = def.map(|x| 1.0 + (x * 0.5).min(0.15));
        if less.iter().chain(&more).any(|f| (f - 1.0).abs() > 0.001) {
            adjust("absences", vec![att[0], att[1], def[0], def[1]], less[0] * more[1], less[1] * more[0]);
        }

        // Rest: less than 4 days since the last match (cups included) weighs on attack and defence.
        let rest = [h, a].map(|t| nearest(conn, t, m.utc, false).map(|p| (m.utc - p) as f64 / 86400.0));
        let [fh, fa] = rest.map(|r| if r.is_some_and(|d| d < 3.6) { 0.96 } else { 1.0 });
        if fh < 1.0 || fa < 1.0 {
            adjust("rest", rest.map(|r| r.unwrap_or(f64::NAN)).into(), fh / fa, fa / fh);
        }

        // Weather: heavy rain, snow or wind mean fewer goals.
        if let Some(w) = &info.weather {
            let [rain, wind, snow] = ["precipitation", "windSpeed", "snow"].map(|k| w[k].as_f64().unwrap_or(0.0));
            let f = if rain > 4.0 || snow > 0.5 || wind > 12.0 { 0.95 } else if rain > 1.5 || wind > 9.0 { 0.98 } else { 1.0 };
            if f < 1.0 {
                adjust("weather", vec![rain, wind, snow], f, f);
            }
        }

        // Motivation: at the end of the season, a team with nothing left to play for (far from both Europe and relegation).
        let table = &moment.table;
        let [mh, ma] = [h, a].map(|t| {
            let Some(&(_, points, played)) = table.iter().find(|r| r.0 == t) else { return 1.0 };
            let left = (table.len() as i32 - 1) * 2 - played;
            if !(0..=6).contains(&left) || table.len() < 8 {
                return 1.0;
            }
            // Points of the last European place and of the best team going down.
            let (europe, down) = (table[5].1, table.get(table.len() - moment.down.max(1)).map_or(0, |r| r.1));
            if points + 3 * left < europe && points - down > 3 * left { 0.96 } else { 1.0 }
        });
        if mh < 1.0 || ma < 1.0 {
            adjust("motivation", vec![], mh, ma);
        }
        let context = (lh, la);

        // --- 3. Elo and market.
        let names = lm.fd_name.get(&h).zip(lm.fd_name.get(&a));
        let elo = names.and_then(|(nh, na)| if past { lm.elo.before(m.utc / 86400, nh) } else { lm.elo.today(nh, na) });
        let book = book_for(conn, lm, id, h, m.utc, true, past);
        let market = book.as_ref().and_then(|b| {
            let p = fair(&b.odds_1x2)?;
            Some(goals::implied_lambdas([p[0], p[1], p[2]], b.odds_ou.and_then(|o| fair(&o)).map(|v| v[0]), rho))
        });

        // --- 4. Final expected goals: geometric mean of model and market; Elo then corrects the balance between the teams.
        let mw = if market.is_some() { self.market_weight } else { 0.0 };
        if let Some((x, y)) = market {
            lh = (lh.ln() * (1.0 - mw) + x.ln() * mw).exp();
            la = (la.ln() * (1.0 - mw) + y.ln() * mw).exp();
        }
        if let Some(elo) = elo {
            // Moves the ratio between the two towards the one Elo suggests (15%), leaving the total as it is.
            let target = goals::implied_lambdas(lm.elo.probs(Elo::gap(elo)), None, rho);
            let ratio = ((lh / la).ln() * 0.85 + (target.0 / target.1).ln() * 0.15).exp();
            let total = lh + la;
            la = total / (1.0 + ratio);
            lh = total - la;
        }
        Some(Forecast { m, past, moment, base, info, absents, rest, adjustments, context, elo, book, market, market_weight: mw, goals: (lh, la) })
    }

    /// Who is missing, with the xG and the value in defence each team loses (home, away).
    fn absences(&self, id: i64, h: i64, a: i64, past: bool) -> (Vec<Absent>, [f64; 2], [f64; 2]) {
        let (conn, lm) = (self.conn, self.lm);
        let (mut absents, mut att, mut def) = (Vec::new(), [0.0; 2], [0.0; 2]);
        let mut st = conn
            .prepare_cached("SELECT player_id, name, team_id, reason, expected_return, market_value, position_id FROM lineup WHERE match_id=?1 AND role='out'")
            .unwrap();
        type Line = (i64, Option<String>, i64, Option<String>, Option<String>, Option<f64>, Option<i64>);
        let rows: Vec<Line> = st
            .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
            .unwrap()
            .flatten()
            .collect();
        let value = |team: i64| -> f64 {
            let sql = "SELECT IFNULL(SUM(market_value),0) FROM lineup WHERE match_id=?1 AND team_id=?2";
            conn.query_row(sql, params![id, team], |r| r.get(0)).unwrap_or(0.0)
        };
        let values = if rows.is_empty() { [0.0; 2] } else { [value(h), value(a)] };
        for (player, name, team, reason, back, price, position) in rows {
            // "Doubtful" counts half.
            let w = if back.as_deref() == Some("Doubtful") { 0.5 } else { 1.0 };
            let side = (team != h) as usize;
            let share = self.shares(team).get(&player).copied().unwrap_or(0.0);
            att[side] += share * w;
            if matches!(position, Some(0) | Some(1)) {
                def[side] += price.unwrap_or(0.0) / values[side].max(1.0) * w;
            }
            absents.push(Absent {
                name: name.unwrap_or_default(), home: side == 0, reason: reason.unwrap_or_default(), expected_return: back.unwrap_or_default(), xg_share: share,
            });
        }
        // Premier League without FotMob's list of absentees: Fantasy has its own, with the chance of playing.
        if absents.is_empty() && lm.league.key == "premier" && !past {
            for (side, team) in [h, a].into_iter().enumerate() {
                for o in fpl::absents(conn, team) {
                    att[side] += o.xg_share * o.miss;
                    // Without market values a defender is worth a twentieth of the squad.
                    if matches!(o.position, Some(0) | Some(1)) {
                        def[side] += 0.05 * o.miss;
                    }
                    absents.push(Absent { name: o.name, home: side == 0, reason: o.reason.into(), expected_return: o.expected_return, xg_share: o.xg_share });
                }
            }
        }
        (absents, att, def)
    }

    /// The main numbers only: the same ones the full analysis ends with.
    pub fn quick(&self, id: i64) -> Option<Quick> {
        let f = self.forecast(id)?;
        let o = goals::outcome(f.goals.0, f.goals.1, self.fits(&f.moment).goals.rho);
        Some(Quick { p1: o.p[0], px: o.p[1], p2: o.p[2], over25: Some(o.over25), gg: Some(o.gg), market: f.market.is_some(), ..Quick::default() })
    }
}

pub fn analyze(conn: &Connection, lm: &LeagueModel, id: i64, market_weight: f64) -> Option<Analysis> {
    let desk = Desk::new(conn, lm, market_weight);
    let Forecast { m, past, moment, base, info, absents, rest, adjustments, context, elo, book, market, market_weight: mw, goals: (lh, la) } = desk.forecast(id)?;
    let (h, a) = (m.home_id, m.away_id);
    let fits = desk.fits(&moment);
    let (rg, rx, ro) = (&fits.goals, &fits.xg, &fits.odds);
    let rho = rg.rho;
    let mut warnings = Vec::new();
    if base.xg_weight == 0.0 {
        warnings.push("no_xg");
    }
    let dw = |t: i64| rg.weight.get(&t).copied().unwrap_or(0.0);
    if dw(h) < 5.0 || dw(a) < 5.0 {
        warnings.push("few_data");
    }
    if book.is_none() {
        warnings.push("no_market");
    }

    // The methods side by side.
    let summary = |id: &'static str, args: Vec<f64>, (l, m): (f64, f64)| {
        let o = goals::outcome(l, m, rho);
        MethodRow {
            id, args, source: None, p1: o.p[0], px: o.p[1], p2: o.p[2],
            over25: Some(o.over25), gg: Some(o.gg), lh: Some(l), la: Some(m),
        }
    };
    let mut methods = vec![summary("goals", vec![rho, super::HALF_LIFE_GOALS], rg.lambdas(h, a))];
    if rx.n_obs > 0 {
        methods.push(summary("xg", vec![rx.n_obs as f64], rx.lambdas(h, a)));
    }
    if ro.n_obs > 0 {
        methods.push(summary("odds", vec![ro.n_obs as f64], ro.lambdas(h, a)));
    }
    if let Some(elo) = elo {
        let p = lm.elo.probs(Elo::gap(elo));
        methods.push(MethodRow { id: "elo", args: vec![Elo::gap(elo)], source: None, p1: p[0], px: p[1], p2: p[2], over25: None, gg: None, lh: None, la: None });
    }
    methods.push(summary("context", vec![base.xg_weight, base.odds_weight], context));
    if let Some(((b, p), (l, m))) = book.as_ref().and_then(|b| Some((b, fair(&b.odds_1x2)?))).zip(market) {
        let margin = b.odds_1x2.iter().map(|o| 1.0 / o).sum::<f64>() - 1.0;
        methods.push(MethodRow {
            id: "market", args: vec![margin], source: Some(b.id), p1: p[0], px: p[1], p2: p[2],
            over25: b.odds_ou.and_then(|o| fair(&o)).map(|v| v[0]), gg: None, lh: Some(l), la: Some(m),
        });
    }
    methods.push(summary("final", vec![mw], (lh, la)));

    // Bet types.
    let mx = goals::matrix(lh, la, rho);
    let s1 = lm.first_half_share;
    let half = |share: f64| goals::matrix(lh * share, la * share, 0.0);
    let mut groups = goals::full_time(&mx);
    groups.extend(goals::halves(&half(s1), &half(1.0 - s1)));
    let (sg, expect) = extra::stat_groups(lm, h, a, m.utc, info.record.as_ref());
    groups.extend(sg);
    groups.extend(extra::goal_times(lm, lh, la));

    let official = info.lineup.as_deref() == Some("standard");
    if !official && !past {
        warnings.push("lineup_unofficial");
    }
    let pen_goals = expect.penalties * 0.77 / 2.0;
    let taker = |team: i64| move |squad: &[(&str, i64)]| (lm.league.key == "premier").then(|| fpl::penalty_taker(conn, team, squad)).flatten();
    let mut scorers = players::lines(conn, id, Side { id: h, name: &m.home, home: true, goals: lh, pen_goals }, official, taker(h));
    scorers.extend(players::lines(conn, id, Side { id: a, name: &m.away, home: false, goals: la, pen_goals }, official, taker(a)));
    if scorers.is_empty() {
        warnings.push("no_lineup");
    } else {
        groups.extend(players::groups(&scorers, lh, la, &mx));
    }
    // No odds here: the interface sends to the outrights of the league.
    groups.push(Group::new("knockout", 7, vec![]));

    // Market odds next to the matching outcomes.
    if let Some(b) = &book {
        let mut put = |odds: &[f64], keys: &[&str]| {
            for ((odds, p), key) in odds.iter().zip(fair(odds).unwrap_or_default()).zip(keys) {
                bets::attach(&mut groups, key, *odds, p);
            }
        };
        put(&b.odds_1x2, &["ft|1x2:1", "ft|1x2:X", "ft|1x2:2"]);
        if let Some(o) = b.odds_ou {
            put(&o, &["ft|ou:2.5:o", "ft|ou:2.5:u"]);
        }
    }

    let user_odds: Vec<(String, f64)> = {
        let mut st = conn.prepare("SELECT market, odds FROM user_odds WHERE match_id=?1").unwrap();
        st.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
    };

    let place = |t: i64| moment.table.iter().position(|r| r.0 == t && r.2 > 0);
    let team = |t: i64, name: &str, rest: Option<f64>, elo: Option<f64>| TeamInfo {
        id: t,
        name: name.to_string(),
        attack_goals: *rg.att.get(&t).unwrap_or(&1.0),
        defense_goals: *rg.def.get(&t).unwrap_or(&1.0),
        attack_xg: rx.att.get(&t).copied(),
        defense_xg: rx.def.get(&t).copied(),
        attack_odds: ro.att.get(&t).copied(),
        defense_odds: ro.def.get(&t).copied(),
        elo,
        rest_days: rest,
        next_days: nearest(conn, t, m.utc, true).map(|n| (n - m.utc) as f64 / 86400.0),
        position: place(t).map(|p| p + 1),
        points: place(t).map(|p| moment.table[p].1),
        form: form(conn, t, m.utc),
        data_weight: dw(t),
    };

    let analysis = Analysis {
        match_id: id,
        league: m.league.clone(),
        league_name: lm.league.name,
        season: m.season.clone(),
        round: m.round.clone(),
        utc: m.utc,
        status: m.status.clone(),
        score: m.hg.zip(m.ag),
        home: team(h, &m.home, rest[0], elo.map(|e| e.0)),
        away: team(a, &m.away, rest[1], elo.map(|e| e.1)),
        stadium: info.stadium, city: info.city, referee: info.referee, referee_stats: info.record,
        weather: info.weather, lineup_type: info.lineup, absents, methods, adjustments,
        lambda_home: lh, lambda_away: la, rho, market_weight: mw, xg_weight: base.xg_weight, odds_weight: base.odds_weight, first_half_share: s1,
        expect, groups, players: scorers, user_odds, warnings,
    };

    // Forecasts made before kick-off are kept, to check them against the result.
    if !past {
        let hour = crate::db::now() / 3600 * 3600;
        let o = goals::outcome(lh, la, rho);
        let _ = conn.execute("INSERT OR REPLACE INTO predictions VALUES(?1,?2,?3,?4,?5,?6,?7)", params![id, hour, o.p[0], o.p[1], o.p[2], o.over25, o.gg]);
    }
    Some(analysis)
}

/// Joint probability of several outcomes of the same match: exact for those on the final score (same matrix), the others
/// are taken as independent.
pub fn joint(a: &Analysis, keys: &[String]) -> (f64, bool) {
    let (ft, other): (Vec<&String>, Vec<&String>) = keys.iter().partition(|k| k.starts_with("ft|") && !k.contains("|dnb:"));
    let bets: Vec<_> = ft.iter().map(|k| bets::bet(&k[3..])).collect();
    let mx = goals::matrix(a.lambda_home, a.lambda_away, a.rho);
    let exact = goals::chance(&mx, |h, a| bets.iter().all(|b| b.as_ref().is_some_and(|wins| wins(h, a))));
    let single = |key: &str| a.groups.iter().flat_map(|g| &g.markets).find(|m| m.key == key).map_or(0.0, |m| m.p);
    let p = other.iter().map(|k| single(k)).product::<f64>() * exact;
    (p, other.len() > 1 || (!other.is_empty() && !ft.is_empty()))
}
