//! Open-Meteo (no key, CC BY 4.0 data): hourly forecasts for the matches FotMob gives no weather for, with one request for
//! several stadiums, and coordinates of the cities when those of the stadium are unknown.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

/// Stadiums per request: with more, the address gets too long.
pub const BATCH: usize = 40;

pub fn forecast_url(places: &[(f64, f64)]) -> String {
    let list = |f: fn(&(f64, f64)) -> f64| places.iter().map(|p| format!("{:.3}", f(p))).collect::<Vec<_>>().join(",");
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&hourly=temperature_2m,precipitation,snowfall,wind_speed_10m,relative_humidity_2m&wind_speed_unit=ms&timeformat=unixtime&forecast_days=8",
        list(|p| p.0), list(|p| p.1)
    )
}

pub fn city_url(city: &str, country: &str) -> String {
    // Only letters, digits and a few other signs go through as they are; the rest must be encoded.
    let q: String = city.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("https://geocoding-api.open-meteo.com/v1/search?name={q}&count=1&language=en&format=json&countryCode={country}")
}

pub fn city(v: &Value) -> Option<(f64, f64)> {
    let r = &v["results"][0];
    Some((r["latitude"].as_f64()?, r["longitude"].as_f64()?))
}

/// Upcoming match with no weather.
pub struct Need {
    pub id: i64,
    pub utc: i64,
    /// Coordinates of the stadium, or just the city.
    pub at: Option<(f64, f64)>,
    pub city: Option<String>,
}

/// Matches of the next 7 days with no weather, or with a forecast older than `max_age`.
pub fn needed(conn: &Connection, league: &str, max_age: i64) -> Vec<Need> {
    let now = crate::db::now();
    let mut st = conn
        .prepare(
            "SELECT m.id, m.utc, m.home_id, IFNULL(i.city, (SELECT g.city FROM ext_games g WHERE g.match_id=m.id AND g.city IS NOT NULL))
             FROM matches m LEFT JOIN match_info i ON i.match_id=m.id LEFT JOIN weather w ON w.match_id=m.id
             WHERE m.league=?1 AND m.status='sched' AND m.utc BETWEEN ?2 AND ?2+7*86400 AND i.weather IS NULL AND IFNULL(w.fetched_at,0) < ?2-?3
             ORDER BY m.utc",
        )
        .unwrap();
    let rows: Vec<(i64, i64, i64, Option<String>)> = st.query_map(params![league, now, max_age], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().flatten().collect();
    rows.into_iter()
        .map(|(id, utc, home, city)| Need {
            id, utc, city,
            // Stadium of the last home match.
            at: conn
                .query_row(
                    "SELECT i.lat, i.lon FROM matches m JOIN match_info i ON i.match_id=m.id WHERE m.home_id=?1 AND i.lat IS NOT NULL ORDER BY m.utc DESC LIMIT 1",
                    params![home],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .ok()
                .flatten(),
        })
        .collect()
}

/// Stores the conditions in the two hours of play, under the keys of FotMob's weather.
pub fn ingest(conn: &Connection, needs: &[Need], v: &Value) {
    let one = [v.clone()];
    let list: &[Value] = v.as_array().map_or(&one, |a| a.as_slice());
    for (n, p) in needs.iter().zip(list) {
        let h = &p["hourly"];
        let Some(i) = h["time"].as_array().and_then(|t| t.iter().position(|x| x.as_i64() == Some(n.utc / 3600 * 3600))) else { continue };
        let at = |k: &str| [h[k][i].as_f64(), h[k][i + 1].as_f64()].into_iter().flatten().fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))));
        let body = json!({
            "apiUsed": "open-meteo", "temperature": h["temperature_2m"][i], "relativeHumidity": h["relative_humidity_2m"][i],
            "precipitation": at("precipitation").unwrap_or(0.0), "snow": at("snowfall").unwrap_or(0.0), "windSpeed": at("wind_speed_10m").unwrap_or(0.0),
        });
        let _ = conn.execute("INSERT OR REPLACE INTO weather VALUES(?1,?2,?3)", params![n.id, body.to_string(), crate::db::now()]);
    }
}
