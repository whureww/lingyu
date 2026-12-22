use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::collections::{HashMap, HashSet};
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
    /// SMTC 上报的播放类型是 Video：前端不再匹配歌词（看视频被当音乐配歌词）
    pub is_video: bool,
    pub has_art: bool,
    /// 封面 PNG 的 base64，仅在封面更新后的那次事件中携带
    pub art_base64: String,
}

/// 媒体诊断日志：%APPDATA%\com.sliy.island\media_debug.log（>200KB 删重写）
fn debug_media_log(line: &str) {
    use std::io::Write as _;
    if let Some(dir) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
        let dir = dir.join("com.sliy.island");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("media_debug.log");
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > 200_000 {
                let _ = std::fs::remove_file(&path);
            }
        }
        let ts = chrono::Local::now().format("%H:%M:%S");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "[{}] {}", ts, line);
        }
    }
}

/// 副媒体应用图标缓存（应用名 → 图标 base64）
static SEC_ICON_CACHE: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 当前前台应用信息：(进程名(小写), 窗口标题(小写))，用于判定“哪个媒体在前台”
fn foreground_probe() -> Option<(String, String)> {
    use std::path::Path;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut title_buf = [0u16; 512];
        let tlen = GetWindowTextW(hwnd, &mut title_buf);
        let title = if tlen > 0 {
            String::from_utf16_lossy(&title_buf[..tlen as usize]).to_lowercase()
        } else {
            String::new()
        };
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let proc_name = Path::new(&path)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        Some((proc_name, title))
    }
}

/// 提取应用进程的可执行文件路径（按进程名匹配快照）
fn find_process_image_path(app: &str) -> Option<String> {
    use std::path::Path;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_err() {
            let _ = CloseHandle(snap);
            return None;
        }
        let mut pid = 0u32;
        loop {
            let exe = String::from_utf16_lossy(
                &entry.szExeFile[..entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0)],
            )
            .to_lowercase();
            let stem = exe.strip_suffix(".exe").unwrap_or(&exe).to_string();
            if !stem.is_empty()
                && (stem == app || app.contains(&stem) || stem.contains(app))
            {
                pid = entry.th32ProcessID;
                break;
            }
            if Process32NextW(snap, &mut entry).is_err() {
                break;
            }
        }
        let _ = CloseHandle(snap);
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        Path::new(&String::from_utf16_lossy(&buf[..len as usize]))
            .to_str()
            .map(|s| s.to_string())
    }
}

/// 提取播放器应用图标 → 48px PNG base64（缩略图缺失时的挂件封面兜底）
fn extract_app_icon_b64(app: &str) -> Option<String> {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC,
        BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
    };
    use windows::Win32::UI::Shell::SHDefExtractIconW;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
    use windows::core::PCWSTR;

    let exe_path = find_process_image_path(app)?;
    let mut wide: Vec<u16> = exe_path.encode_utf16().collect();
    wide.push(0);

    unsafe {
        let mut hicon = HICON::default();
        SHDefExtractIconW(
            PCWSTR(wide.as_ptr()),
            0,
            0,
            Some(&mut hicon),
            None,
            48,
        )
        .ok()
        .ok()?;

        let mut ii = ICONINFO::default();
        if GetIconInfo(hicon, &mut ii).is_err() {
            let _ = DestroyIcon(hicon);
            return None;
        }

        // 位图实际尺寸
        let mut bm = BITMAP::default();
        let got = GetObjectW(
            ii.hbmColor.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut core::ffi::c_void),
        );
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            let _ = DeleteObject(ii.hbmColor.into());
            let _ = DeleteObject(ii.hbmMask.into());
            let _ = DestroyIcon(hicon);
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());

        let hdc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(hdc));
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0, // BI_RGB
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
        let ok = GetDIBits(
            mem_dc,
            ii.hbmColor,
            0,
            h as u32,
            Some(pixels.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, hdc);
        let _ = DeleteObject(ii.hbmColor.into());
        let _ = DeleteObject(ii.hbmMask.into());
        let _ = DestroyIcon(hicon);
        if ok == 0 {
            return None;
        }

        // BGRA → RGBA；全透明时补不透明（部分图标无 alpha 通道）
        let mut has_alpha = false;
        for chunk in pixels.chunks_exact_mut(4) {
            chunk.swap(0, 2);
            if chunk[3] != 0 {
                has_alpha = true;
            }
        }
        if !has_alpha {
            for chunk in pixels.chunks_exact_mut(4) {
                chunk[3] = 255;
            }
        }
        let img = image::RgbaImage::from_raw(w as u32, h as u32, pixels)?;
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        Some(base64::engine::general_purpose::STANDARD.encode(png))
    }
}


#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecondaryMediaInfo {
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
    pub has_art: bool,
    pub art_base64: String,
}

fn empty_info() -> MediaInfo { /* unchanged */
    MediaInfo {
        title: String::new(),
        artist: String::new(),
        app: String::new(),
        playing: false,
        position_ms: 0,
        duration_ms: 0,
        is_video: false,
        has_art: false,
        art_base64: String::new(),
    }
}

fn empty_secondary() -> SecondaryMediaInfo {
    SecondaryMediaInfo {
        title: String::new(),
        artist: String::new(),
        app: String::new(),
        playing: false,
        has_art: false,
        art_base64: String::new(),
    }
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

/* ---- 双媒体：主/副会话选择 ---- */
/// 每路会话的“开播时刻”（观察到在播的时间），用于最近开播优先
static PLAYING_SINCE: LazyLock<Mutex<HashMap<String, Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// 用户点挂件互换后钉住的主会话
static PRIMARY_OVERRIDE: LazyLock<Mutex<Option<String>>> =
    LazyLock::new(|| Mutex::new(None));
/// 上一次前台匹配到的会话 key，用于判断“前台媒体应用是否切换过”
static LAST_FG_MATCH: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));
static SECONDARY_EMIT_KEY: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));
static SECONDARY_TRACK_KEY: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));
static SECONDARY_ART: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static SECONDARY_EMPTY_STREAK: AtomicU64 = AtomicU64::new(0);

/// 枚举全部 SMTC 会话：key / 会话 / 是否在播
fn enumerate_sessions(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> Vec<(String, GlobalSystemMediaTransportControlsSession, bool)> {
    let mut entries: Vec<(String, GlobalSystemMediaTransportControlsSession, bool)> = Vec::new();
    let Ok(sessions) = manager.GetSessions() else {
        return entries;
    };
    let Ok(size) = sessions.Size() else {
        return entries;
    };
    for i in 0..size {
        let Ok(s) = sessions.GetAt(i) else {
            continue;
        };
        let key = s
            .SourceAppUserModelId()
            .map(|x| x.to_string())
            .unwrap_or_else(|_| format!("s{i}"));
        let playing = s
            .GetPlaybackInfo()
            .ok()
            .and_then(|p| p.PlaybackStatus().ok())
            .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
            .unwrap_or(false);
        entries.push((key, s, playing));
    }
    entries
}

/// 媒体和会议检测共用同一套顶层窗口可见性判断，保留窗口与进程的对应关系。
pub(crate) fn visible_windows() -> Vec<(windows::Win32::Foundation::HWND, u32)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
    };

    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ptr = lparam.0 as *mut Vec<HWND>;
        if !ptr.is_null() {
            unsafe { (*ptr).push(hwnd) };
        }
        true.into()
    }

    let mut hwnds: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut hwnds as *mut _ as isize));
    }

    let mut out = Vec::new();
    for hwnd in hwnds {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            if GetWindowTextLengthW(hwnd) == 0 {
                continue;
            }
            // 被 cloak 的 UWP 窗口（IsWindowVisible=true 但实际不可见）排除
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != 0 {
                out.push((hwnd, pid));
            }
        }
    }
    out
}

/// 有可见顶层窗口的应用进程名集合（用于判断应用是否已被用户真正关闭）
fn visible_window_apps() -> HashSet<String> {
    use std::path::Path;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let mut out = HashSet::new();
    for (_, pid) in visible_windows() {
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                continue;
            };
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(handle);
            if ok && len > 0 {
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                if let Some(stem) = Path::new(&path).file_stem().and_then(|s| s.to_str()) {
                    out.insert(stem.to_lowercase());
                }
            }
        }
    }
    out
}

/// 过滤掉“已关闭应用”的残留会话：暂停且应用没有任何可见窗口 → 视为已关闭。
/// 在播的会话一律保留（最小化到托盘但还在放歌的应用窗口可能不可见）。
fn alive_entries(
    entries: Vec<(String, GlobalSystemMediaTransportControlsSession, bool)>,
) -> Vec<(String, GlobalSystemMediaTransportControlsSession, bool)> {
    let visible = visible_window_apps();
    if visible.is_empty() {
        // 枚举失败时保守处理：不误杀任何会话
        return entries;
    }
    entries
        .into_iter()
        .filter(|(key, _, playing)| {
            *playing || visible.iter().any(|stem| app_id_match(key, stem))
        })
        .collect()
}

/// SMTC AUMID 与前台进程名模糊匹配：去 ! 后段、_ 包名后缀、microsoft 前缀后互相包含
/// 例：`Microsoft.MicrosoftEdge_8wekyb3d8bbwe` ↔ `msedge` → `edge` ⊂ `msedge` 命中
fn app_id_match(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        let base = s.split('!').next().unwrap_or(s);
        let base = base.split('_').next().unwrap_or(base);
        base.to_lowercase().replace("microsoft", "").trim_matches('.').to_string()
    }
    let (al, bl) = (a.to_lowercase(), b.to_lowercase());
    let (an, bn) = (norm(a), norm(b));
    for (x, y) in [(al, bl), (an, bn)] {
        if x.len() >= 3 && y.len() >= 3 && (x.contains(y.as_str()) || y.contains(x.as_str())) {
            return true;
        }
    }
    false
}

/// 采集各会话曲名（供前台窗口标题匹配）
fn session_titles(
    entries: &[(String, GlobalSystemMediaTransportControlsSession, bool)],
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if entries.len() > 4 {
        return out;
    }
    for (k, s, _) in entries {
        if let Ok(op) = s.TryGetMediaPropertiesAsync() {
            if let Ok(p) = op.join() {
                let t = p.Title().map(|x| x.to_string()).unwrap_or_default();
                if !t.is_empty() {
                    out.insert(k.clone(), t);
                }
            }
        }
    }
    out
}

fn pick_primary_idx(
    entries: &[(String, GlobalSystemMediaTransportControlsSession, bool)],
    foreground: Option<&(String, String)>,
    titles: &HashMap<String, String>,
) -> Option<usize> {
    // 前台应用的媒体优先为主媒体（“哪个在后台哪个就是挂件”）
    let fg_idx = foreground.and_then(|(proc, _)| {
        entries.iter().position(|(key, _, _)| app_id_match(key, proc))
    });
    // 应用名匹配不上时兜底：前台窗口标题包含某路会话的曲名
    // （视频网站/播放器窗口标题基本都含当前播放标题）
    let fg_idx = fg_idx.or_else(|| {
        let (_, title) = foreground?;
        if title.chars().count() < 6 {
            return None;
        }
        entries.iter().position(|(key, _, _)| {
            titles
                .get(key)
                .map(|t| {
                    let tt = t.trim().to_lowercase();
                    tt.chars().count() >= 5 && title.contains(&tt)
                })
                .unwrap_or(false)
        })
    });
    let fg_key = fg_idx
        .map(|i| entries[i].0.clone())
        .unwrap_or_default();
    let mut last_fg = LAST_FG_MATCH.lock().unwrap();
    let fg_changed = fg_key != *last_fg;
    if fg_changed {
        *last_fg = fg_key.clone();
    }
    drop(last_fg);
    // 前台媒体应用切换到另一路会话时，解除旧的钉住，让前台媒体接管
    if fg_changed && fg_idx.is_some() {
        *PRIMARY_OVERRIDE.lock().unwrap() = None;
    }
    // 手动互换的钉住：前台未变时保持有效
    let mut override_key = PRIMARY_OVERRIDE.lock().unwrap().clone();
    if let Some(k) = &override_key {
        if !entries.iter().any(|(key, _, _)| key == k) {
            // 钉住的会话已消失，解除钉住
            *PRIMARY_OVERRIDE.lock().unwrap() = None;
            override_key = None;
        }
    }
    if let Some(k) = &override_key {
        return entries.iter().position(|(key, _, _)| key == k);
    }
    if let Some(i) = fg_idx {
        return Some(i);
    }
    let since = PLAYING_SINCE.lock().unwrap();
    let best = entries
        .iter()
        .enumerate()
        .filter(|(_, (_, _, p))| *p)
        .max_by_key(|(_, (key, _, _))| {
            since
                .get(key)
                .copied()
                .unwrap_or(Instant::now() - Duration::from_secs(3600))
        })
        .map(|(i, _)| i);
    best.or(if entries.is_empty() { None } else { Some(0) })
}

/// 副会话下标：主会话之外的那一路，优先在播且最近开播的；
/// 暂停中的副媒体同样显示挂件（旋转动画同步暂停）
fn pick_secondary_idx(
    entries: &[(String, GlobalSystemMediaTransportControlsSession, bool)],
    primary_idx: Option<usize>,
) -> Option<usize> {
    let primary_idx = primary_idx?;
    let since = PLAYING_SINCE.lock().unwrap();
    entries
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != primary_idx)
        .max_by_key(|(_, (key, _, p))| {
            let started_ago = since
                .get(key)
                .map(|t| t.elapsed().as_millis() as i64)
                .unwrap_or(3_600_000);
            if *p {
                1_000_000_000i64 - started_ago
            } else {
                -started_ago
            }
        })
        .map(|(i, _)| i)
}

/// 读取曲目封面 → PNG base64。失败返回 None 并放弃重试（避免每秒反复抓取）
fn fetch_art(props: &GlobalSystemMediaTransportControlsSessionMediaProperties) -> Option<String> {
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

/// 主会话封面：标记该曲目已处理后抓取
fn update_art(
    props: &GlobalSystemMediaTransportControlsSessionMediaProperties,
    key: &str,
) -> Option<String> {
    // 无论成败都标记该曲目已处理
    *LAST_TRACK_KEY.lock().unwrap() = key.to_string();
    fetch_art(props)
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
            let entries = alive_entries(enumerate_sessions(manager));
            if entries.is_empty() {
                // 无会话同样走防抖，避免界面反复闪
                let streak = EMPTY_STREAK.fetch_add(1, Ordering::Relaxed) + 1;
                if streak >= 5 {
                    let last = LAST_EMIT_KEY.lock().unwrap().clone();
                    if !last.is_empty() {
                        *LAST_EMIT_KEY.lock().unwrap() = String::new();
                        let _ = app.emit("media-updated", empty_info());
                    }
                }
                let sstreak = SECONDARY_EMPTY_STREAK.fetch_add(1, Ordering::Relaxed) + 1;
                if sstreak >= 3 && !SECONDARY_EMIT_KEY.lock().unwrap().is_empty() {
                    *SECONDARY_EMIT_KEY.lock().unwrap() = String::new();
                    SECONDARY_TRACK_KEY.lock().unwrap().clear();
                    SECONDARY_ART.lock().unwrap().clear();
                    let _ = app.emit("secondary-media", empty_secondary());
                }
                continue;
            }

            // 维护“开播时间”表：在播且未记录的记为现在；消失或暂停的移除
            {
                let mut since = PLAYING_SINCE.lock().unwrap();
                let keys: Vec<String> = entries.iter().map(|(k, _, _)| k.clone()).collect();
                since.retain(|k, _| keys.iter().any(|ck| ck == k));
                for (k, _, playing) in &entries {
                    if *playing && !since.contains_key(k) {
                        since.insert(k.clone(), Instant::now());
                    }
                }
            }

            let foreground = foreground_probe();
            let titles = session_titles(&entries);
            let primary_idx = pick_primary_idx(&entries, foreground.as_ref(), &titles);
            let secondary_idx = pick_secondary_idx(&entries, primary_idx);

            // ---- 副媒体先处理：放在主媒体防抖 continue 之前，保证每轮都能更新 ----
            match secondary_idx {
                Some(sidx) => {
                    SECONDARY_EMPTY_STREAK.store(0, Ordering::Relaxed);
                    let (skey, ssession, splaying) = &entries[sidx];
                    let Ok(props_op) = ssession.TryGetMediaPropertiesAsync() else {
                        continue;
                    };
                    let Ok(sprops) = props_op.join() else {
                        continue;
                    };
                    let stitle = sprops.Title().map(|x| x.to_string()).unwrap_or_default();
                    if stitle.is_empty() {
                        continue;
                    }
                    let sartist = sprops.Artist().map(|x| x.to_string()).unwrap_or_default();
                    let sapp = ssession
                        .SourceAppUserModelId()
                        .map(|x| x.to_string())
                        .unwrap_or_default()
                        .split('!')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    // 封面三级兜底：SMTC 缩略图 → 网易云专辑图 → 播放器应用图标
                    if stitle != *SECONDARY_TRACK_KEY.lock().unwrap() {
                        *SECONDARY_TRACK_KEY.lock().unwrap() = stitle.clone();
                        let mut art_map = SECONDARY_ART.lock().unwrap();
                        art_map.clear();
                        let art = match fetch_art(&sprops) {
                            Some(b64) => Some(b64),
                            None => {
                                let netease =
                                    crate::lyrics::cover_fetch(&stitle, &sartist);
                                if !netease.is_empty() {
                                    Some(netease)
                                } else {
                                    let app_key = sapp.to_lowercase();
                                    let mut cache = SEC_ICON_CACHE.lock().unwrap();
                                    let icon = cache
                                        .entry(app_key.clone())
                                        .or_insert_with(|| {
                                            extract_app_icon_b64(&app_key).unwrap_or_default()
                                        })
                                        .clone();
                                    if icon.is_empty() { None } else { Some(icon) }
                                }
                            }
                        };
                        if let Some(b64) = art {
                            art_map.insert(skey.clone(), b64);
                        }
                    }
                    let sart = SECONDARY_ART
                        .lock()
                        .unwrap()
                        .get(skey)
                        .cloned()
                        .unwrap_or_default();
                    let emit_key =
                        format!("{skey}|{stitle}|{sartist}|{splaying}|{}", sart.len());
                    if emit_key != *SECONDARY_EMIT_KEY.lock().unwrap() {
                        *SECONDARY_EMIT_KEY.lock().unwrap() = emit_key;
                        let _ = app.emit(
                            "secondary-media",
                            SecondaryMediaInfo {
                                title: stitle,
                                artist: sartist,
                                app: sapp,
                                playing: *splaying,
                                has_art: !sart.is_empty(),
                                art_base64: sart,
                            },
                        );
                    }
                }
                None => {
                    let streak = SECONDARY_EMPTY_STREAK.fetch_add(1, Ordering::Relaxed) + 1;
                    if streak >= 3 && !SECONDARY_EMIT_KEY.lock().unwrap().is_empty() {
                        *SECONDARY_EMIT_KEY.lock().unwrap() = String::new();
                        SECONDARY_TRACK_KEY.lock().unwrap().clear();
                        SECONDARY_ART.lock().unwrap().clear();
                        let _ = app.emit("secondary-media", empty_secondary());
                    }
                }
            }

            let Some(session) = primary_idx.map(|i| &entries[i].1) else {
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
            // SMTC 播放类型：Video=视频（抑制歌词匹配），Music/未上报=按音乐处理
            let is_video = props
                .PlaybackType()
                .ok()
                .and_then(|r| r.Value().ok())
                .map(|t| t == windows::Media::MediaPlaybackType::Video)
                .unwrap_or(false);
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
                // 诊断：记录 SMTC 上报的播放类型，验证视频/音乐识别
                debug_media_log(&format!(
                    "track: title={title:?} artist={artist:?} app={app_name:?} video={is_video}"
                ));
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
                "{title}|{artist}|{app_name}|{playing}|{is_video}|{}|{}|{art_ver}",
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
                is_video,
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
    let entries = alive_entries(enumerate_sessions(&manager));
    let foreground = foreground_probe();
    let titles = session_titles(&entries);
    let idx = pick_primary_idx(&entries, foreground.as_ref(), &titles)
        .ok_or_else(|| "没有活动的媒体会话".to_string())?;
    f(&entries[idx].1).map_err(|e| e.to_string())
}

/// 激活/启动副媒体的应用窗口：UWP 走 shell:AppsFolder 协议，Win32 直接启动 exe
fn launch_media_app(aumid: &str) {
    if aumid.contains('!') {
        // UWP / 打包应用：完整 AUMID 激活（已运行则聚焦）
        let _ = std::process::Command::new("explorer")
            .arg(format!("shell:AppsFolder\\{aumid}"))
            .spawn();
        return;
    }
    // Win32：按 AUMID 找进程 exe 路径启动（多数播放器单实例，会自动聚焦）
    let app = aumid.split('!').next().unwrap_or(aumid).to_lowercase();
    if let Some(path) = find_process_image_path(&app) {
        let _ = std::process::Command::new(&path).spawn();
    }
}

/// 主副媒体互换：打开副媒体应用窗口，并把副会话钉为主会话（岛里显示），原主会话进入挂件
#[tauri::command]
pub fn media_swap() -> Result<(), String> {
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.join())
        .map_err(|e| format!("SMTC 不可用: {e}"))?;
    let entries = alive_entries(enumerate_sessions(&manager));
    let foreground = foreground_probe();
    let titles = session_titles(&entries);
    let primary = pick_primary_idx(&entries, foreground.as_ref(), &titles);
    let secondary = pick_secondary_idx(&entries, primary)
        .ok_or_else(|| "没有可互换的副媒体".to_string())?;
    let (skey, _ssession, _) = &entries[secondary];
    launch_media_app(skey);
    *PRIMARY_OVERRIDE.lock().unwrap() = Some(skey.clone());
    Ok(())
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
