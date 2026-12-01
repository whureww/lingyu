use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct WeatherConfig {
    pub city: String,
}

fn with_defaults(mut cfg: WeatherConfig) -> WeatherConfig {
    if cfg.city.trim().is_empty() {
        cfg.city = "昆明".into();
    }
    cfg
}

fn config_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("weather.json"))
}

fn load_config(app: &AppHandle) -> WeatherConfig {
    let Some(path) = config_path(app) else {
        return with_defaults(WeatherConfig::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => with_defaults(serde_json::from_str(&text).unwrap_or_default()),
        Err(_) => with_defaults(WeatherConfig::default()),
    }
}

#[derive(Serialize)]
pub struct WeatherNow {
    pub city: String,
    pub temp: f64,
    pub feels: f64,
    pub humidity: f64,
    pub wind: f64,
    pub code: u32,
    pub is_day: u32,
    pub t_max: f64,
    pub t_min: f64,
}

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())
}

fn geocode(city: &str) -> Result<(f64, f64, String), String> {
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={city}&count=1&language=zh&format=json"
    );
    let resp = client()?.get(&url).send().map_err(|e| e.to_string())?;
    let value: serde_json::Value = resp.json().map_err(|e| e.to_string())?;
    let item = value
        .pointer("/results/0")
        .ok_or_else(|| format!("未找到城市「{city}」"))?;
    let lat = item["latitude"].as_f64().ok_or("解析纬度失败")?;
    let lon = item["longitude"].as_f64().ok_or("解析经度失败")?;
    let name = item["name"].as_str().unwrap_or(city).to_string();
    Ok((lat, lon, name))
}

#[tauri::command]
pub fn weather_get_city(app: AppHandle) -> String {
    load_config(&app).city
}

#[tauri::command]
pub fn weather_save_city(app: AppHandle, city: String) -> Result<(), String> {
    let Some(path) = config_path(&app) else {
        return Err("无法定位配置目录".into());
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text = serde_json::to_string(&with_defaults(WeatherConfig { city }))
        .map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

/// 拉取当前天气（Open-Meteo，无需 API Key）。阻塞网络调用放线程池，避免卡主线程
#[tauri::command]
pub async fn weather_fetch(app: AppHandle) -> Result<WeatherNow, String> {
    tauri::async_runtime::spawn_blocking(move || weather_fetch_blocking(&app))
        .await
        .map_err(|e| format!("任务执行失败: {e}"))?
}

fn weather_fetch_blocking(app: &AppHandle) -> Result<WeatherNow, String> {
    let cfg = load_config(app);
    let (lat, lon, name) = geocode(cfg.city.trim())?;
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,weather_code,wind_speed_10m\
         &daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto"
    );
    let resp = client()?.get(&url).send().map_err(|e| e.to_string())?;
    let value: serde_json::Value = resp.json().map_err(|e| e.to_string())?;
    let cur = &value["current"];
    Ok(WeatherNow {
        city: name,
        temp: cur["temperature_2m"].as_f64().unwrap_or(0.0),
        feels: cur["apparent_temperature"].as_f64().unwrap_or(0.0),
        humidity: cur["relative_humidity_2m"].as_f64().unwrap_or(0.0),
        wind: cur["wind_speed_10m"].as_f64().unwrap_or(0.0),
        code: cur["weather_code"].as_u64().unwrap_or(0) as u32,
        is_day: cur["is_day"].as_u64().unwrap_or(1) as u32,
        t_max: value.pointer("/daily/temperature_2m_max/0").and_then(|v| v.as_f64()).unwrap_or(0.0),
        t_min: value.pointer("/daily/temperature_2m_min/0").and_then(|v| v.as_f64()).unwrap_or(0.0),
    })
}
