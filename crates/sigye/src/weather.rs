//! Weather data fetching for dynamic weather background.
//!
//! Fetches weather data from wttr.in in a background thread. The background style
//! is resolved from that data whenever it is asked for, so dawn, day, dusk and
//! night follow the clock rather than the time of the last fetch.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Timelike;
use serde::Deserialize;
use sigye_core::{BackgroundStyle, TimeOfDay};

/// How long to wait after a successful fetch before fetching again.
const FETCH_INTERVAL: Duration = Duration::from_secs(30 * 60);

/// How long to wait after a failed fetch before trying again.
const RETRY_INTERVAL: Duration = Duration::from_secs(60);

/// How often the fetch thread wakes to check whether to stop or fetch.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Timeout for HTTP requests.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Civil twilight duration in minutes (~30 minutes before sunrise / after sunset).
const CIVIL_TWILIGHT_MINUTES: u32 = 30;

/// Simplified weather condition categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeatherCondition {
    Clear,
    PartlyCloudy,
    Cloudy,
    Rain,
    HeavyRain,
    Thunderstorm,
    Snow,
    Fog,
    Windy,
}

/// Parsed weather data from wttr.in API.
#[derive(Debug, Clone)]
pub struct WeatherData {
    /// Current weather condition.
    pub condition: WeatherCondition,
    /// Temperature in Celsius.
    pub temp_c: i32,
    /// Latitude (for aurora calculation).
    pub latitude: f32,
    /// Sunrise as wttr.in reports it (e.g., "06:45 AM").
    pub sunrise: Option<String>,
    /// Sunset as wttr.in reports it (e.g., "07:30 PM").
    pub sunset: Option<String>,
}

impl WeatherData {
    /// The background for this weather at `minutes` past local midnight.
    ///
    /// Sunrise and sunset are in the location's local time but are compared with
    /// this machine's clock, so a location in another time zone is misjudged.
    fn background_at(&self, minutes: u32) -> BackgroundStyle {
        let sunrise = self.sunrise.as_deref().and_then(parse_time_to_minutes);
        let sunset = self.sunset.as_deref().and_then(parse_time_to_minutes);
        let time_of_day = time_of_day(
            minutes,
            sunrise.unwrap_or(6 * 60),
            sunset.unwrap_or(18 * 60),
        );
        map_weather_to_background(self, time_of_day)
    }
}

impl Default for WeatherData {
    fn default() -> Self {
        Self {
            condition: WeatherCondition::Clear,
            temp_c: 20,
            latitude: 0.0,
            sunrise: None,
            sunset: None,
        }
    }
}

/// wttr.in JSON response structure (partial - only fields we need).
#[derive(Debug, Deserialize)]
struct WttrResponse {
    current_condition: Vec<CurrentCondition>,
    nearest_area: Option<Vec<NearestArea>>,
    weather: Option<Vec<DailyWeather>>,
}

#[derive(Debug, Deserialize)]
struct CurrentCondition {
    #[serde(rename = "weatherCode")]
    weather_code: String,
    #[serde(rename = "temp_C")]
    temp_c: String,
    #[serde(rename = "windspeedKmph")]
    windspeed_kmph: String,
}

#[derive(Debug, Deserialize)]
struct NearestArea {
    latitude: String,
}

#[derive(Debug, Deserialize)]
struct DailyWeather {
    astronomy: Vec<Astronomy>,
}

#[derive(Debug, Deserialize)]
struct Astronomy {
    sunrise: String,
    sunset: String,
}

/// Weather monitor that fetches weather data in a background thread.
#[derive(Debug)]
pub struct WeatherMonitor {
    /// Latest weather fetched, if any fetch has succeeded yet.
    weather: Arc<RwLock<Option<WeatherData>>>,
    /// Location string (empty for auto-detect).
    location: String,
    /// Cleared to tell the fetch thread to exit.
    running: Arc<AtomicBool>,
}

impl WeatherMonitor {
    /// Create a new weather monitor.
    pub fn new(location: String) -> Self {
        Self {
            weather: Arc::new(RwLock::new(None)),
            location,
            running: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Start the background fetching thread.
    pub fn start(&self) {
        if self.running.swap(true, Ordering::Relaxed) {
            return; // Already running
        }

        let weather = self.weather.clone();
        let location = self.location.clone();
        let running = self.running.clone();

        thread::spawn(move || {
            let mut next_fetch = Instant::now();
            while running.load(Ordering::Relaxed) {
                if Instant::now() >= next_fetch {
                    next_fetch = Instant::now() + record_fetch(&weather, fetch_weather(&location));
                }
                thread::sleep(POLL_INTERVAL);
            }
        });
    }

    /// Stop the background thread.
    pub fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
    }

    /// Get the background style for the latest weather at the current time, or
    /// Starfield until the first fetch succeeds.
    pub fn get_background(&self) -> BackgroundStyle {
        let now = chrono::Local::now();
        let minutes = now.hour() * 60 + now.minute();
        self.weather
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or(BackgroundStyle::Starfield, |weather| {
                weather.background_at(minutes)
            })
    }

    /// Get the sunrise and sunset times (if available).
    pub fn get_sunrise_sunset(&self) -> Option<(String, String)> {
        let weather = self.weather.read().unwrap_or_else(PoisonError::into_inner);
        let weather = weather.as_ref()?;
        Some((weather.sunrise.clone()?, weather.sunset.clone()?))
    }
}

impl Drop for WeatherMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Store the outcome of a fetch and return how long to wait before the next one.
fn record_fetch(
    weather: &RwLock<Option<WeatherData>>,
    result: Result<WeatherData, String>,
) -> Duration {
    match result {
        Ok(data) => {
            *weather.write().unwrap_or_else(PoisonError::into_inner) = Some(data);
            FETCH_INTERVAL
        }
        // Keep showing the last weather fetched: a slightly stale guess beats a
        // placeholder. Retry soon.
        Err(_) => RETRY_INTERVAL,
    }
}

/// Fetch the current weather for `location` (empty for auto-detect by IP).
fn fetch_weather(location: &str) -> Result<WeatherData, String> {
    let url = if location.is_empty() {
        "https://wttr.in/?format=j1".to_string()
    } else {
        format!("https://wttr.in/{}?format=j1", url_encode(location))
    };

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .new_agent();

    let response: WttrResponse = agent
        .get(&url)
        .call()
        .map_err(|e| format!("HTTP error: {e}"))?
        .body_mut()
        .read_json()
        .map_err(|e| format!("JSON parse error: {e}"))?;

    parse_weather_response(response)
}

/// Parse a WttrResponse into WeatherData.
fn parse_weather_response(response: WttrResponse) -> Result<WeatherData, String> {
    // Extract current condition
    let current = response
        .current_condition
        .first()
        .ok_or("No current condition")?;

    let temp_c = current.temp_c.parse().unwrap_or(15);
    let wind_kmph: u32 = current.windspeed_kmph.parse().unwrap_or(0);
    let condition = parse_weather_code(&current.weather_code);

    // Check for high wind override
    let condition = if wind_kmph > 50
        && !matches!(
            condition,
            WeatherCondition::Thunderstorm | WeatherCondition::HeavyRain
        ) {
        WeatherCondition::Windy
    } else {
        condition
    };

    // Get latitude for aurora calculation
    let latitude = response
        .nearest_area
        .as_ref()
        .and_then(|areas| areas.first())
        .and_then(|area| area.latitude.parse().ok())
        .unwrap_or(0.0);

    let astronomy = response
        .weather
        .as_ref()
        .and_then(|days| days.first())
        .and_then(|day| day.astronomy.first());

    Ok(WeatherData {
        condition,
        temp_c,
        latitude,
        sunrise: astronomy.map(|astro| astro.sunrise.clone()),
        sunset: astronomy.map(|astro| astro.sunset.clone()),
    })
}

/// Classify `minutes` past midnight given sunrise and sunset in the same units.
fn time_of_day(minutes: u32, sunrise: u32, sunset: u32) -> TimeOfDay {
    if (sunrise.saturating_sub(CIVIL_TWILIGHT_MINUTES)..sunrise).contains(&minutes) {
        TimeOfDay::Dawn
    } else if (sunset..sunset + CIVIL_TWILIGHT_MINUTES).contains(&minutes) {
        TimeOfDay::Dusk
    } else if (sunrise..sunset).contains(&minutes) {
        TimeOfDay::Day
    } else {
        TimeOfDay::Night
    }
}

/// Parse time string like "06:45 AM" to minutes since midnight.
fn parse_time_to_minutes(time_str: &str) -> Option<u32> {
    let parts: Vec<&str> = time_str.split_whitespace().collect();
    if parts.len() != 2 {
        return None;
    }

    let time_parts: Vec<&str> = parts[0].split(':').collect();
    if time_parts.len() != 2 {
        return None;
    }

    let hours: u32 = time_parts[0].parse().ok()?;
    let minutes: u32 = time_parts[1].parse().ok()?;
    // This is network input: reject what is not a 12-hour clock time rather than
    // return minutes past the end of the day.
    if hours > 12 || minutes >= 60 {
        return None;
    }
    let is_pm = parts[1].eq_ignore_ascii_case("PM");

    Some((hours % 12 + if is_pm { 12 } else { 0 }) * 60 + minutes)
}

/// Percent-encode a location for the wttr.in URL path (spaces become `+`), so
/// non-ASCII names such as "서울" and characters like `?`, `#` and `/` survive.
fn url_encode(s: &str) -> String {
    let mut encoded = String::with_capacity(s.len());
    for byte in s.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// Map wttr.in weather code to our simplified condition.
/// See: <https://www.worldweatheronline.com/developer/api/docs/weather-icons.aspx>
fn parse_weather_code(code: &str) -> WeatherCondition {
    match code {
        // Clear/Sunny
        "113" => WeatherCondition::Clear,

        // Partly cloudy
        "116" => WeatherCondition::PartlyCloudy,

        // Cloudy/Overcast
        "119" | "122" => WeatherCondition::Cloudy,

        // Fog/Mist
        "143" | "248" | "260" => WeatherCondition::Fog,

        // Light rain/drizzle
        "176" | "263" | "266" | "293" | "296" | "353" => WeatherCondition::Rain,

        // Heavy rain
        "299" | "302" | "305" | "308" | "356" | "359" => WeatherCondition::HeavyRain,

        // Thunderstorm
        "200" | "386" | "389" | "392" | "395" => WeatherCondition::Thunderstorm,

        // Snow (various types)
        "179" | "182" | "185" | "227" | "230" | "281" | "284" | "311" | "314" | "317" | "320"
        | "323" | "326" | "329" | "332" | "335" | "338" | "350" | "362" | "365" | "368" | "371"
        | "374" | "377" => WeatherCondition::Snow,

        // Default to cloudy for unknown codes
        _ => WeatherCondition::Cloudy,
    }
}

/// Map weather data at the given time of day to the appropriate background style.
fn map_weather_to_background(weather: &WeatherData, time_of_day: TimeOfDay) -> BackgroundStyle {
    // Twilight for clear or partly cloudy conditions during dawn/dusk
    if time_of_day == TimeOfDay::Dawn
        && matches!(
            weather.condition,
            WeatherCondition::Clear | WeatherCondition::PartlyCloudy
        )
    {
        return BackgroundStyle::TwilightDawn;
    }
    if time_of_day == TimeOfDay::Dusk
        && matches!(
            weather.condition,
            WeatherCondition::Clear | WeatherCondition::PartlyCloudy
        )
    {
        return BackgroundStyle::TwilightDusk;
    }

    // Special case: Aurora for clear nights at high latitudes (> 55°)
    if time_of_day == TimeOfDay::Night
        && weather.condition == WeatherCondition::Clear
        && weather.latitude.abs() > 55.0
    {
        return BackgroundStyle::Aurora;
    }

    // Night + Clear = Starfield
    if time_of_day == TimeOfDay::Night && weather.condition == WeatherCondition::Clear {
        return BackgroundStyle::Starfield;
    }

    // Very cold conditions get Frost (below -10°C)
    if weather.temp_c < -10 {
        return BackgroundStyle::Frost;
    }

    // Map by condition
    match weather.condition {
        WeatherCondition::Clear => BackgroundStyle::Sunny,
        WeatherCondition::PartlyCloudy => BackgroundStyle::Cloudy,
        WeatherCondition::Cloudy => BackgroundStyle::Cloudy,
        WeatherCondition::Rain => BackgroundStyle::Rainy,
        WeatherCondition::HeavyRain => BackgroundStyle::Stormy,
        WeatherCondition::Thunderstorm => BackgroundStyle::Stormy,
        WeatherCondition::Snow => BackgroundStyle::Snowfall,
        WeatherCondition::Fog => BackgroundStyle::Foggy,
        WeatherCondition::Windy => BackgroundStyle::Windy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_weather_code() {
        assert_eq!(parse_weather_code("113"), WeatherCondition::Clear);
        assert_eq!(parse_weather_code("116"), WeatherCondition::PartlyCloudy);
        assert_eq!(parse_weather_code("200"), WeatherCondition::Thunderstorm);
        assert_eq!(parse_weather_code("227"), WeatherCondition::Snow);
        assert_eq!(parse_weather_code("999"), WeatherCondition::Cloudy); // Unknown
    }

    #[test]
    fn test_map_weather_to_background() {
        let sunny_day = WeatherData {
            condition: WeatherCondition::Clear,

            temp_c: 25,
            latitude: 40.0,
            ..Default::default()
        };
        assert_eq!(
            map_weather_to_background(&sunny_day, TimeOfDay::Day),
            BackgroundStyle::Sunny
        );

        let clear_night = WeatherData {
            condition: WeatherCondition::Clear,

            temp_c: 15,
            latitude: 40.0,
            ..Default::default()
        };
        assert_eq!(
            map_weather_to_background(&clear_night, TimeOfDay::Night),
            BackgroundStyle::Starfield
        );

        let aurora_night = WeatherData {
            condition: WeatherCondition::Clear,

            temp_c: -5,
            latitude: 65.0, // High latitude
            ..Default::default()
        };
        assert_eq!(
            map_weather_to_background(&aurora_night, TimeOfDay::Night),
            BackgroundStyle::Aurora
        );

        let very_cold = WeatherData {
            condition: WeatherCondition::Clear,

            temp_c: -15, // Below -10°C
            latitude: 40.0,
            ..Default::default()
        };
        assert_eq!(
            map_weather_to_background(&very_cold, TimeOfDay::Day),
            BackgroundStyle::Frost
        );

        // Twilight tests
        let dawn = WeatherData {
            condition: WeatherCondition::Clear,

            temp_c: 15,
            latitude: 40.0,
            ..Default::default()
        };
        assert_eq!(
            map_weather_to_background(&dawn, TimeOfDay::Dawn),
            BackgroundStyle::TwilightDawn
        );

        let dusk = WeatherData {
            condition: WeatherCondition::PartlyCloudy,

            temp_c: 20,
            latitude: 40.0,
            ..Default::default()
        };
        assert_eq!(
            map_weather_to_background(&dusk, TimeOfDay::Dusk),
            BackgroundStyle::TwilightDusk
        );
    }

    /// wttr.in's "hh:mm AM" form of `minutes` past midnight.
    fn clock_string(minutes: u32) -> String {
        let (hour, minute) = (minutes / 60, minutes % 60);
        let meridiem = if hour < 12 { "AM" } else { "PM" };
        format!("{:02}:{minute:02} {meridiem}", (hour + 11) % 12 + 1)
    }

    /// Regression property for the time of day frozen at fetch time: for every
    /// sunrise and sunset on a quarter-hour grid and every minute of the day, the
    /// classification is dawn for the 30 minutes before sunrise, dusk for the 30
    /// after sunset, day between them and night otherwise.
    #[test]
    fn every_minute_of_the_day_is_classified_against_sunrise_and_sunset() {
        for sunrise in (0..12 * 60).step_by(15) {
            for sunset in (12 * 60..24 * 60).step_by(15) {
                for minutes in 0..24 * 60 {
                    let expected = if minutes + 30 >= sunrise && minutes < sunrise {
                        TimeOfDay::Dawn
                    } else if minutes >= sunset && minutes < sunset + 30 {
                        TimeOfDay::Dusk
                    } else if minutes >= sunrise && minutes < sunset {
                        TimeOfDay::Day
                    } else {
                        TimeOfDay::Night
                    };
                    assert_eq!(time_of_day(minutes, sunrise, sunset), expected);
                }
            }
        }
    }

    /// The same property end to end, from the strings wttr.in sends: under a clear
    /// sky the background is the dawn twilight for exactly the 30 minutes before
    /// sunrise and the dusk twilight for exactly the 30 after sunset, so neither
    /// can be missed between two fetches.
    #[test]
    fn background_follows_the_clock_between_fetches() {
        for sunrise in (30..12 * 60).step_by(45) {
            for sunset in (12 * 60..=23 * 60 + 30).step_by(45) {
                let weather = WeatherData {
                    sunrise: Some(clock_string(sunrise)),
                    sunset: Some(clock_string(sunset)),
                    latitude: 40.0,
                    ..Default::default()
                };
                let minutes_showing = |style| {
                    (0..24 * 60)
                        .filter(|&minutes| weather.background_at(minutes) == style)
                        .collect::<Vec<_>>()
                };
                let dawn = minutes_showing(BackgroundStyle::TwilightDawn);
                let dusk = minutes_showing(BackgroundStyle::TwilightDusk);
                assert!(dawn.iter().copied().eq(sunrise - 30..sunrise), "{sunrise}");
                assert!(dusk.iter().copied().eq(sunset..sunset + 30), "{sunset}");
                assert_eq!(weather.background_at(sunrise), BackgroundStyle::Sunny);
                assert_eq!(weather.background_at(sunset - 1), BackgroundStyle::Sunny);
            }
        }
    }

    /// Regression property for a failed fetch discarding the weather: after any
    /// sequence of successes and failures, the weather shown is the last one that
    /// was fetched, and a failure is retried sooner than a success is refreshed.
    #[test]
    fn a_failed_fetch_keeps_the_last_weather_and_retries_sooner() {
        const { assert!(RETRY_INTERVAL.as_secs() < FETCH_INTERVAL.as_secs()) };
        for pattern in 0..1u32 << 7 {
            let monitor = WeatherMonitor::new(String::new());
            let mut last_fetched = None;
            for step in 0..7 {
                let ok = pattern >> step & 1 == 1;
                let result = if ok {
                    last_fetched = Some(step);
                    Ok(WeatherData {
                        temp_c: step,
                        ..Default::default()
                    })
                } else {
                    Err("offline".to_string())
                };
                let wait = record_fetch(&monitor.weather, result);
                assert_eq!(wait, if ok { FETCH_INTERVAL } else { RETRY_INTERVAL });
                let shown = monitor.weather.read().unwrap().as_ref().map(|w| w.temp_c);
                assert_eq!(shown, last_fetched, "pattern {pattern:07b} step {step}");
            }
        }
    }

    #[test]
    fn parses_condition_wind_latitude_and_astronomy() {
        let response = WttrResponse {
            current_condition: vec![CurrentCondition {
                weather_code: "113".into(),
                temp_c: "-3".into(),
                windspeed_kmph: "60".into(),
            }],
            nearest_area: Some(vec![NearestArea {
                latitude: "64.1".into(),
            }]),
            weather: Some(vec![DailyWeather {
                astronomy: vec![Astronomy {
                    sunrise: "10:20 AM".into(),
                    sunset: "04:05 PM".into(),
                }],
            }]),
        };

        let weather = parse_weather_response(response).unwrap();

        assert_eq!(weather.condition, WeatherCondition::Windy);
        assert_eq!(weather.temp_c, -3);
        assert_eq!(weather.latitude, 64.1);
        assert_eq!(weather.sunrise.as_deref(), Some("10:20 AM"));
        assert_eq!(weather.sunset.as_deref(), Some("04:05 PM"));
    }

    /// Every minute of the day survives a round trip through wttr.in's format, and
    /// anything else, including out-of-range and overflowing numbers from the
    /// network, is rejected rather than turned into a time past midnight.
    #[test]
    fn parse_time_to_minutes_accepts_exactly_the_minutes_of_a_day() {
        for minutes in 0..24 * 60 {
            assert_eq!(parse_time_to_minutes(&clock_string(minutes)), Some(minutes));
        }
        assert_eq!(parse_time_to_minutes("6:05 pm"), Some(18 * 60 + 5));

        let numbers = [
            "0",
            "1",
            "12",
            "13",
            "59",
            "60",
            "99",
            "4294967295",
            "99999999999",
            "-1",
        ];
        for hour in numbers {
            for minute in numbers {
                for meridiem in ["AM", "PM", "am", ""] {
                    let parsed = parse_time_to_minutes(&format!("{hour}:{minute} {meridiem}"));
                    assert!(
                        parsed.is_none_or(|minutes| minutes < 24 * 60),
                        "{hour}:{minute}"
                    );
                }
            }
        }
        for junk in ["", "noon", "06:45", "06:45:00 AM", ": AM", "06 45 AM"] {
            assert_eq!(parse_time_to_minutes(junk), None, "{junk:?}");
        }
    }

    /// Regression property for locations that broke the URL: every character,
    /// ASCII or not, is encoded to URL-safe characters and decodes back unchanged.
    #[test]
    fn url_encode_is_url_safe_and_reversible() {
        fn decode(encoded: &str) -> String {
            let mut bytes = Vec::new();
            let mut rest = encoded.as_bytes();
            while let [first, tail @ ..] = rest {
                rest = tail;
                match first {
                    b'+' => bytes.push(b' '),
                    b'%' => {
                        let hex = std::str::from_utf8(&rest[..2]).unwrap();
                        bytes.push(u8::from_str_radix(hex, 16).unwrap());
                        rest = &rest[2..];
                    }
                    other => bytes.push(*other),
                }
            }
            String::from_utf8(bytes).unwrap()
        }

        let every_char = (0..=0x2FFFF).filter_map(char::from_u32).map(String::from);
        let places = [
            "New York",
            "Seoul, Korea",
            "\u{c11c}\u{c6b8}",
            "a/b?c#d&e=f%20+g",
            "",
        ];
        for location in every_char.chain(places.map(String::from)) {
            let encoded = url_encode(&location);
            assert!(
                encoded
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~+%".contains(&b)),
                "{location:?} -> {encoded}"
            );
            assert_eq!(decode(&encoded), location);
        }
        assert_eq!(url_encode("Seoul, Korea"), "Seoul%2C+Korea");
    }

    #[test]
    fn test_weather_monitor_creation() {
        let monitor = WeatherMonitor::new("Seoul".to_string());
        assert_eq!(monitor.get_background(), BackgroundStyle::Starfield);
    }
}
