//! 会议模式：检测到会议客户端（腾讯会议 / Zoom / Teams）在前台进程列表时自动进入：
//! 记住原音量并静音 → WASAPI loopback 采集系统声音 → 25 秒一段送硅基流动
//! SenseVoiceSmall 转写 → 会议结束恢复音量，全文交给 LLM 生成会议纪要 → emit meeting-summary。
//! 可在 AI 面板开关；未配置 API Key 时不启用。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};

/// 专用会议客户端进程名（小写，**精确匹配 exe 名**，禁止子串匹配防止误伤）。
/// 钉钉/飞书这类常驻 IM 不算，全程挂着会导致会议模式永远在线
const MEETING_PROCS: [&str; 3] = ["wemeetapp", "zoom", "teams"];

/// 进程名 → 展示名
fn display_name(stem: &str) -> &'static str {
    match stem {
        "wemeetapp" => "腾讯会议",
        "zoom" => "Zoom",
        _ => "Teams",
    }
}

/// 是否真的在会议中：会议客户端进程在跑（exe 名精确匹配）
/// **且该进程有可见顶层窗口**——托盘常驻/后台服务不算（修复：没开会议也误触发）。
/// 返回命中的进程名
fn meeting_alive() -> Option<String> {
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let mut stems: Vec<String> = Vec::new();
    for p in sys.processes().values() {
        let n = p.name().to_string_lossy().to_lowercase();
        let n = n.strip_suffix(".exe").unwrap_or(&n).to_string();
        if MEETING_PROCS.contains(&n.as_str()) {
            stems.push(n);
            continue;
        }
        // 兜底：按 exe 路径的文件名精确匹配
        if let Some(exe) = p.exe() {
            if let Some(s) = exe.file_stem().and_then(|s| s.to_str()) {
                let s = s.to_lowercase();
                if MEETING_PROCS.contains(&s.as_str()) {
                    stems.push(s);
                }
            }
        }
    }
    if stems.is_empty() {
        return None;
    }
    let visible = crate::media::visible_window_apps();
    stems.iter().find(|s| visible.contains(*s)).cloned()
}

static MEETING_ENABLED: AtomicBool = AtomicBool::new(true);
static MEETING_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, serde::Serialize)]
pub struct MeetingStatus {
    pub enabled: bool,
    pub active: bool,
    pub app: String,
    pub transcript_len: usize,
}

static STATE: Mutex<Option<(String, Arc<Mutex<String>>)>> = Mutex::new(None);

#[tauri::command]
pub fn meeting_status() -> MeetingStatus {
    let enabled = MEETING_ENABLED.load(Ordering::Relaxed);
    let active = MEETING_ACTIVE.load(Ordering::Relaxed);
    let guard = STATE.lock().unwrap();
    match &*guard {
        Some((app, tr)) => MeetingStatus {
            enabled,
            active,
            app: app.clone(),
            transcript_len: tr.lock().unwrap().chars().count(),
        },
        None => MeetingStatus {
            enabled,
            active,
            app: String::new(),
            transcript_len: 0,
        },
    }
}

/// AI 面板开关
#[tauri::command]
pub fn meeting_set_enabled(enabled: bool) -> bool {
    MEETING_ENABLED.store(enabled, Ordering::Relaxed);
    enabled
}

/// 采集一段系统声音（约 `secs` 秒）并编码为 16kHz 单声道 WAV
fn capture_segment(secs: u64) -> Result<Vec<u8>, String> {
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioCaptureClient, IAudioClient, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX,
        WAVEFORMATEXTENSIBLE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| e.to_string())?;
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| e.to_string())?;
        let fmt_ptr = client.GetMixFormat().map_err(|e| e.to_string())?;
        let fmt = &*fmt_ptr;
        let sample_rate = fmt.nSamplesPerSec as usize;
        let channels = fmt.nChannels as usize;
        // 混音格式一般是 float32；EXTENSIBLE 时看 SubFormat，否则按 tag 判断
        const GUID_IEEE_FLOAT: windows::core::GUID =
            windows::core::GUID::from_values(3, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
        let is_float = if fmt.wFormatTag == 0xFFFE {
            let ext = &*(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
            // WAVEFORMATEXTENSIBLE 是 packed 结构，SubFormat 需按未对齐方式拷出再比较
            let sub = std::ptr::addr_of!(ext.SubFormat).read_unaligned();
            sub == GUID_IEEE_FLOAT
        } else {
            fmt.wFormatTag == 3 // WAVE_FORMAT_IEEE_FLOAT
        };

        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                2_000_000, // 200ms 缓冲
                0,
                fmt_ptr,
                None,
            )
            .map_err(|e| e.to_string())?;
        let capture: IAudioCaptureClient = client.GetService().map_err(|e| e.to_string())?;
        client.Start().map_err(|e| e.to_string())?;

        // 采集 interleaved 原始样本（f32 归一化后存放）
        let mut samples: Vec<f32> = Vec::with_capacity(sample_rate * channels * secs as usize);
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(120));
            loop {
                let pkt = match capture.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(_) => break,
                };
                if pkt == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }
                let frame_count = frames as usize;
                if is_float {
                    let f32_ptr = data as *const f32;
                    for i in 0..frame_count * channels {
                        samples.push(f32_ptr.add(i).read_unaligned());
                    }
                } else {
                    let i16_ptr = data as *const i16;
                    for i in 0..frame_count * channels {
                        samples.push(i16_ptr.add(i).read_unaligned() as f32 / 32768.0);
                    }
                }
                let _ = capture.ReleaseBuffer(frames);
            }
        }
        let _ = client.Stop();
        let _ = client.Reset();

        if samples.is_empty() {
            return Err("没有采集到音频".into());
        }
        // 下混单声道
        let mono_len = samples.len() / channels;
        let mut mono = Vec::with_capacity(mono_len);
        for f in 0..mono_len {
            let mut sum = 0.0f32;
            for c in 0..channels {
                sum += samples[f * channels + c];
            }
            mono.push(sum / channels as f32);
        }
        // 线性插值重采样到 16kHz
        let target = 16000usize;
        let mut out: Vec<i16> = Vec::with_capacity(mono_len * target / sample_rate.max(1) + 16);
        let ratio = sample_rate as f32 / target as f32;
        let mut pos = 0.0f32;
        while pos < (mono_len - 1) as f32 {
            let i0 = pos as usize;
            let frac = pos - i0 as f32;
            let v = mono[i0] * (1.0 - frac) + mono[i0 + 1] * frac;
            out.push((v.clamp(-1.0, 1.0) * 32767.0) as i16);
            pos += ratio;
        }
        Ok(encode_wav(&out, target))
    }
}

/// 16-bit 单声道 PCM → WAV 字节
fn encode_wav(samples: &[i16], sample_rate: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    let data_len = (samples.len() * 2) as u32;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // 单声道
    out.extend_from_slice(&(sample_rate as u32).to_le_bytes());
    out.extend_from_slice(&((sample_rate * 2) as u32).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// 调硅基流动语音转写（OpenAI 兼容 /audio/transcriptions）
fn transcribe(app: &AppHandle, wav: &[u8]) -> Result<String, String> {
    let cfg = crate::ai::load_config(app);
    if cfg.api_key.is_empty() {
        return Err("未配置 API Key".into());
    }
    let part = reqwest::blocking::multipart::Part::bytes(wav.to_vec())
        .file_name("segment.wav")
        .mime_str("audio/wav")
        .map_err(|e| e.to_string())?;
    let form = reqwest::blocking::multipart::Form::new()
        .text("model", "FunAudioLLM/SenseVoiceSmall")
        .part("file", part);
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post("https://api.siliconflow.cn/v1/audio/transcriptions")
        .bearer_auth(&cfg.api_key)
        .multipart(form)
        .send()
        .map_err(|e| format!("请求失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("转写接口返回 {status}: {}", text.chars().take(200).collect::<String>()));
    }
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(value
        .pointer("/text")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string())
}

/// 会议会话线程：分段采集 → 转写累积；会议窗口消失（连续两次确认）即结束并生成纪要
fn meeting_session(app: AppHandle, app_name: String) {
    MEETING_ACTIVE.store(true, Ordering::Relaxed);
    let transcript = Arc::new(Mutex::new(String::new()));
    *STATE.lock().unwrap() = Some((app_name.clone(), Arc::clone(&transcript)));
    let label = display_name(&app_name);

    // 静音（记住原音量，结束时恢复）
    let saved_volume = crate::quick::get_volume().ok().map(|v| v.volume).unwrap_or(40);
    let _ = crate::quick::set_volume(0.0);
    let _ = app.emit("meeting-start", label);
    eprintln!("会议模式开始：{app_name}，已静音并开始记录");

    let mut end_misses = 0u32;
    loop {
        // 会议窗口消失连续两次（约 6 秒）才判定结束，避免窗口短暂闪烁
        if let Some(name) = meeting_alive() {
            if name != app_name {
                break;
            }
            end_misses = 0;
        } else {
            end_misses += 1;
            if end_misses >= 2 {
                break;
            }
        }
        match capture_segment(25) {
            Ok(wav) => match transcribe(&app, &wav) {
                Ok(text) => {
                    let t = text.trim();
                    if !t.is_empty() {
                        transcript.lock().unwrap().push_str(t);
                        transcript.lock().unwrap().push('\n');
                    }
                }
                Err(e) => {
                    eprintln!("会议转写失败：{e}");
                    std::thread::sleep(Duration::from_secs(10));
                }
            },
            Err(e) => {
                eprintln!("会议采集失败：{e}");
                std::thread::sleep(Duration::from_secs(5));
            }
        }
    }

    // 会议结束
    let _ = crate::quick::set_volume(saved_volume as f32);
    let full = transcript.lock().unwrap().clone();
    *STATE.lock().unwrap() = None;
    MEETING_ACTIVE.store(false, Ordering::Relaxed);
    let _ = app.emit("meeting-end", label);
    eprintln!("会议模式结束：{app_name}，转写 {} 字", full.chars().count());

    // 生成纪要（转写太少就没有生成价值）
    if full.chars().count() < 30 {
        let _ = app.emit(
            "meeting-summary",
            serde_json::json!({ "app": app_name, "summary": "这次会议几乎没有采集到可转写的语音，没有生成纪要哦。" }),
        );
        return;
    }
    match crate::ai::ai_chat(
        app.clone(),
        vec![crate::ai::ChatMsg {
            role: "user".into(),
            content: format!(
                "下面是一场会议的系统语音转写全文（可能包含杂音和转写误差）。请整理成一份简洁的会议纪要，\
                 用中文输出：先是 2~3 句会议概述，然后分点列出主要讨论内容、结论与待办事项（如有）。\n\n{}",
                full.chars().take(12000).collect::<String>()
            ),
        }],
    ) {
        Ok(summary) => {
            let s = summary.trim().to_string();
            let _ = app.emit(
                "meeting-summary",
                serde_json::json!({ "app": label, "summary": if s.is_empty() { "会议结束了，但团子没能生成纪要，转写内容可能太杂啦。" } else { &s } }),
            );
        }
        Err(e) => {
            let _ = app.emit(
                "meeting-summary",
                serde_json::json!({ "app": label, "summary": format!("会议纪要生成失败：{e}") }),
            );
        }
    }
}

/// 3 秒轮询：会议客户端进程存在且有可见窗口、连续确认约 12 秒才进入会话，
/// 防止后台常驻进程或瞬时误判触发（修复：没开会议也误启动会议模式）
pub fn start_meeting_poller(app: AppHandle) {
    std::thread::spawn(move || {
        let mut confirm = 0u32;
        loop {
            std::thread::sleep(Duration::from_secs(3));
            if !MEETING_ENABLED.load(Ordering::Relaxed) || MEETING_ACTIVE.load(Ordering::Relaxed) {
                confirm = 0;
                continue;
            }
            match meeting_alive() {
                Some(_) => {
                    confirm += 1;
                    if confirm >= 4 {
                        confirm = 0;
                        if let Some(name) = meeting_alive() {
                            let handle = app.clone();
                            std::thread::spawn(move || meeting_session(handle, name));
                        }
                    }
                }
                None => confirm = 0,
            }
        }
    });
}
