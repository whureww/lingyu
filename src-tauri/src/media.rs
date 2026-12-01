use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};


use base64::Engine;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionMediaProperties,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub has_art: bool,
    /// 封面 PNG 的 base64，仅在封面更新后的那次事件中携带
    pub art_base64: String,
}

static ART_VER: AtomicU64 = AtomicU64::new(1);
static HAS_ART: AtomicBool = AtomicBool::new(false);
static LAST_TRACK_KEY: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));
/// 最近一次封面 base64（内存保留，事件只在变化时携带）
static LAST_ART_B64: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));
/// 上次已推送事件时携带的封面版本
static LAST_EMIT_ART_VER: AtomicU64 = AtomicU64::new(0);
/// 进度粘性：时长/位置丢失时沿用旧值推算
static LAST_DURATION_MS: AtomicU64 = AtomicU64::new(0);
static LAST_POS_STATE: LazyLock<Mutex<(u64, Instant)>> =
    LazyLock::new(|| Mutex::new((0, Instant::now() - Duration::from_secs(10))));
static LAST_EMIT_KEY: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));
/// 会话消失防抖：连续 N 次采到空会话才真正清空界面（SMTC 会话经常间歇性抖动）
static EMPTY_STREAK: AtomicU64 = AtomicU64::new(0);

const POLL_INTERVAL_MS: u64 = 1000;

fn empty_info() -> MediaInfo {
    MediaInfo {
        title: String::new(),
        artist: String::new(),
        app: String::new(),
        playing: false,
        position_ms: 0,
        duration_ms: 0,
        has_art: false,
        art_base64: String::new(),
    }
}

/// 选一个"最佳"会话：优先正在播放的，其次第一个
fn best_session(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let sessions = manager.GetSessions().ok()?;
    let size = sessions.Size().ok()?;
    let mut first: Option<GlobalSystemMediaTransportControlsSession> = None;
    for i in 0..size {
        let Ok(s) = sessions.GetAt(i) else {
            continue;
        };
        let playing = s
            .GetPlaybackInfo()
            .ok()
            .and_then(|p| p.PlaybackStatus().ok())
            .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
            .unwrap_or(false);
        if playing {
            return Some(s);
        }
        if first.is_none() {
            first = Some(s);
        }
    }
    first
}

/// 读取曲目封面 → PNG base64。失败返回 None 并放弃重试（避免每秒反复抓取）
fn update_art(
    props: &GlobalSystemMediaTransportControlsSessionMediaProperties,
    key: &str,
) -> Option<String> {
    // 无论成败都标记该曲目已处理
    *LAST_TRACK_KEY.lock().unwrap() = key.to_string();

    let stream_ref = props.Thumbnail().ok()?;
    let stream = stream_ref.OpenReadAsync().and_then(|op| op.join()).ok()?;
    let size = stream.Size().ok()?;
    if size == 0 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader.LoadAsync(size as u32).and_then(|op| op.join()).ok()?;
    let mut bytes = Vec::with_capacity(size as usize);
    reader.ReadBytes(&mut bytes).ok()?;

    let img = image::load_from_memory(&bytes).ok()?;
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(png))
}

/// 后台线程采集 SMTC 媒体信息，变化时推送给前端
pub fn start_poller(app: AppHandle) {
    std::thread::spawn(move || {
        let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .and_then(|op| op.join())
            .ok();

        loop {
            std::thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
            let Some(manager) = &manager else {
                continue;
            };
            let Some(session) = best_session(manager) else {
                // 无会话同样走防抖，避免界面反复闪
                let streak = EMPTY_STREAK.fetch_add(1, Ordering::Relaxed) + 1;
                if streak >= 5 {
                    let last = LAST_EMIT_KEY.lock().unwrap().clone();
                    if !last.is_empty() {
                        *LAST_EMIT_KEY.lock().unwrap() = String::new();
                        let _ = app.emit("media-updated", empty_info());
                    }
                }
                continue;
            };

            let Ok(props_op) = session.TryGetMediaPropertiesAsync() else {
                continue;
            };
            let Ok(props) = props_op.join() else {
                continue;
            };
            let title = props.Title().map(|s| s.to_string()).unwrap_or_default();

            // 会话抖动防抖：无会话或曲名为空时不立即清空界面
            if title.is_empty() {
                let streak = EMPTY_STREAK.fetch_add(1, Ordering::Relaxed) + 1;
                if streak >= 5 {
                    let last = LAST_EMIT_KEY.lock().unwrap().clone();
                    if !last.is_empty() {
                        *LAST_EMIT_KEY.lock().unwrap() = String::new();
                        let _ = app.emit("media-updated", empty_info());
                    }
                }
                continue;
            }
            EMPTY_STREAK.store(0, Ordering::Relaxed);
            let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
            let app_id = session
                .SourceAppUserModelId()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let app_name = app_id.split('!').next().unwrap_or("").to_string();

            let playing = session
                .GetPlaybackInfo()
                .ok()
                .and_then(|p| p.PlaybackStatus().ok())
                .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
                .unwrap_or(false);

            let timeline = session.GetTimelineProperties().ok();
            let raw_position = timeline
                .as_ref()
                .and_then(|t| t.Position().ok())
                .map(|t| t.Duration as u64 / 10_000)
                .unwrap_or(0);
            let raw_duration = timeline
                .as_ref()
                .and_then(|t| t.EndTime().ok())
                .map(|t| t.Duration as u64 / 10_000)
                .unwrap_or(0);

            // 时长粘性：本次拿不到就沿用上次（播放器偶尔漏报）
            let mut duration_ms = raw_duration;
            if duration_ms == 0 {
                duration_ms = LAST_DURATION_MS.load(Ordering::Relaxed);
            } else {
                LAST_DURATION_MS.store(duration_ms, Ordering::Relaxed);
            }

            // 位置插值：播放中位置归零且旧值未过时时，按经过时间推算
            let mut position_ms = raw_position;
            {
                let mut state = LAST_POS_STATE.lock().unwrap();
                if raw_position > 0 {
                    position_ms = raw_position;
                    *state = (raw_position, Instant::now());
                } else if playing && state.0 > 0 && state.1.elapsed().as_millis() < 5000 {
                    position_ms =
                        state.0 + state.1.elapsed().as_millis() as u64;
                }
                if duration_ms > 0 && position_ms > duration_ms {
                    position_ms = duration_ms;
                }
            }

            // 封面只在曲目变化时抓取一次
            let key = format!("{app_id}|{title}|{artist}");
            if title != *LAST_TRACK_KEY.lock().unwrap() && !title.is_empty() {
                if let Some(b64) = update_art(&props, &key) {
                    HAS_ART.store(true, Ordering::Relaxed);
                    *LAST_ART_B64.lock().unwrap() = b64;
                    ART_VER.fetch_add(1, Ordering::Relaxed);
                }
            }

            let has_art = !LAST_ART_B64.lock().unwrap().is_empty();

            // 变化检测：内容没变就不重复 emit（消除界面闪动）
            let art_ver = ART_VER.load(Ordering::Relaxed);
            let emit_key = format!(
                "{title}|{artist}|{app_name}|{playing}|{}|{}|{art_ver}",
                position_ms / 1000,
                duration_ms / 1000
            );
            if emit_key == *LAST_EMIT_KEY.lock().unwrap() {
                continue;
            }
            *LAST_EMIT_KEY.lock().unwrap() = emit_key;

            // 封面 base64 只在版本变化后的那次事件携带，减轻事件体积
            let carry_art = art_ver != LAST_EMIT_ART_VER.swap(art_ver, Ordering::Relaxed);
            let info = MediaInfo {
                title,
                artist,
                app: app_name,
                playing,
                position_ms,
                duration_ms,
                has_art,
                art_base64: if carry_art {
                    LAST_ART_B64.lock().unwrap().clone()
                } else {
                    String::new()
                },
            };
            let _ = app.emit("media-updated", info);
        }
    });
}

fn with_session<T>(
    f: impl FnOnce(&GlobalSystemMediaTransportControlsSession) -> windows::core::Result<T>,
) -> Result<T, String> {
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.join())
        .map_err(|e| format!("SMTC 不可用: {e}"))?;
    let session = best_session(&manager).ok_or_else(|| "没有活动的媒体会话".to_string())?;
    f(&session).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn media_toggle_play() -> Result<bool, String> {
    with_session(|s| s.TryTogglePlayPauseAsync().and_then(|op| op.join()))
}

#[tauri::command]
pub fn media_next() -> Result<bool, String> {
    with_session(|s| s.TrySkipNextAsync().and_then(|op| op.join()))
}

#[tauri::command]
pub fn media_prev() -> Result<bool, String> {
    with_session(|s| s.TrySkipPreviousAsync().and_then(|op| op.join()))
}
