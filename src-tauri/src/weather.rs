use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager};

/// 启动定位预热是否已完成（成功或确定失败），weather_fetch 据此决定快慢路径
static LOC_WARMED: AtomicBool = AtomicBool::new(false);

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
    /// 未来 6 小时最大降水概率（%）：>50 时团子提醒带伞。备用源给 0（不判断）
    pub rain_6h: u32,
    /// 未来 6 小时相对当前的最大降温幅度（℃）：≥6 时提醒加衣。备用源给 0
    pub drop_6h: f64,
}

fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())
}

/// 城市名解析坐标：Open-Meteo 优先（大城市快），查不到（多数区县不在其库里）落 Photon/OSM
fn geocode(city: &str) -> Result<(f64, f64, String), String> {
    geocode_open_meteo(city).or_else(|_| geocode_photon(city))
        .map_err(|_| format!("未找到「{city}」，试试写全称（如：昆明市嵩明县）"))
}

fn geocode_open_meteo(city: &str) -> Result<(f64, f64, String), String> {
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={city}&count=1&language=zh&format=json"
    );
    let resp = client()?.get(&url).send().map_err(|e| e.to_string())?;
    let value: Value = resp.json().map_err(|e| e.to_string())?;
    let item = value.pointer("/results/0").ok_or("not found")?;
    let lat = item["latitude"].as_f64().ok_or("解析纬度失败")?;
    let lon = item["longitude"].as_f64().ok_or("解析经度失败")?;
    let name = item["name"].as_str().unwrap_or(city).to_string();
    Ok((lat, lon, name))
}

/// Photon（OSM）兜底：支持中文区县/乡镇等小地名，免 Key
fn geocode_photon(city: &str) -> Result<(f64, f64, String), String> {
    let url = format!("https://photon.komoot.io/api/?q={city}&limit=1");
    let resp = client()?.get(&url).send().map_err(|e| e.to_string())?;
    let value: Value = resp.json().map_err(|e| e.to_string())?;
    let feature = value.pointer("/features/0").ok_or("not found")?;
    let coords = feature
        .pointer("/geometry/coordinates")
        .and_then(|c| c.as_array())
        .ok_or("解析坐标失败")?;
    let lon = coords.first().and_then(|v| v.as_f64()).ok_or("解析经度失败")?;
    let lat = coords.get(1).and_then(|v| v.as_f64()).ok_or("解析纬度失败")?;
    let name = feature
        .pointer("/properties/name")
        .and_then(|n| n.as_str())
        .unwrap_or(city)
        .to_string();
    Ok((lat, lon, name))
}

/// 坐标 → 中文地名（BigDataCloud 免 Key 客户端接口，Photon 兜底）
fn reverse_name(lat: f64, lon: f64) -> Option<String> {
    let c = client().ok()?;
    let url = format!(
        "https://api.bigdatacloud.net/data/reverse-geocode-client?latitude={lat}&longitude={lon}&localityLanguage=zh"
    );
    if let Ok(resp) = c.get(&url).send() {
        if let Ok(v) = resp.json::<Value>() {
            let pick = |k: &str| {
                v[k].as_str()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            };
            if let Some(name) = pick("locality")
                .or_else(|| pick("city"))
                .or_else(|| pick("principalSubdivision"))
            {
                return Some(name);
            }
        }
    }
    let url = format!("https://photon.komoot.io/reverse?lon={lon}&lat={lat}");
    let v: Value = c.get(&url).send().ok()?.json().ok()?;
    v.pointer("/features/0/properties/name")
        .and_then(|n| n.as_str())
        .map(|s| s.to_string())
}

/// 单次系统定位尝试（独立 STA 线程）：先请求权限预热定位栈，再取位置
fn win_locate_once() -> Result<(f64, f64), String> {
    use windows::Devices::Geolocation::{Geolocator, PositionAccuracy};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // 0x80010106 = 已按其他线程模型初始化，直接复用即可
        if hr.is_err() && hr != windows::core::HRESULT(0x80010106u32 as i32) {
            return Err(format!("COM 初始化失败: {hr:?}"));
        }
    }
    let locator = Geolocator::new().map_err(|e| format!("定位服务不可用: {e}"))?;
    let _ = locator.SetDesiredAccuracy(PositionAccuracy::High);
    // 先请求权限（类级静态方法）：桌面应用无独立授权弹窗，但首次调用可预热定位栈
    if let Ok(op) = Geolocator::RequestAccessAsync() {
        let _ = op.join();
    }
    let op = locator
        .GetGeopositionAsync()
        .map_err(|e| format!("定位请求被拒绝（检查系统「定位服务」是否开启）: {e}"))?;
    let pos = op.join().map_err(|e| format!("系统定位失败: {e}"))?;
    let coord = pos.Coordinate().map_err(|e| format!("定位结果异常: {e}"))?;
    Ok((
        coord.Latitude().map_err(|e| e.to_string())?,
        coord.Longitude().map_err(|e| e.to_string())?,
    ))
}

/// Windows 系统定位（GPS/Wi-Fi/基站，精度远高于 IP 估算）。
/// 首个定位点往往需要数十秒获取，失败自动重试一次，再失败才交给 IP 兜底
fn win_locate() -> Result<(f64, f64, String), String> {
    let mut last_err = String::new();
    for _ in 0..2 {
        let (tx, rx) = std::sync::mpsc::channel::<Result<(f64, f64), String>>();
        std::thread::spawn(move || {
            let _ = tx.send(win_locate_once());
        });
        match rx.recv_timeout(std::time::Duration::from_secs(15)) {
            Ok(Ok((lat, lon))) => {
                let name = reverse_name(lat, lon).unwrap_or_else(|| "当前位置".to_string());
                return Ok((lat, lon, name));
            }
            Ok(Err(e)) => last_err = e,
            Err(_) => last_err = "系统定位超时".to_string(),
        }
    }
    Err(last_err)
}

/// 启动时后台预热定位：提前请求权限并获取首个定位点写入缓存，
/// 让「启动即显示精确定位的天气」成为可能。重试 3 次提高成功率。
pub fn start_location_warmup(app: AppHandle) {
    std::thread::spawn(move || {
        let cfg0 = load_config(&app);
        // 手动城市模式或已有坐标缓存：无需预热
        if !cfg0.city.trim().is_empty() || cfg0.lat != 0.0 || cfg0.lon != 0.0 {
            LOC_WARMED.store(true, Ordering::Relaxed);
            return;
        }
        let mut located: Option<(f64, f64)> = None;
        for attempt in 0..3 {
            if let Ok((lat, lon)) = win_locate_once() {
                located = Some((lat, lon));
                break;
            }
            // 定位栈冷启动慢，失败后间隔重试
            std::thread::sleep(std::time::Duration::from_secs(2 * (attempt + 1)));
        }
        LOC_WARMED.store(true, Ordering::Relaxed);
        if let Some((lat, lon)) = located {
            let mut cfg = load_config(&app);
            if cfg.city.trim().is_empty() {
                cfg.lat = lat;
                cfg.lon = lon;
                cfg.loc_name = reverse_name(lat, lon).unwrap_or_else(|| "当前位置".to_string());
                save_config(&app, &cfg);
                let _ = app.emit("location-warmed", ());
            }
        }
    });
}

/// IP 自动定位：ip-api（HTTP）优先，ipapi.co（HTTPS）兜底，仅作系统定位失败后的降级方案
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
        // 自动定位：有坐标缓存直接用
        if cfg.lat != 0.0 || cfg.lon != 0.0 {
            (cfg.lat, cfg.lon, cfg.loc_name.clone())
        } else if !LOC_WARMED.load(Ordering::Relaxed) {
            // 启动预热还在进行：先用 IP 秒出天气（不写缓存），
            // 预热拿到精确定位后会发 location-warmed 事件触发刷新
            ip_locate()?
        } else {
            // 预热已结束但没拿到坐标：用户主动刷新时再试系统定位，失败退回 IP
            let (lat, lon, name) = win_locate().or_else(|_| ip_locate())?;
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

    // Open-Meteo 主源：重试一次抗抖动；两次都失败（如被网络环境间歇性阻断）
    // 落到 wttr.in 备用源，保证启动总能拿到天气
    fetch_open_meteo(lat, lon, &name)
        .or_else(|_| fetch_open_meteo(lat, lon, &name))
        .or_else(|_| fetch_wttr(lat, lon, &name))
}

/// Open-Meteo 当前天气 + 未来 6 小时降雨/降温摘要
fn fetch_open_meteo(lat: f64, lon: f64, name: &str) -> Result<WeatherNow, String> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,weather_code,wind_speed_10m\
         &hourly=precipitation_probability,temperature_2m\
         &daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto"
    );
    let resp = client()?.get(&url).send().map_err(|e| e.to_string())?;
    let value: Value = resp.json().map_err(|e| e.to_string())?;
    let cur = &value["current"];

    // 未来 6 小时（含当前小时）降水概率峰值与最大降温幅度
    let mut rain_6h: u32 = 0;
    let mut drop_6h: f64 = 0.0;
    let now_temp = cur["temperature_2m"].as_f64().unwrap_or(0.0);
    if let Some(arr) = value.pointer("/hourly/precipitation_probability").and_then(|v| v.as_array()) {
        rain_6h = arr
            .iter()
            .take(6)
            .filter_map(|v| v.as_u64())
            .max()
            .unwrap_or(0) as u32;
    }
    if let Some(arr) = value.pointer("/hourly/temperature_2m").and_then(|v| v.as_array()) {
        let min6 = arr
            .iter()
            .take(6)
            .filter_map(|v| v.as_f64())
            .fold(f64::INFINITY, f64::min);
        if min6.is_finite() && min6 < now_temp {
            drop_6h = now_temp - min6;
        }
    }

    Ok(WeatherNow {
        city: name.to_string(),
        temp: cur["temperature_2m"].as_f64().unwrap_or(0.0),
        feels: cur["apparent_temperature"].as_f64().unwrap_or(0.0),
        humidity: cur["relative_humidity_2m"].as_f64().unwrap_or(0.0),
        wind: cur["wind_speed_10m"].as_f64().unwrap_or(0.0),
        code: cur["weather_code"].as_u64().unwrap_or(0) as u32,
        is_day: cur["is_day"].as_u64().unwrap_or(1) as u32,
        t_max: value.pointer("/daily/temperature_2m_max/0").and_then(|v| v.as_f64()).unwrap_or(0.0),
        t_min: value.pointer("/daily/temperature_2m_min/0").and_then(|v| v.as_f64()).unwrap_or(0.0),
        rain_6h,
        drop_6h: (drop_6h * 10.0).round() / 10.0,
    })
}

/// wttr.in 备用源（format=j1 数值字段是字符串）。weatherCode 是 Met Office 码，需转 WMO
fn fetch_wttr(lat: f64, lon: f64, name: &str) -> Result<WeatherNow, String> {
    let url = format!("https://wttr.in/{lat:.4},{lon:.4}?format=j1");
    let resp = client()?.get(&url).send().map_err(|e| e.to_string())?;
    let value: Value = resp.json().map_err(|e| e.to_string())?;
    let cur = value
        .pointer("/current_condition/0")
        .ok_or("wttr 响应缺少当前数据")?;
    let day = value.pointer("/weather/0").cloned().unwrap_or(Value::Null);
    let num = |v: &Value, key: &str| v[key].as_str().and_then(|s| s.parse::<f64>().ok());
    Ok(WeatherNow {
        city: name.to_string(),
        temp: num(cur, "temp_C").unwrap_or(0.0),
        feels: num(cur, "FeelsLikeC").unwrap_or(0.0),
        humidity: num(cur, "humidity").unwrap_or(0.0),
        wind: num(cur, "windspeedKmph").unwrap_or(0.0),
        code: cur["weatherCode"]
            .as_str()
            .and_then(|s| s.parse::<u32>().ok())
            .map(wttr_to_wmo)
            .unwrap_or(3),
        is_day: wttr_is_day(&day),
        t_max: num(&day, "maxtempC").unwrap_or(0.0),
        t_min: num(&day, "mintempC").unwrap_or(0.0),
        rain_6h: 0,
        drop_6h: 0.0,
    })
}

/// wttr.in（Met Office）天气码 → WMO 码
fn wttr_to_wmo(c: u32) -> u32 {
    match c {
        113 => 0,   // 晴
        116 => 2,   // 少云
        119 | 122 => 3, // 阴
        143 | 248 => 45, // 雾
        260 => 48,  // 冻雾
        263 | 266 => 51, // 毛毛雨
        281 | 284 => 56, // 冻毛毛雨
        176 | 293 | 296 => 61, // 小雨
        299 | 302 => 63, // 中雨
        305 | 308 => 65, // 大雨
        311 => 66,  // 冻雨
        314 => 67,
        179 | 323 | 326 | 329 | 332 | 368 => 71, // 小雪
        182 | 317 | 320 | 362 | 365 => 68, // 雨夹雪
        227 | 230 | 335 | 338 | 371 => 75, // 大雪
        350 | 374 | 377 => 77, // 冰粒
        353 => 80,  // 阵雨
        356 => 81,
        359 => 82,
        368 => 85,  // 阵雪
        386 => 95,  // 雷阵雨
        389 => 95,
        392 | 395 => 96, // 雷伴雪
        _ => 3,
    }
}

/// wttr.in 无 is_day 字段：用日出/日落时间与当前本地时间比较判断昼夜
fn wttr_is_day(day: &Value) -> u32 {
    let parse_hm = |s: &str| -> Option<(u32, u32)> {
        let s = s.trim();
        let (hm, pm) = if let Some(rest) = s.strip_suffix(" PM") {
            (rest, true)
        } else if let Some(rest) = s.strip_suffix(" AM") {
            (rest, false)
        } else {
            (s, false)
        };
        let mut it = hm.trim().split(':');
        let h: u32 = it.next()?.parse().ok()?;
        let m: u32 = it.next()?.parse().ok()?;
        let h = if pm && h < 12 { h + 12 } else { h };
        Some((h, m))
    };
    let astro = &day["astronomy"][0];
    let (Some(rise), Some(set)) = (
        astro["sunrise"].as_str().and_then(parse_hm),
        astro["sunset"].as_str().and_then(parse_hm),
    ) else {
        return 1;
    };
    use chrono::Timelike;
    let now = chrono::Local::now();
    let now_m = now.hour() * 60 + now.minute();
    let rise_m = rise.0 * 60 + rise.1;
    let set_m = set.0 * 60 + set.1;
    (now_m >= rise_m && now_m < set_m) as u32
}
