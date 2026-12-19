//! 桌宠能力：长期记忆库 + 模拟鼠标键盘 + 窗口列举/激活 + 看屏幕
//!
//! 记忆库存 app_data_dir/pet_memory.json，对话结束后由 agent 触发提取沉淀；
//! 模拟输入用 SendInput，与真实鼠标键盘事件一致，作用于当前前台窗口。

use std::io::Cursor;
use std::path::PathBuf;

use base64::Engine;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

// ==================== 长期记忆 ====================

const MEMORY_CAP: usize = 200;
/// 注入 system prompt 的记忆条数上限（取最近的）
const PROMPT_MEMORIES: usize = 20;

#[derive(Serialize, Deserialize, Clone)]
pub struct MemoryEntry {
    pub time: String,
    /// fact=事实 preference=偏好 habit=习惯 event=事件
    pub kind: String,
    pub content: String,
}

fn memory_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("pet_memory.json"))
}

pub fn load_memories(app: &AppHandle) -> Vec<MemoryEntry> {
    let Some(path) = memory_path(app) else { return Vec::new() };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_memories(app: &AppHandle, items: &[MemoryEntry]) {
    let Some(path) = memory_path(app) else { return };
    if let Ok(text) = serde_json::to_string_pretty(items) {
        let _ = std::fs::write(path, text);
    }
}

/// 追加记忆：内容完全相同的去重，超出上限丢最旧的。返回实际新增条数
pub fn append_memories(app: &AppHandle, items: Vec<MemoryEntry>) -> usize {
    let mut all = load_memories(app);
    let mut added = 0usize;
    for m in items {
        if m.content.trim().is_empty() {
            continue;
        }
        if all.iter().any(|e| e.content == m.content) {
            continue;
        }
        all.push(m);
        added += 1;
    }
    if added > 0 {
        if all.len() > MEMORY_CAP {
            all = all.split_off(all.len() - MEMORY_CAP);
        }
        save_memories(app, &all);
        let _ = app.emit("pet-memory-updated", all.len());
    }
    added
}

/// 与 query 的相关度：中文按相邻 2-gram 重合计分，英文/数字按整词命中计分
fn relevance_score(query: &str, content: &str) -> usize {
    let lower_content = content.to_lowercase();
    let mut score = 0usize;
    // 英文单词 / 数字串命中（权重 3，一个词就足以建立关联）
    for w in query.split(|c: char| !c.is_ascii_alphanumeric()) {
        if w.len() >= 3 && lower_content.contains(&w.to_lowercase()) {
            score += 3;
        }
    }
    // 中文相邻 2-gram 重合
    let chars: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.len() >= 2 {
        for i in 0..chars.len() - 1 {
            let g: String = chars[i..i + 2].iter().collect();
            if content.contains(&g) {
                score += 1;
            }
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::relevance_score;

    #[test]
    fn test_chinese_2gram() {
        assert!(relevance_score("我喜欢周杰伦的歌", "主人偏好：喜欢听周杰伦") >= 2);
        assert_eq!(relevance_score("今天天气怎么样", "主人喜欢听周杰伦"), 0);
    }

    #[test]
    fn test_english_word() {
        assert!(relevance_score("help me with rust project", "主人在学 rust 编程") >= 3);
    }

    #[test]
    fn test_short_query_skipped() {
        // 调用方对 <4 字符的 query 直接不召回，这里确认极短 query 打不出高分
        assert!(relevance_score("好", "主人好") < 2);
    }
}

/// 检索式记忆召回：挑与当前消息相关、又不在最近注入列表里的旧记忆。
/// 解决"记忆库里存了几十上百条、每次只注入最近 20 条"导致旧记忆想不起来的失忆问题
pub fn recall_memories(app: &AppHandle, query: &str, exclude: &[String], top_k: usize) -> Vec<MemoryEntry> {
    if query.trim().chars().count() < 4 {
        return Vec::new();
    }
    let all = load_memories(app);
    let mut scored: Vec<(usize, &MemoryEntry)> = all
        .iter()
        .filter(|m| !exclude.contains(&m.content))
        .filter_map(|m| {
            let s = relevance_score(query, &m.content);
            (s >= 2).then_some((s, m))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.truncate(top_k);
    scored.into_iter().map(|(_, m)| m.clone()).collect()
}

/// 注入 system prompt 的记忆段落：最近 20 条 + 按当前消息召回的旧记忆
pub fn memories_prompt(app: &AppHandle, query: &str) -> String {
    let items = load_memories(app);
    if items.is_empty() {
        return String::new();
    }
    let mut lines: Vec<String> = items
        .iter()
        .rev()
        .take(PROMPT_MEMORIES)
        .map(|m| format!("- [{} {}] {}", m.time, m.kind, m.content))
        .collect();
    lines.reverse();

    let mut p = format!("\n你长期记忆里关于主人的信息（越往下越新）：\n{}\n", lines.join("\n"));

    // 检索式召回：与这条消息相关的更早记忆
    let exclude: Vec<String> = items
        .iter()
        .rev()
        .take(PROMPT_MEMORIES)
        .map(|m| m.content.clone())
        .collect();
    let recalled = recall_memories(app, query, &exclude, 5);
    if !recalled.is_empty() {
        p.push_str("\n这些较早的记忆与主人当前的话相关，一并记住：\n");
        p.push_str(
            &recalled
                .iter()
                .map(|m| format!("- [{} {}] {}", m.time, m.kind, m.content))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        p.push('\n');
    }
    p
}

#[tauri::command]
pub fn pet_memory_list(app: AppHandle) -> Vec<MemoryEntry> {
    load_memories(&app)
}

#[tauri::command]
pub fn pet_memory_clear(app: AppHandle) -> Result<(), String> {
    save_memories(&app, &[]);
    let _ = app.emit("pet-memory-updated", 0);
    Ok(())
}

/// 对话结束后提取记忆：后台线程调用，失败静默（不打扰主人）
pub fn extract_memories_async(app: AppHandle, user_text: String, pet_text: String) {
    std::thread::spawn(move || {
        let cfg = crate::ai::load_config(&app);
        if cfg.api_key.is_empty() || user_text.trim().is_empty() || user_text.starts_with("【自主") {
            return;
        }
        let existing = load_memories(&app);
        let heads: Vec<String> = existing.iter().rev().take(10).map(|m| m.content.clone()).collect();
        let sys = "你是桌宠团子的记忆管家。从对话中提取值得长期记住的信息：主人的称呼、偏好、习惯、重要事实、团子学到的事。\
忽略寒暄、闲聊和一次性问答。返回 JSON 数组，每项 {\"kind\":\"fact|preference|habit|event\",\"content\":\"一句中文\"}；\
没有值得记的就返回 []。只输出 JSON，不要解释。";
        let mut user = format!("主人说：{}\n团子回复：{}", &user_text[..user_text.len().min(2000)], &pet_text[..pet_text.len().min(1000)]);
        if !heads.is_empty() {
            user.push_str(&format!("\n已有记忆（不要重复提取）：{}", heads.join("；")));
        }
        // 记忆提取用快速模型（若配置了）
        let model = if cfg.fast_model.trim().is_empty() {
            cfg.model.clone()
        } else {
            cfg.fast_model.trim().to_string()
        };
        let body = serde_json::json!({
            "model": model,
            "messages": [
                { "role": "system", "content": sys },
                { "role": "user", "content": user }
            ],
            "stream": false
        });
        let url = format!("{}/chat/completions", cfg.api_base.trim_end_matches('/'));
        let client = match reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
        {
            Ok(c) => c,
            Err(_) => return,
        };
        let Ok(resp) = client.post(&url).bearer_auth(&cfg.api_key).json(&body).send() else {
            return;
        };
        if !resp.status().is_success() {
            return;
        }
        let Ok(text) = resp.text() else { return };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return };
        let Some(content) = v.pointer("/choices/0/message/content").and_then(|c| c.as_str()) else {
            return;
        };
        // 容忍模型包 ```json 围栏
        let clean = content.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
        let Ok(list) = serde_json::from_str::<serde_json::Value>(clean) else { return };
        let Some(arr) = list.as_array() else { return };
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let items: Vec<MemoryEntry> = arr
            .iter()
            .filter_map(|e| {
                let kind = e["kind"].as_str().unwrap_or("fact").to_string();
                let content = e["content"].as_str()?.trim().to_string();
                if content.is_empty() || content.len() > 200 {
                    return None;
                }
                Some(MemoryEntry { time: now.clone(), kind, content })
            })
            .collect();
        if !items.is_empty() {
            append_memories(&app, items);
        }
    });
}

// ==================== 看屏幕 ====================

/// 最近一次 look_screen 的缩放比例（屏幕像素 / 截图像素），send_text 用它换算坐标
pub static LAST_LOOK_SCALE: std::sync::Mutex<(f64, f64)> = std::sync::Mutex::new((1.0, 1.0));

/// 截取主显示器并缩放到宽 1024 内，JPEG 编码（视觉 token 更少、上传更快）。
/// 返回 (data URL, 缩放后宽, 缩放后高, 实际屏幕宽, 实际屏幕高)
pub fn screen_base64() -> Result<(String, u32, u32, u32, u32), String> {
    use image::imageops::FilterType;
    let screen = screenshots::Screen::all()
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
        .ok_or_else(|| "未找到显示器".to_string())?;
    let img = screen.capture().map_err(|e| e.to_string())?;
    // screenshots 依赖 image 0.24，与项目 0.25 类型不同：取原始 RGBA 缓冲重建
    let (w, h) = img.dimensions();
    let converted = image::ImageBuffer::from_raw(w, h, img.into_raw()).ok_or("屏幕图像转换失败")?;
    let dyn_img = image::DynamicImage::ImageRgba8(converted);
    let small = if w > 1024 {
        dyn_img.resize(1024, 1024, FilterType::Triangle)
    } else {
        dyn_img
    };
    let (w2, h2) = (small.width(), small.height());
    let mut buf = Vec::new();
    small
        .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Jpeg)
        .map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&buf);
    // 诊断：截图落盘（保留最近 10 张），排查"模型到底看到了什么界面"
    {
        let dir = std::env::var_os("APPDATA").map(|d| {
            std::path::PathBuf::from(d).join("com.sliy.island").join("look")
        });
        if let Some(dir) = dir {
            let _ = std::fs::create_dir_all(&dir);
            let ts = chrono::Local::now().format("%m%d-%H%M%S");
            let _ = std::fs::write(dir.join(format!("look-{ts}.jpg")), &buf);
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut files: Vec<_> = entries.flatten().collect();
                if files.len() > 10 {
                    files.sort_by_key(|e| e.file_name());
                    for e in files.drain(..files.len() - 10) {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
    }
    // 记录缩放比例，供 send_text 把截图坐标换算成屏幕坐标
    if let Ok(mut sc) = LAST_LOOK_SCALE.lock() {
        *sc = (w as f64 / w2.max(1) as f64, h as f64 / h2.max(1) as f64);
    }
    Ok((format!("data:image/jpeg;base64,{b64}"), w2, h2, w, h))
}

/// 一步到位的代回复发送：截图坐标自动换算 → 点击输入框 → 打字 → 回车。
/// 全程校验前台必须等于之前激活的目标窗口，任一步失败立即中止并报错
/// 内部诊断日志（无 AppHandle 场景）：写 APPDATA 下的 pet_debug.log
fn debug_log_internal(line: &str) {
    use std::io::Write as _;
    if let Some(dir) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
        let dir = dir.join("com.sliy.island");
        let _ = std::fs::create_dir_all(&dir);
        let ts = chrono::Local::now().format("%H:%M:%S");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("pet_debug.log")) {
            let _ = writeln!(f, "[{}] {}", ts, line);
        }
    }
}

pub fn send_text_at(text: &str) -> Result<String, String> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    if !foreground_matches_last_active() {
        return Err("当前前台不是之前激活的目标聊天窗口，已阻止发送。请先 activate_window 目标窗口".into());
    }
    let hwnd_val = LAST_ACTIVE_HWND.load(std::sync::atomic::Ordering::Relaxed);
    let h = HWND(hwnd_val as *mut _);
    let mut rect = RECT::default();
    unsafe { GetWindowRect(h, &mut rect) }.map_err(|e| format!("获取窗口位置失败: {e}"))?;
    let width = (rect.right - rect.left).max(200);
    let height = (rect.bottom - rect.top).max(200);
    // 聊天输入框固定在窗口底部区域中央（避开右下角发送按钮）。
    // 实测模型自己估的坐标总点在聊天记录区，所以不再接受坐标，一律自动定位
    let rx = (rect.left + width / 2) as i32;
    let ry = (rect.bottom - (height as f64 * 0.12).round() as i32) as i32;
    debug_log_internal(&format!(
        "send_text 定位：({},{})；窗口矩形 l={} t={} w={} h={}；窗口句柄 {:#x}",
        rx, ry, rect.left, rect.top, width, height, hwnd_val
    ));
    mouse_move(rx, ry)?;
    mouse_click("left")?;
    std::thread::sleep(std::time::Duration::from_millis(180));
    if !foreground_matches_last_active() {
        return Err(format!(
            "点击 ({rx},{ry}) 后前台切换到了其它窗口，发送已取消——点击位置可能不在目标窗口内，请 look_screen 重新确认输入框位置"
        ));
    }
    type_text(text)?;
    press_key("enter", &[])?;
    Ok(format!(
        "已点击 ({rx},{ry})，输入 {} 字并按回车发送",
        text.chars().count()
    ))
}

// ==================== 模拟鼠标键盘（SendInput） ====================

/// 最近一次模拟输入的 Unix 毫秒时间戳：团子的注入也会重置系统空闲计时，
/// 前端判定"主人真的回来了"必须排除它
pub static LAST_INJECT_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn note_inject_now() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    LAST_INJECT_AT.store(now, std::sync::atomic::Ordering::Relaxed);
}

/// 前端查询：最近一次团子模拟输入的时刻（毫秒）
#[tauri::command]
pub fn pet_last_inject_at() -> u64 {
    LAST_INJECT_AT.load(std::sync::atomic::Ordering::Relaxed)
}

/// 值守调试日志（pet_debug.log，超过 200KB 时截断保留尾部）
pub fn debug_log(app: &AppHandle, line: &str) {
    use std::io::Write as _;
    let Ok(dir) = app.path().app_data_dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("pet_debug.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 200_000 {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let tail: String = text.lines().skip(1000).collect::<Vec<_>>().join("\r\n");
                let _ = std::fs::write(&path, tail);
            }
        }
    }
    let ts = chrono::Local::now().format("%H:%M:%S");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{}] {}", ts, line);
    }
}

/// 前端调试日志入口
#[tauri::command]
pub fn pet_log_write(app: AppHandle, line: String) {
    debug_log(&app, &line);
}

const INPUT_SIZE: i32 = std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::INPUT>() as i32;

fn send_inputs(inputs: &mut Vec<windows::Win32::UI::Input::KeyboardAndMouse::INPUT>) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::SendInput;
    let n = unsafe { SendInput(inputs, INPUT_SIZE) };
    note_inject_now();
    if n != inputs.len() as u32 {
        return Err("系统拒绝了模拟输入（可能被安全软件拦截或当前窗口权限不足）".into());
    }
    Ok(())
}

pub fn mouse_move(x: i32, y: i32) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE, MOUSEINPUT};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let sx = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1);
    let sy = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1);
    let nx = (x.clamp(0, sx - 1) as f64 / sx as f64 * 65535.0).round() as i32;
    let ny = (y.clamp(0, sy - 1) as f64 / sy as f64 * 65535.0).round() as i32;
    let mut inp = INPUT::default();
    inp.r#type = INPUT_MOUSE;
    inp.Anonymous.mi = MOUSEINPUT {
        dx: nx,
        dy: ny,
        dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
        ..Default::default()
    };
    send_inputs(&mut vec![inp])
}

/// button: left / right / middle / double
pub fn mouse_click(button: &str) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT};
    let (down, up) = match button {
        "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        _ => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
    };
    let mut inputs = Vec::new();
    let times = if button == "double" { 2 } else { 1 };
    for _ in 0..times {
        for flags in [down, up] {
            let mut inp = INPUT::default();
            inp.r#type = INPUT_MOUSE;
            inp.Anonymous.mi = MOUSEINPUT { dwFlags: flags, ..Default::default() };
            inputs.push(inp);
        }
    }
    send_inputs(&mut inputs)?;
    if times == 2 {
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    note_click();
    Ok(())
}

/// amount 正=向上滚，负=向下滚（一格约 120）
pub fn mouse_scroll(amount: i32) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_WHEEL, MOUSEINPUT};
    let mut inp = INPUT::default();
    inp.r#type = INPUT_MOUSE;
    inp.Anonymous.mi = MOUSEINPUT {
        mouseData: (-amount * 120) as u32,
        dwFlags: MOUSEEVENTF_WHEEL,
        ..Default::default()
    };
    send_inputs(&mut vec![inp])
}

/// 最近一次 activate_window 成功激活的窗口句柄：值守打字前校验前台，
/// 防止鼠标点击命中其它窗口后把代回复打进错误的应用
pub static LAST_ACTIVE_HWND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 目标窗口所属进程 ID：QQ 主面板和点开的聊天窗口是两个句柄但同属一个进程，
/// 前台校验按进程比较，避免点击后弹出的同应用新窗口被误拦
pub static LAST_ACTIVE_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 值守强制流程：activate_window 后必须先真实点击一次（点开聊天会话），
/// send_text/type_text 才放行——快速模型总想跳过"点开会话"直接打字，代码级强制
pub static CLICKS_SINCE_ACTIVATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn note_activated() {
    CLICKS_SINCE_ACTIVATE.store(0, std::sync::atomic::Ordering::Relaxed);
}

pub fn note_click() {
    CLICKS_SINCE_ACTIVATE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

pub fn has_click_since_activate() -> bool {
    CLICKS_SINCE_ACTIVATE.load(std::sync::atomic::Ordering::Relaxed) > 0
}

fn window_pid(hwnd: isize) -> u32 {
    let mut pid = 0u32;
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
            windows::Win32::Foundation::HWND(hwnd as *mut _),
            Some(&mut pid),
        );
    }
    pid
}

/// 当前前台是否属于最近激活的目标窗口（按句柄精确匹配，句柄不同但同进程也算匹配——
/// 点击聊天列表后 QQ 会弹出独立聊天窗口，句柄变了但还是目标应用；0 时视为不匹配）。
/// 进程匹配但句柄变化时顺手把句柄更新为当前前台，后续校验就稳定了
pub fn foreground_matches_last_active() -> bool {
    let last = LAST_ACTIVE_HWND.load(std::sync::atomic::Ordering::Relaxed);
    if last == 0 {
        return false;
    }
    unsafe {
        let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        if (fg.0 as u64) == last {
            return true;
        }
        let fg_pid = window_pid(fg.0 as isize);
        let last_pid = LAST_ACTIVE_PID.load(std::sync::atomic::Ordering::Relaxed);
        if last_pid != 0 && fg_pid != 0 && fg_pid == last_pid {
            LAST_ACTIVE_HWND.store(fg.0 as u64, std::sync::atomic::Ordering::Relaxed);
            debug_log_internal(&format!("前台句柄变化但同进程（PID {fg_pid}），跟随新窗口 {:#x}", fg.0 as u64));
            return true;
        }
        false
    }
}

/// 键名 → VK 码（小写解析）
fn vk_code(name: &str) -> Option<u16> {
    let s = name.to_lowercase();
    let vk = match s.as_str() {
        "enter" | "return" => 0x0D,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "tab" => 0x09,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        "printscreen" => 0x2C,
        "win" => 0x5B,
        "ctrl" => 0x11,
        "shift" => 0x10,
        "alt" => 0x12,
        "f1" => 0x70,
        "f2" => 0x71,
        "f3" => 0x72,
        "f4" => 0x73,
        "f5" => 0x74,
        "f6" => 0x75,
        "f7" => 0x76,
        "f8" => 0x77,
        "f9" => 0x78,
        "f10" => 0x79,
        "f11" => 0x7A,
        "f12" => 0x7B,
        _ => {
            // 单字符：字母/数字，VK 码 = ASCII 大写
            let mut chars = s.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase() as u16
                } else {
                    return None;
                }
            } else {
                return None;
            }
        }
    };
    Some(vk)
}

fn key_event(vk: u16, up: bool) -> windows::Win32::UI::Input::KeyboardAndMouse::INPUT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY};
    let mut inp = INPUT::default();
    inp.r#type = INPUT_KEYBOARD;
    inp.Anonymous.ki = KEYBDINPUT {
        wVk: VIRTUAL_KEY(vk),
        dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
        ..Default::default()
    };
    inp
}

/// key: 单个键名（enter/f5/a/空格…），modifiers: ["ctrl","shift","alt","win"] 组合键
pub fn press_key(key: &str, modifiers: &[String]) -> Result<(), String> {
    let vk = vk_code(key).ok_or_else(|| format!("不认识的按键: {key}"))?;
    let mut mods = Vec::new();
    for m in modifiers {
        let code = match m.to_lowercase().as_str() {
            "ctrl" => 0x11,
            "shift" => 0x10,
            "alt" => 0x12,
            "win" => 0x5B,
            _ => continue,
        };
        mods.push(code);
    }
    let mut inputs: Vec<_> = mods.iter().map(|&m| key_event(m, false)).collect();
    inputs.push(key_event(vk, false));
    inputs.push(key_event(vk, true));
    inputs.extend(mods.iter().rev().map(|&m| key_event(m, true)));
    send_inputs(&mut inputs)
}

/// 用 Unicode 事件逐字符输入，支持中文。换行符一律丢弃：
/// 在"Enter 发送"的聊天软件里，文本中的 \n 会把半截消息提前发出去
pub fn type_text(text: &str) -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_UNICODE, VIRTUAL_KEY};
    let mut inputs: Vec<windows::Win32::UI::Input::KeyboardAndMouse::INPUT> = Vec::new();
    for c in text.chars() {
        if c == '\n' || c == '\r' {
            continue;
        }
        let mut down = INPUT::default();
        down.r#type = INPUT_KEYBOARD;
        down.Anonymous.ki = KEYBDINPUT {
            wVk: VIRTUAL_KEY(0),
            wScan: c as u16,
            dwFlags: KEYEVENTF_UNICODE,
            ..Default::default()
        };
        let mut up = down.clone();
        up.Anonymous.ki.dwFlags = KEYEVENTF_UNICODE | windows::Win32::UI::Input::KeyboardAndMouse::KEYEVENTF_KEYUP;
        inputs.push(down);
        inputs.push(up);
        if inputs.len() >= 40 {
            send_inputs(&mut inputs)?;
            inputs.clear();
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    if !inputs.is_empty() {
        send_inputs(&mut inputs)?;
    }
    Ok(())
}

// ==================== 已装软件：枚举 / 启动 ====================

/// 扫描开始菜单快捷方式，返回 (显示名, .lnk 路径)
pub fn installed_apps() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    let mut stack: Vec<(PathBuf, u8)> = roots.into_iter().map(|r| (r, 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        if depth > 3 || out.len() >= 500 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push((p, depth + 1));
            } else if p.extension().map(|x| x.eq_ignore_ascii_case("lnk")).unwrap_or(false) {
                let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                if !name.is_empty() {
                    out.push((name, p));
                }
            }
        }
    }
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    out.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    out
}

pub fn list_apps_summary() -> Vec<String> {
    installed_apps().into_iter().map(|(n, _)| n).collect()
}

/// 按名称启动已安装软件：精确 → 前缀 → 包含 三级匹配，ShellExecuteW 打开 .lnk
pub fn launch_app(query: &str) -> Result<String, String> {
    let apps = installed_apps();
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Err("缺少软件名".into());
    }
    let found = apps
        .iter()
        .find(|(n, _)| n.to_lowercase() == q)
        .or_else(|| apps.iter().find(|(n, _)| n.to_lowercase().starts_with(&q)))
        .or_else(|| apps.iter().find(|(n, _)| n.to_lowercase().contains(&q)));
    let Some((name, path)) = found else {
        return Err(format!(
            "开始菜单里没找到名为「{query}」的软件。可先用 list_apps 查看已装列表再挑一个"
        ));
    };
    use windows::core::w;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let hinst = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &windows::core::HSTRING::from(path.as_os_str()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (hinst.0 as isize) <= 32 {
        return Err(format!("启动「{name}」失败（可能需要管理员权限或快捷方式失效）"));
    }
    Ok(name.clone())
}

// ==================== 窗口列举 / 激活 ====================

/// 可见顶层窗口：返回 (标题, 是否最小化)
pub fn list_windows() -> Vec<String> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowLongPtrW, GetWindowTextW, GWL_EXSTYLE, IsWindowVisible};
    unsafe extern "system" fn collect(hwnd: windows::Win32::Foundation::HWND, lparam: LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<String>) };
        if !IsWindowVisible(hwnd).as_bool() {
            return windows::core::BOOL(1);
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex & 0x80 != 0 {
            // WS_EX_TOOLWINDOW：工具窗口不进列表
            return windows::core::BOOL(1);
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(hwnd, &mut buf);
        if n == 0 {
            return windows::core::BOOL(1);
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return windows::core::BOOL(1);
        }
        out.push(String::from_utf16_lossy(&buf[..n as usize]));
        windows::core::BOOL(1)
    }
    let mut out: Vec<String> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut out as *mut _ as isize));
    }
    out.sort();
    out.dedup();
    out.into_iter().take(60).collect()
}

/// 值守前置检查：QQ/微信等聊天软件是否有窗口在运行。
/// 没运行就没有消息可回——值守轮次直接跳过，也绝不替主人启动聊天软件
#[tauri::command]
pub fn chat_apps_running() -> bool {
    const CHAT_MARKS: [&str; 9] = [
        "QQ", "微信", "WeChat", "Weixin", "TIM", "钉钉", "DingTalk", "飞书", "Feishu",
    ];
    list_windows()
        .iter()
        .any(|t| CHAT_MARKS.iter().any(|m| t.contains(m)))
}

/// 按标题模糊匹配并激活窗口（还原最小化 + 抢前台）
pub fn activate_window(title: &str) -> Result<String, String> {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, VIRTUAL_KEY};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};

    struct Found { hwnd: isize, title: String }
    unsafe extern "system" fn collect(hwnd: windows::Win32::Foundation::HWND, lparam: LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<Found>) };
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(hwnd, &mut buf);
        if n > 0 {
            out.push(Found { hwnd: hwnd.0 as isize, title: String::from_utf16_lossy(&buf[..n as usize]) });
        }
        windows::core::BOOL(1)
    }

    let lower = title.to_lowercase();
    let mut all: Vec<Found> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut all as *mut _ as isize));
    }
    let found = all
        .into_iter()
        .find(|f| f.title.to_lowercase().contains(&lower))
        .ok_or_else(|| format!("没找到标题包含「{title}」的窗口"))?;
    let hwnd = HWND(found.hwnd as *mut _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        use windows::Win32::UI::Input::KeyboardAndMouse::KEYEVENTF_KEYUP;
        // 按一下 Alt 再抢前台：绕过 SetForegroundWindow 的前台锁定限制
        let mut alt = INPUT::default();
        alt.r#type = INPUT_KEYBOARD;
        alt.Anonymous.ki = KEYBDINPUT { wVk: VIRTUAL_KEY(0x12), ..Default::default() };
        let mut alt_up = alt.clone();
        alt_up.Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SendInput(&mut [alt, alt_up], INPUT_SIZE);
        // 重试抢前台并校验：SetForegroundWindow 可能被系统静默拒绝，
        // 不校验的话模型会拿不到焦点的窗口继续打字（输入全部丢失）
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_millis(60));
            let _ = SetForegroundWindow(hwnd);
            std::thread::sleep(std::time::Duration::from_millis(90));
            let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
            if fg.0 == hwnd.0 {
                LAST_ACTIVE_HWND.store(hwnd.0 as u64, std::sync::atomic::Ordering::Relaxed);
                LAST_ACTIVE_PID.store(window_pid(hwnd.0 as isize), std::sync::atomic::Ordering::Relaxed);
                note_activated();
                return Ok(found.title);
            }
        }
        LAST_ACTIVE_HWND.store(0, std::sync::atomic::Ordering::Relaxed);
        LAST_ACTIVE_PID.store(0, std::sync::atomic::Ordering::Relaxed);
        Err("激活窗口失败：Windows 未把该窗口切到前台（焦点校验 3 次未通过）".into())
    }
}
