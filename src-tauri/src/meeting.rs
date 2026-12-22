//! 会议模式：确认入会后才静音并采集系统声音，25 秒一段送云端转写。
//! 检测线程独立控制启停与音量恢复，不受转写请求耗时影响。

mod detection;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

struct Session {
    label: &'static str,
    saved_volume: Option<f32>,
    transcript_len: AtomicUsize,
    stopped: AtomicBool,
    cancelled: AtomicBool,
}

struct MeetingState {
    enabled: bool,
    presence: detection::Presence,
    session: Option<Arc<Session>>,
}

static STATE: LazyLock<Mutex<MeetingState>> = LazyLock::new(|| {
    Mutex::new(MeetingState {
        enabled: true,
        presence: detection::Presence::default(),
        session: None,
    })
});

#[derive(Clone, serde::Serialize)]
pub struct MeetingStatus {
    pub enabled: bool,
    pub active: bool,
    pub app: String,
    pub transcript_len: usize,
}

#[tauri::command]
pub fn meeting_status() -> MeetingStatus {
    let state = STATE.lock().unwrap();
    let session = state.session.as_ref();
    MeetingStatus {
        enabled: state.enabled,
        active: session.is_some(),
        app: session.map_or("", |s| s.label).to_string(),
        transcript_len: session.map_or(0, |s| s.transcript_len.load(Ordering::Relaxed)),
    }
}

#[tauri::command]
pub fn meeting_set_enabled(app: AppHandle, enabled: bool) -> bool {
    let mut state = STATE.lock().unwrap();
    state.enabled = enabled;
    if !enabled {
        state.stop(&app, true);
    }
    enabled
}

impl MeetingState {
    fn start(&mut self, app: &AppHandle, label: &'static str) {
        // get_volume 返回百分数，set_volume 接受 0..=1。读不到原值时不改音量。
        let saved_volume = crate::quick::get_volume().ok().and_then(|v| {
            crate::quick::set_volume(0.0).ok()?;
            Some(v.volume as f32 / 100.0)
        });
        let session = Arc::new(Session {
            label,
            saved_volume,
            transcript_len: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        });
        self.session = Some(Arc::clone(&session));
        let _ = app.emit("meeting-start", label);
        let handle = app.clone();
        std::thread::spawn(move || {
            let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            record(handle, session);
            if initialized {
                unsafe { CoUninitialize() };
            }
        });
    }

    fn stop(&mut self, app: &AppHandle, cancel: bool) {
        self.presence = detection::Presence::default();
        let Some(session) = self.session.take() else {
            return;
        };
        session.cancelled.store(cancel, Ordering::Release);
        session.stopped.store(true, Ordering::Release);
        if let Some(level) = session.saved_volume {
            // 保留用户在会中手动调高的音量。
            if crate::quick::get_volume().is_ok_and(|v| v.volume == 0) {
                let _ = crate::quick::set_volume(level);
            }
        }
        let _ = app.emit(
            "meeting-end",
            serde_json::json!({
                "app": session.label, "cancelled": cancel,
            }),
        );
    }
}

/// 采集一段系统声音（约 `secs` 秒）并编码为 16kHz 单声道 WAV
fn capture_segment(secs: u64, stopped: &AtomicBool) -> Result<Vec<u8>, String> {
    use windows::Win32::Media::Audio::{
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient,
        IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEXTENSIBLE, eConsole, eRender,
    };
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};

    unsafe {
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
        const GUID_IEEE_FLOAT: windows::core::GUID = windows::core::GUID::from_values(
            3,
            0x0000,
            0x0010,
            [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71],
        );
        let is_float = if fmt.wFormatTag == 0xFFFE {
            let ext = &*(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
            // WAVEFORMATEXTENSIBLE 是 packed 结构，SubFormat 需按未对齐方式拷出再比较
            let sub = std::ptr::addr_of!(ext.SubFormat).read_unaligned();
            sub == GUID_IEEE_FLOAT
        } else {
            fmt.wFormatTag == 3 // WAVE_FORMAT_IEEE_FLOAT
        };

        let initialized = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            2_000_000, // 200ms 缓冲
            0,
            fmt_ptr,
            None,
        );
        CoTaskMemFree(Some(fmt_ptr.cast()));
        initialized.map_err(|e| e.to_string())?;
        let capture: IAudioCaptureClient = client.GetService().map_err(|e| e.to_string())?;
        client.Start().map_err(|e| e.to_string())?;

        // 采集 interleaved 原始样本（f32 归一化后存放）
        let mut samples: Vec<f32> = Vec::with_capacity(sample_rate * channels * secs as usize);
        let deadline = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < deadline && !stopped.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(120));
            while !stopped.load(Ordering::Acquire) {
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
                if data.is_null()
                    || flags & windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT.0 as u32
                        != 0
                {
                    samples.resize(samples.len() + frame_count * channels, 0.0);
                } else if is_float {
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
        return Err(format!(
            "转写接口返回 {status}: {}",
            text.chars().take(200).collect::<String>()
        ));
    }
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(value
        .pointer("/text")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string())
}

/// 每次会议持有独立停止信号，前一次转写返回时不会影响下一次会议。
fn record(app: AppHandle, session: Arc<Session>) {
    let label = session.label;
    let mut full = String::new();
    while !session.stopped.load(Ordering::Acquire) {
        let wav = match capture_segment(25, &session.stopped) {
            Ok(wav) => wav,
            Err(e) => {
                if session.stopped.load(Ordering::Acquire) {
                    break;
                }
                eprintln!("会议采集失败：{e}");
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        // 正常散会转写最后一小段，手动关闭则丢弃尚未发送的音频。
        if session.cancelled.load(Ordering::Acquire) {
            return;
        }
        match transcribe(&app, &wav) {
            Ok(text) => {
                let t = text.trim();
                if !t.is_empty() {
                    full.push_str(t);
                    full.push('\n');
                    session
                        .transcript_len
                        .fetch_add(t.chars().count() + 1, Ordering::Relaxed);
                }
            }
            Err(e) => {
                eprintln!("会议转写失败：{e}");
                std::thread::sleep(Duration::from_secs(10));
            }
        }
    }
    if session.cancelled.load(Ordering::Acquire) {
        return;
    }

    // 生成纪要（转写太少就没有生成价值）
    if full.chars().count() < 30 {
        let _ = app.emit(
            "meeting-summary",
            serde_json::json!({ "app": label, "summary": "这次会议几乎没有采集到可转写的语音，没有生成纪要哦。" }),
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

/// 采集或网络转写期间继续每 3 秒确认一次；缺少转写配置时不触发静音和采集。
pub fn start_meeting_poller(app: AppHandle) {
    std::thread::spawn(move || {
        if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
            return;
        }
        loop {
            std::thread::sleep(Duration::from_secs(3));
            if !STATE.lock().unwrap().enabled {
                continue;
            }
            if crate::ai::load_config(&app).api_key.trim().is_empty() {
                STATE.lock().unwrap().stop(&app, true);
                continue;
            }
            let sample = detection::detect();
            let mut state = STATE.lock().unwrap();
            if !state.enabled {
                continue;
            }
            let active = state.presence.update(sample, Instant::now());
            match (active, state.session.is_some()) {
                (Some(call), false) => state.start(&app, call.label),
                (None, true) => state.stop(&app, false),
                _ => {}
            }
        }
    });
}
