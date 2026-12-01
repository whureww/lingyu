use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::Local;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use image::imageops::FilterType;

/// 录制状态：同一时间只允许一个录制任务
static RECORDING: AtomicBool = AtomicBool::new(false);
static STOP_FLAG: AtomicBool = AtomicBool::new(false);

const RECORD_INTERVAL_MS: u64 = 150;
const RECORD_MAX_SECS: u64 = 60;
const RECORD_WIDTH: u32 = 960;

#[derive(Serialize)]
pub struct ScreenshotInfo {
    pub name: String,
    pub path: String,
    pub dir: String,
}

/// 截取主显示器，保存到应用数据目录，返回文件信息
#[tauri::command]
pub fn take_screenshot(app: AppHandle) -> Result<ScreenshotInfo, String> {
    let screen = screenshots::Screen::all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .ok_or_else(|| "未找到显示器".to_string())?;
    let img = screen.capture().map_err(|e| e.to_string())?;

    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("screenshots");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let name = format!("shot_{}.png", Local::now().format("%Y%m%d_%H%M%S"));
    let path = dir.join(&name);
    img.save(&path).map_err(|e| e.to_string())?;

    Ok(ScreenshotInfo {
        name,
        path: path.to_string_lossy().into_owned(),
        dir: dir.to_string_lossy().into_owned(),
    })
}

/// 用系统默认程序打开文件 / 文件夹
#[tauri::command]
pub fn open_path(path: String) -> Result<(), String> {
    tauri_plugin_opener::open_path(path, None::<String>).map_err(|e| e.to_string())
}

/// 启动屏幕录制（GIF，最高 60 秒），异步执行，结束通过 recording-stopped 事件通知
#[tauri::command]
pub fn start_recording(app: AppHandle) -> Result<(), String> {
    if RECORDING.swap(true, Ordering::SeqCst) {
        return Err("已有录制任务进行中".into());
    }
    STOP_FLAG.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        let result = run_recording(&app);
        RECORDING.store(false, Ordering::SeqCst);
        let payload = match result {
            Ok(path) => serde_json::json!({ "ok": true, "path": path, "error": "" }),
            Err(e) => serde_json::json!({ "ok": false, "path": "", "error": e }),
        };
        let _ = app.emit("recording-stopped", payload);
    });
    Ok(())
}

#[tauri::command]
pub fn stop_recording() {
    STOP_FLAG.store(true, Ordering::SeqCst);
}

fn scaled_size(w: u32, h: u32) -> (u32, u32) {
    if w <= RECORD_WIDTH {
        return (w, h);
    }
    let nh = (h as f64 * RECORD_WIDTH as f64 / w as f64).round() as u32;
    (RECORD_WIDTH, nh)
}

fn run_recording(app: &AppHandle) -> Result<String, String> {
    let screen = screenshots::Screen::all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .ok_or_else(|| "未找到显示器".to_string())?;

    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("recordings");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("rec_{}.gif", Local::now().format("%Y%m%d_%H%M%S")));
    let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;

    let started = Instant::now();
    let first = screen.capture().map_err(|e| e.to_string())?;
    let (w, h) = scaled_size(first.width(), first.height());
    let mut encoder =
        gif::Encoder::new(file, w as u16, h as u16, &[]).map_err(|e| e.to_string())?;
    encoder
        .set_repeat(gif::Repeat::Infinite)
        .map_err(|e| e.to_string())?;

    let mut frame = first;
    loop {
        // screenshots 的内置 image 类型无 to_rgba8，直接取原始 RGBA 像素
        let owned =
            image::RgbaImage::from_raw(frame.width(), frame.height(), frame.into_raw())
                .ok_or_else(|| "帧数据异常".to_string())?;
        let resized = image::imageops::resize(&owned, w, h, FilterType::Triangle);
        let mut raw = resized.into_raw();
        let mut gframe =
            gif::Frame::from_rgba_speed(w as u16, h as u16, &mut raw, 10);
        gframe.delay = (RECORD_INTERVAL_MS / 10) as u16;
        encoder.write_frame(&gframe).map_err(|e| e.to_string())?;

        if STOP_FLAG.load(Ordering::SeqCst) || started.elapsed() >= Duration::from_secs(RECORD_MAX_SECS) {
            break;
        }
        std::thread::sleep(Duration::from_millis(RECORD_INTERVAL_MS));
        frame = screen.capture().map_err(|e| e.to_string())?;
    }

    // encoder 析构时落盘
    drop(encoder);
    Ok(path.to_string_lossy().into_owned())
}
