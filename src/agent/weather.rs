//! Weather for a place in one call, from Open-Meteo (free, no key): now, the next
//! days and the air quality. Asked "aaj Delhi mein mausam kaisa hai?", the model
//! otherwise searched the web, opened pages and ran shell commands: five tool calls
//! and 47 seconds for one answer.

use anyhow::{bail, Context, Result};
use serde_json::Value;

const GEOCODE: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";
const AIR: &str = "https://air-quality-api.open-meteo.com/v1/air-quality";

/// The report for `place`, `days` of forecast (1 to 7).
pub async fn report(client: &reqwest::Client, place: &str, days: u64) -> Result<String> {
    let place = place.trim();
    if place.is_empty() {
        bail!("say which place: a city, or a city and its state or country");
    }
    let days = days.clamp(1, 7).to_string();
    let found: Value = client
        .get(GEOCODE)
        .query(&[
            ("name", place),
            ("count", "1"),
            ("language", "en"),
            ("format", "json"),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("the place search answered with something that is not JSON")?;
    let at = Place::from(&found)
        .with_context(|| format!("no place called {place:?} was found; try the nearest city"))?;
    let (lat, lon) = (at.lat.to_string(), at.lon.to_string());
    let forecast: Value = client
        .get(FORECAST)
        .query(&[
            ("latitude", lat.as_str()),
            ("longitude", lon.as_str()),
            ("current", "temperature_2m,apparent_temperature,relative_humidity_2m,precipitation,weather_code,wind_speed_10m"),
            ("daily", "weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max"),
            ("timezone", "auto"),
            ("forecast_days", days.as_str()),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("the forecast answered with something that is not JSON")?;
    // Air quality is a bonus: the weather stands without it.
    let air: Option<Value> = async {
        client
            .get(AIR)
            .query(&[
                ("latitude", lat.as_str()),
                ("longitude", lon.as_str()),
                ("current", "us_aqi,pm2_5"),
                ("timezone", "auto"),
            ])
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()
    }
    .await;
    render(&at, &forecast, air.as_ref())
}

struct Place {
    name: String,
    lat: f64,
    lon: f64,
}

impl Place {
    fn from(found: &Value) -> Option<Place> {
        let r = found["results"].get(0)?;
        let parts: Vec<&str> = ["name", "admin1", "country"]
            .iter()
            .filter_map(|k| r[*k].as_str())
            .filter(|s| !s.trim().is_empty())
            .collect();
        let mut name: Vec<&str> = Vec::new();
        for p in parts {
            if !name.contains(&p) {
                name.push(p);
            }
        }
        Some(Place {
            name: name.join(", "),
            lat: r["latitude"].as_f64()?,
            lon: r["longitude"].as_f64()?,
        })
    }
}

/// What a WMO weather code means.
fn sky(code: i64) -> &'static str {
    match code {
        0 => "clear sky",
        1 => "mainly clear",
        2 => "partly cloudy",
        3 => "overcast",
        45 | 48 => "fog",
        51 | 53 | 55 => "drizzle",
        56 | 57 => "freezing drizzle",
        61 => "light rain",
        63 => "rain",
        65 => "heavy rain",
        66 | 67 => "freezing rain",
        71 | 73 | 75 | 77 => "snow",
        80 | 81 => "rain showers",
        82 => "violent rain showers",
        85 | 86 => "snow showers",
        95 => "thunderstorm",
        96 | 99 => "thunderstorm with hail",
        _ => "unknown sky",
    }
}

/// How the US AQI number reads.
fn aqi_word(aqi: f64) -> &'static str {
    match aqi as i64 {
        i64::MIN..=50 => "good",
        51..=100 => "moderate",
        101..=150 => "unhealthy for sensitive groups",
        151..=200 => "unhealthy",
        201..=300 => "very unhealthy",
        _ => "hazardous",
    }
}

fn render(at: &Place, f: &Value, air: Option<&Value>) -> Result<String> {
    let c = &f["current"];
    let num = |v: &Value| v.as_f64().map(|x| (x * 10.0).round() / 10.0);
    let temp = num(&c["temperature_2m"]).context("the forecast had no current temperature")?;
    let mut now = format!(
        "{} — now ({}): {temp}°C",
        at.name,
        c["time"].as_str().unwrap_or("").replace('T', " ")
    );
    if let Some(x) = num(&c["apparent_temperature"]) {
        now.push_str(&format!(", feels like {x}°C"));
    }
    if let Some(code) = c["weather_code"].as_i64() {
        now.push_str(&format!(", {}", sky(code)));
    }
    if let Some(x) = num(&c["relative_humidity_2m"]) {
        now.push_str(&format!(", humidity {x}%"));
    }
    if let Some(x) = num(&c["wind_speed_10m"]) {
        now.push_str(&format!(", wind {x} km/h"));
    }
    if let Some(x) = num(&c["precipitation"]).filter(|x| *x > 0.0) {
        now.push_str(&format!(", {x} mm rain in the last hour"));
    }
    if let Some(a) = air.and_then(|a| num(&a["current"]["us_aqi"])) {
        now.push_str(&format!(", air quality AQI {a} ({})", aqi_word(a)));
        if let Some(pm) = air.and_then(|x| num(&x["current"]["pm2_5"])) {
            now.push_str(&format!(", PM2.5 {pm} µg/m³"));
        }
    }
    now.push('.');
    let d = &f["daily"];
    let dates = d["time"].as_array().cloned().unwrap_or_default();
    let mut lines = vec![now];
    for (i, date) in dates.iter().enumerate() {
        let (Some(date), Some(lo), Some(hi)) = (
            date.as_str(),
            num(&d["temperature_2m_min"][i]),
            num(&d["temperature_2m_max"][i]),
        ) else {
            continue;
        };
        let mut line = format!("{date}: {lo}–{hi}°C");
        if let Some(code) = d["weather_code"][i].as_i64() {
            line.push_str(&format!(", {}", sky(code)));
        }
        if let Some(p) = num(&d["precipitation_probability_max"][i]) {
            line.push_str(&format!(", rain chance {p}%"));
        }
        lines.push(line);
    }
    lines.push("Source: Open-Meteo (open-meteo.com).".into());
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_reads_like_a_forecast() {
        let place = Place::from(&json!({"results": [{"name": "Delhi", "admin1": "Delhi", "country": "India", "latitude": 28.65, "longitude": 77.23}]})).unwrap();
        assert_eq!(place.name, "Delhi, India", "a name said twice is said once");
        let forecast = json!({
            "current": {"time": "2026-12-11T21:00", "temperature_2m": 18.04, "apparent_temperature": 16.9, "relative_humidity_2m": 65,
                        "precipitation": 0.0, "weather_code": 0, "wind_speed_10m": 6.3},
            "daily": {"time": ["2026-12-11", "2026-12-12"], "weather_code": [1, 61], "temperature_2m_max": [25.1, 23.0],
                      "temperature_2m_min": [11.9, 12.4], "precipitation_probability_max": [0, 40]}
        });
        let air = json!({"current": {"us_aqi": 168, "pm2_5": 88.4}});
        let text = render(&place, &forecast, Some(&air)).unwrap();
        assert!(text.starts_with("Delhi, India — now (2026-12-11 21:00): 18°C, feels like 16.9°C, clear sky, humidity 65%, wind 6.3 km/h, air quality AQI 168 (unhealthy), PM2.5 88.4 µg/m³."), "{text}");
        assert!(
            text.contains("2026-12-12: 12.4–23°C, light rain, rain chance 40%"),
            "{text}"
        );
        assert!(!text.contains("mm rain"), "no rain is not reported as rain");
        assert!(
            render(&place, &json!({}), None).is_err(),
            "no numbers, no report"
        );
        assert!(Place::from(&json!({"results": []})).is_none());
    }
}
