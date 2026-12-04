use serde::Serialize;
use serde_json::{json, Value};
use std::process::Command;

const GEOCODING: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";
const MET: &str = "https://api.met.no/weatherapi/locationforecast/2.0/complete";
const CURRENT: &str = "temperature_2m,relative_humidity_2m,apparent_temperature,is_day,precipitation,weather_code,surface_pressure,wind_speed_10m,wind_direction_10m,wind_gusts_10m";
const HOURLY: &str =
    "temperature_2m,weather_code,is_day,precipitation_probability,dew_point_2m,uv_index,visibility";
const DAILY: &str = "weather_code,temperature_2m_max,temperature_2m_min,sunrise,sunset,precipitation_probability_max";

fn fetch(endpoint: &str, params: &[(&str, &str)]) -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    let mut request = Command::new("/usr/bin/curl");
    #[cfg(windows)]
    let mut request = {
        use std::os::windows::process::CommandExt;

        let system_root = std::env::var_os("SystemRoot").ok_or("找不到 Windows 系统目录")?;
        let mut command =
            Command::new(std::path::PathBuf::from(system_root).join("System32/curl.exe"));
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        command
    };
    request.args([
        "-q",
        "--silent",
        "--show-error",
        "--fail",
        "--get",
        "--proto",
        "=https",
        "--connect-timeout",
        "4",
        "--max-time",
        "8",
        "--max-filesize",
        "262144",
    ]);
    for (key, value) in params {
        request
            .arg("--data-urlencode")
            .arg(format!("{key}={value}"));
    }
    let response = request
        .args(["--user-agent", "DeskPulse/0.3 (local.disklens.tauri)"])
        .arg(endpoint)
        .output()
        .map_err(|_| "无法启动天气请求")?;
    if !response.status.success() {
        return Err("天气服务暂不可用，请稍后重试".into());
    }
    serde_json::from_slice(&response.stdout).map_err(|_| "天气服务返回了无法读取的数据".into())
}

#[derive(Serialize)]
pub struct City {
    name: String,
    region: String,
    country: String,
    latitude: f64,
    longitude: f64,
    timezone: String,
}

#[tauri::command]
pub async fn search_weather_cities(query: String) -> Result<Vec<City>, String> {
    let name = query.trim().to_owned();
    if !(2..=80).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err("请输入 2–80 个字符的城市名称".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let response = fetch(
            GEOCODING,
            &[("name", &name), ("language", "zh"), ("count", "8")],
        )?;
        let cities = response["results"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|city| {
                Some(City {
                    name: city["name"].as_str()?.to_owned(),
                    region: city["admin1"].as_str().unwrap_or_default().to_owned(),
                    country: city["country"].as_str().unwrap_or_default().to_owned(),
                    latitude: city["latitude"].as_f64()?,
                    longitude: city["longitude"].as_f64()?,
                    timezone: city["timezone"].as_str().unwrap_or("UTC").to_owned(),
                })
            });
        Ok(cities.collect())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn weather_forecast(
    latitude: f64,
    longitude: f64,
    allow_fallback: bool,
) -> Result<Value, String> {
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return Err("城市坐标无效".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let latitude = format!("{latitude:.4}");
        let longitude = format!("{longitude:.4}");
        let primary = fetch(FORECAST, &[
            ("latitude", &latitude), ("longitude", &longitude),
            ("timezone", "auto"), ("forecast_days", "5"), ("current", CURRENT),
            ("hourly", HOURLY), ("daily", DAILY),
        ]).and_then(|response| {
            if response["current"]["time"].is_string() && response["hourly"]["time"].is_array()
                && response["daily"]["time"].is_array() {
                Ok(response)
            } else {
                Err("天气数据不完整".into())
            }
        });
        if primary.is_ok() || !allow_fallback { return primary; }
        let fallback = fetch(MET, &[("lat", &latitude), ("lon", &longitude)])?;
        if fallback["properties"]["timeseries"].as_array().is_some_and(|rows| !rows.is_empty()) {
            Ok(json!({ "provider": "MET Norway", "timeseries": fallback["properties"]["timeseries"] }))
        } else {
            Err("天气数据不完整".into())
        }
    }).await.map_err(|error| error.to_string())?
}
