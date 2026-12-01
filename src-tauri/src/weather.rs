use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct WeatherConfig {
    /// 用户手填的城市/区/县名；留空表示自动定位
    pub city: String,
    /// 上次成功解析的坐标缓存，避免每次都做城市解析 / IP 定位
    pub lat: f64,
    pub lon: f64,
    pub loc_name: String,
    /// 坐标缓存对应的查询名（city 变了才重新解析）
    pub geocoded: String,
}

fn config_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("weather.json"))
}

fn load_config(app: &AppHandle) -> WeatherConfig {
    let Some(path) = config_path(app) else {
        return WeatherConfig::default();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => WeatherConfig::default(),
    }
}

fn save_config(app: &AppHandle, cfg: &WeatherConfig) {
    let Some(path) = config_path(app) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(cfg) {
        let _ = std::fs::write(&path, text);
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

/// 城市名解析坐标（Open-Meteo geocoding，支持城市/区/县名）
fn geocode(city: &str) -> Result<(f64, f64, String), String> {
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={city}&count=1&language=zh&format=json"
    );
    let resp = client()?.get(&url).send().map_err(|e| e.to_string())?;
    let value: Value = resp.json().map_err(|e| e.to_string())?;
    let item = value
        .pointer("/results/0")
        .ok_or_else(|| format!("未找到「{city}」，试试写全称（如：呈贡区）"))?;
    let lat = item["latitude"].as_f64().ok_or("解析纬度失败")?;
    let lon = item["longitude"].as_f64().ok_or("解析经度失败")?;
    let name = item["name"].as_str().unwrap_or(city).to_string();
    Ok((lat, lon, name))
}

/// IP 自动定位：ip-api（HTTP）优先，ipapi.co（HTTPS）兜底
fn ip_locate() -> Result<(f64, f64, String), String> {
    let c = client()?;
    if let Ok(resp) = c
        .get("http://ip-api.com/json/?fields=status,city,lat,lon&lang=zh-CN")
        .send()
    {
        if let Ok(v) = resp.json::<Value>() {
            if v["status"] == "success" {
                if let (Some(lat), Some(lon)) = (v["lat"].as_f64(), v["lon"].as_f64()) {
                    let name = v["city"].as_str().unwrap_or("自动定位").to_string();
                    return Ok((lat, lon, name));
                }
            }
        }
    }
    let resp = c
        .get("https://ipapi.co/json/")
        .send()
        .map_err(|e| format!("自动定位失败: {e}"))?;
    let v: Value = resp.json().map_err(|e| e.to_string())?;
    let lat = v["latitude"].as_f64().ok_or("自动定位解析失败")?;
    let lon = v["longitude"].as_f64().ok_or("自动定位解析失败")?;
    let name = v["city"].as_str().unwrap_or("自动定位").to_string();
    Ok((lat, lon, name))
}

#[tauri::command]
pub fn weather_get_city(app: AppHandle) -> String {
    load_config(&app).city
}

#[tauri::command]
pub fn weather_save_city(app: AppHandle, city: String) -> Result<(), String> {
    let mut cfg = load_config(&app);
    cfg.city = city.trim().to_string();
    // 查询名变化后旧坐标缓存作废
    if cfg.city != cfg.geocoded && !cfg.city.is_empty() {
        cfg.lat = 0.0;
        cfg.lon = 0.0;
    }
    if cfg.city.is_empty() {
        cfg.geocoded.clear();
        cfg.lat = 0.0;
        cfg.lon = 0.0;
    }
    save_config(&app, &cfg);
    Ok(())
}

/// 拉取当前天气（Open-Meteo，无需 API Key）。阻塞网络调用放线程池，避免卡主线程
#[tauri::command]
pub async fn weather_fetch(app: AppHandle) -> Result<WeatherNow, String> {
    tauri::async_runtime::spawn_blocking(move || weather_fetch_blocking(&app))
        .await
        .map_err(|e| format!("任务执行失败: {e}"))?
}

fn weather_fetch_blocking(app: &AppHandle) -> Result<WeatherNow, String> {
    let mut cfg = load_config(app);
    let (lat, lon, name) = if cfg.city.trim().is_empty() {
        // 自动定位：有坐标缓存直接用，没有就 IP 定位并缓存
        if cfg.lat != 0.0 || cfg.lon != 0.0 {
            (cfg.lat, cfg.lon, cfg.loc_name.clone())
        } else {
            let (lat, lon, name) = ip_locate()?;
            cfg.lat = lat;
            cfg.lon = lon;
            cfg.loc_name = name.clone();
            save_config(app, &cfg);
            (lat, lon, name)
        }
    } else {
        // 手动城市/区/县：查询名没变用缓存，变了重新解析
        if cfg.geocoded == cfg.city && cfg.lat != 0.0 {
            (cfg.lat, cfg.lon, cfg.loc_name.clone())
        } else {
            let (lat, lon, name) = geocode(cfg.city.trim())?;
            cfg.lat = lat;
            cfg.lon = lon;
            cfg.loc_name = name.clone();
            cfg.geocoded = cfg.city.clone();
            save_config(app, &cfg);
            (lat, lon, name)
        }
    };

    // 坐标解析失败一次不影响：再试一次（网络抖动）
    let fetch = |lat: f64, lon: f64| -> Result<WeatherNow, String> {
        let url = format!(
            "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
             &current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,weather_code,wind_speed_10m\
             &daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto"
        );
        let resp = client()?.get(&url).send().map_err(|e| e.to_string())?;
        let value: Value = resp.json().map_err(|e| e.to_string())?;
        let cur = &value["current"];
        Ok(WeatherNow {
            city: name.clone(),
            temp: cur["temperature_2m"].as_f64().unwrap_or(0.0),
            feels: cur["apparent_temperature"].as_f64().unwrap_or(0.0),
            humidity: cur["relative_humidity_2m"].as_f64().unwrap_or(0.0),
            wind: cur["wind_speed_10m"].as_f64().unwrap_or(0.0),
            code: cur["weather_code"].as_u64().unwrap_or(0) as u32,
            is_day: cur["is_day"].as_u64().unwrap_or(1) as u32,
            t_max: value.pointer("/daily/temperature_2m_max/0").and_then(|v| v.as_f64()).unwrap_or(0.0),
            t_min: value.pointer("/daily/temperature_2m_min/0").and_then(|v| v.as_f64()).unwrap_or(0.0),
        })
    };
    match fetch(lat, lon) {
        Ok(w) => Ok(w),
        Err(_) => fetch(lat, lon),
    }
}
