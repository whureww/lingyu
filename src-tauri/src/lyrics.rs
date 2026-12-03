use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use base64::Engine;
use serde::Serialize;

static CACHE: LazyLock<Mutex<Vec<(String, String, u64, String)>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));
const CACHE_MAX: usize = 20;
/// 搜索接口：主用老接口，web 版做兜底
const SEARCH_APIS: [&str; 2] = [
    "https://music.163.com/api/search/get",
    "https://music.163.com/api/search/get/web",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricResult {
    pub lrc: String,
    pub duration_ms: u64,
    pub art_base64: String,
}

/// 清洗 SMTC 给的脏标题/歌手：去括号内容、去 feat、压空格
fn clean_text(s: &str) -> String {
    let mut t = s.to_string();
    let pairs = [('(', ')'), ('（', '）'), ('[', ']'), ('【', '】')];
    loop {
        let mut removed = false;
        for (open, close) in pairs {
            if let Some(start) = t.find(open) {
                if let Some(rel) = t[start..].find(close) {
                    let end = start + rel + close.len_utf8();
                    t.replace_range(start..end, "");
                    removed = true;
                    break;
                }
            }
        }
        if !removed {
            break;
        }
    }
    // 去 feat / Feat 之后的内容
    let lower = t.to_lowercase();
    if let Some(i) = lower.find("feat") {
        t = t[..i].to_string();
    }
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 多歌手场景只取第一位（"A/B"、"A、B"）
fn primary_artist(s: &str) -> String {
    s.split(['/', '、', '&', '，', ','])
        .next()
        .unwrap_or(s)
        .trim()
        .to_string()
}

fn try_search(
    client: &reqwest::blocking::Client,
    base: &str,
    query: &str,
) -> Result<Option<(u64, u64, String)>, String> {
    let resp = client
        .get(base)
        .query(&[
            ("s", query.to_string()),
            ("type", "1".to_string()),
            ("limit", "1".to_string()),
            ("offset", "0".to_string()),
        ])
        .send()
        .map_err(|e| format!("搜索请求失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("搜索接口返回 {status}"));
    }
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| format!("搜索响应解析失败: {}", &text.chars().take(80).collect::<String>()))?;
    let song = value.pointer("/result/songs/0");
    match song {
        Some(s) => {
            let id = s.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
            let dur = s.get("duration").and_then(|v| v.as_u64()).unwrap_or(0);
            let name = s
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            if id > 0 {
                Ok(Some((id, dur, name)))
            } else {
                Ok(None)
            }
        }
        None => Ok(None),
    }
}

/// 校验搜索到的歌曲名与请求曲名是否相符，防止视频标题误匹配出无关歌词
fn name_matches(song_name: &str, req_title: &str) -> bool {
    let s = clean_text(song_name).to_lowercase();
    let t = clean_text(req_title).to_lowercase();
    if s.is_empty() || t.is_empty() {
        return false;
    }
    s.contains(&t) || t.contains(&s)
}

fn fetch_lyric(
    client: &reqwest::blocking::Client,
    song_id: u64,
) -> Result<String, String> {
    let lyric_resp: serde_json::Value = client
        .get("https://music.163.com/api/song/lyric")
        .query(&[
            ("id", song_id.to_string()),
            ("lv", "1".to_string()),
            ("kv", "1".to_string()),
            ("tv", "-1".to_string()),
        ])
        .send()
        .map_err(|e| format!("歌词拉取失败: {e}"))?
        .json()
        .map_err(|e| e.to_string())?;
    lyric_resp
        .pointer("/lrc/lyric")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "该歌曲没有歌词".to_string())
}

fn fetch_cover(
    client: &reqwest::blocking::Client,
    song_id: u64,
) -> String {
    let Ok(detail) = client
        .get("https://music.163.com/api/song/detail")
        .query(&[("ids", format!("[{song_id}]"))])
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json::<serde_json::Value>())
    else {
        return String::new();
    };
    let Some(pic_url) = detail.pointer("/songs/0/album/picUrl").and_then(|v| v.as_str()) else {
        return String::new();
    };
    client
        .get(pic_url)
        .send()
        .ok()
        .and_then(|r| r.error_for_status().ok())
        .and_then(|r| r.bytes().ok())
        .map(|b| base64::engine::general_purpose::STANDARD.encode(&b))
        .unwrap_or_default()
}

/// 多级匹配：清洗后 [曲名+歌手] → [仅曲名]，接口 [主用] → [web 兜底]
fn resolve(
    client: &reqwest::blocking::Client,
    title: &str,
    artist: &str,
) -> Result<(String, u64, String), String> {
    let ct = clean_text(title);
    let ca = clean_text(&primary_artist(artist));
    let mut queries: Vec<String> = Vec::new();
    if !ct.is_empty() && !ca.is_empty() {
        queries.push(format!("{ct} {ca}"));
    }
    if !ct.is_empty() {
        queries.push(ct.clone());
    }
    if queries.is_empty() {
        return Err("曲目名称为空".into());
    }

    let mut last_err = String::from("未匹配到歌曲");
    for q in &queries {
        for base in SEARCH_APIS {
            let song = match try_search(client, base, q) {
                Ok(Some(pair)) => pair,
                Ok(None) => {
                    last_err = format!("未搜索到「{q}」");
                    continue;
                }
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };
            let (song_id, dur_from_search, song_name) = song;
            if !name_matches(&song_name, title) {
                last_err = format!("搜索结果「{song_name}」与曲名不符");
                continue;
            }
            let lrc = fetch_lyric(client, song_id)?;
            let art = fetch_cover(client, song_id);
            return Ok((lrc, dur_from_search, art));
        }
    }
    Err(last_err)
}

/// 副媒体封面兜底：查缓存/搜索返回专辑封面 base64（不拉歌词，SMTC 缩略图缺失时用）
pub fn cover_fetch(title: &str, artist: &str) -> String {
    if title.trim().is_empty() {
        return String::new();
    }
    let key = format!("{title}|{artist}");
    if let Some(hit) = CACHE.lock().unwrap().iter().find(|entry| entry.0 == key) {
        return hit.3.clone();
    }

    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(_) => return String::new(),
    };
    let ct = clean_text(title);
    let ca = clean_text(&primary_artist(artist));
    let mut queries: Vec<String> = Vec::new();
    if !ct.is_empty() && !ca.is_empty() {
        queries.push(format!("{ct} {ca}"));
    }
    if !ct.is_empty() {
        queries.push(ct.clone());
    }
    for q in &queries {
        for base in SEARCH_APIS {
            let Ok(Some((song_id, _, _))) = try_search(&client, base, q) else {
                continue;
            };
            let art = fetch_cover(&client, song_id);
            if !art.is_empty() {
                return art;
            }
        }
    }
    String::new()
}

/// 匹配 LRC 歌词 + 歌曲时长 + 专辑封面，带内存缓存
#[tauri::command]
pub fn lyrics_fetch(title: String, artist: String) -> Result<LyricResult, String> {
    if title.trim().is_empty() {
        return Err("无曲目信息".into());
    }
    let key = format!("{title}|{artist}");
    if let Some(hit) = CACHE.lock().unwrap().iter().find(|entry| entry.0 == key) {
        return Ok(LyricResult {
            lrc: hit.1.clone(),
            duration_ms: hit.2,
            art_base64: hit.3.clone(),
        });
    }

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;

    let (lrc, duration_ms, art_base64) = resolve(&client, &title, &artist)?;

    let mut cache = CACHE.lock().unwrap();
    cache.insert(0, (key, lrc.clone(), duration_ms, art_base64.clone()));
    cache.truncate(CACHE_MAX);
    Ok(LyricResult {
        lrc,
        duration_ms,
        art_base64,
    })
}
