//! 只在同一客户端同时存在通话窗口和活动播放会话时才确认入会。
//! 不打开麦克风，也不依赖麦克风是否静音。

use std::time::{Duration, Instant};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use windows::Win32::Foundation::HWND;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, PropertyConditionFlags_IgnoreCase, TreeScope_Descendants,
    UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
    UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId, UIA_NamePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowTextW};
use windows::core::{Interface, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Call {
    pub label: &'static str,
    pid: u32,
    window: isize,
}

fn client_name(exe: &str) -> Option<&'static str> {
    let lower = exe.to_ascii_lowercase();
    match lower.strip_suffix(".exe").unwrap_or(&lower) {
        "wemeetapp" => Some("腾讯会议"),
        "zoom" => Some("Zoom"),
        "teams" | "ms-teams" => Some("Teams"),
        _ => None,
    }
}

/// 与采集端使用同一个播放设备。只读取会话状态，不采集音频。
fn playing_pids() -> Result<Vec<u32>> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        Ok((0..sessions.GetCount()?)
            .filter_map(|i| {
                let session = sessions.GetSession(i).ok()?;
                if session.GetState().ok()? != AudioSessionStateActive {
                    return None;
                }
                session
                    .cast::<IAudioSessionControl2>()
                    .ok()?
                    .GetProcessId()
                    .ok()
            })
            .collect())
    }
}

/// Teams 等会把音频交给子进程。只接受该窗口进程或其直属进程树中的播放会话。
fn owns_audio(sys: &System, pid: u32, audio_pid: u32) -> bool {
    let mut current = Pid::from_u32(audio_pid);
    for _ in 0..8 {
        if current.as_u32() == pid {
            return true;
        }
        let Some(parent) = sys.process(current).and_then(|p| p.parent()) else {
            break;
        };
        current = parent;
    }
    false
}

/// 仅查询会议客户端窗口内可用的通话按钮，不用聊天文本、日程或窗口标题里的“会议”二字判定。
fn has_hangup_button(hwnd: HWND) -> Result<bool> {
    unsafe {
        let ui: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_ALL)?;
        ui.SetConnectionTimeout(500)?;
        ui.SetTransactionTimeout(500)?;
        let root = ui.ElementFromHandle(hwnd)?;
        let button = ui.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0),
        )?;
        let enabled = ui.CreatePropertyCondition(UIA_IsEnabledPropertyId, &VARIANT::from(true))?;
        let visible =
            ui.CreatePropertyCondition(UIA_IsOffscreenPropertyId, &VARIANT::from(false))?;
        let mut hangup = ui
            .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from("hangup-button"))?;
        for name in [
            "离开会议",
            "结束会议",
            "挂断",
            "離開會議",
            "結束會議",
            "掛斷",
            "Leave meeting",
            "End meeting",
            "Hang up",
            "End call",
        ] {
            let named = ui.CreatePropertyConditionEx(
                UIA_NamePropertyId,
                &VARIANT::from(name),
                PropertyConditionFlags_IgnoreCase,
            )?;
            hangup = ui.CreateOrCondition(&hangup, &named)?;
        }
        let condition = ui.CreateAndCondition(
            &ui.CreateAndCondition(&button, &enabled)?,
            &ui.CreateAndCondition(&visible, &hangup)?,
        )?;
        Ok(root.FindFirst(TreeScope_Descendants, &condition).is_ok())
    }
}

fn in_call(label: &str, title: &str, class: &str, has_hangup: impl FnOnce() -> bool) -> bool {
    let title = title.trim().to_lowercase();
    if title.is_empty()
        || [
            "加入会议",
            "加入會議",
            "来电",
            "來電",
            "邀请你",
            "邀請你",
            "等候",
            "等待",
            "会前",
            "會前",
            "预览",
            "預覽",
            "设置",
            "設定",
            "测试音频",
            "測試音訊",
            "会议已结束",
            "會議已結束",
            "预约会议",
            "預約會議",
            "会议详情",
            "會議詳情",
            "登录",
            "登入",
            "join meeting",
            "join a meeting",
            "incoming call",
            "invitation",
            "ringing",
            "waiting",
            "lobby",
            "preview",
            "settings",
            "test audio",
            "meeting ended",
            "meeting details",
            "sign in",
        ]
        .iter()
        .any(|s| title.contains(s))
    {
        return false;
    }
    // 部分原生客户端会自动隐藏工具栏，只接受专用会中窗口或明确的通话状态。
    let status = title.rsplit(" - ").next().unwrap_or_default();
    (label == "Zoom" && class == "ZPContentViewWndClass")
        || matches!(
            status,
            "会议中" | "會議中" | "通话中" | "通話中" | "in a meeting" | "in a call"
        )
        || has_hangup()
}

pub(super) fn detect() -> Option<Call> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    if !sys
        .processes()
        .values()
        .any(|p| client_name(&p.name().to_string_lossy()).is_some())
    {
        return None;
    }
    let playing = playing_pids().ok()?;
    if playing.is_empty() {
        return None;
    }
    crate::media::visible_windows()
        .into_iter()
        .find_map(|(hwnd, pid)| {
            let process = sys.process(Pid::from_u32(pid))?;
            let label = client_name(&process.name().to_string_lossy())?;
            if !playing.iter().any(|&owner| owns_audio(&sys, pid, owner)) {
                return None;
            }
            let mut title = [0u16; 512];
            let mut class = [0u16; 128];
            let n = unsafe { GetWindowTextW(hwnd, &mut title) }.max(0) as usize;
            let m = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
            in_call(
                label,
                &String::from_utf16_lossy(&title[..n]),
                &String::from_utf16_lossy(&class[..m]),
                || has_hangup_button(hwnd).unwrap_or(false),
            )
            .then_some(Call {
                label,
                pid,
                window: hwnd.0 as isize,
            })
        })
}

/// 连续 12 秒为同一个进程、同一个会中窗口才开始。会中允许丢失一次信号。
#[derive(Default)]
pub(super) struct Presence {
    pending: Option<(Call, Instant, Instant)>,
    active: Option<Call>,
    missed: bool,
}

impl Presence {
    pub fn update(&mut self, sample: Option<Call>, now: Instant) -> Option<Call> {
        if let Some(active) = self.active {
            if sample == Some(active) {
                self.missed = false;
            } else if !self.missed {
                self.missed = true;
            } else {
                *self = Self::default();
            }
        } else if let Some(call) = sample {
            let (prev, since, last) = self.pending.get_or_insert((call, now, now));
            // 睡眠/挂起期间没有采样，不应把这段时间计入连续确认。
            if call != *prev || now.duration_since(*last) > Duration::from_secs(6) {
                self.pending = Some((call, now, now));
            } else if now.duration_since(*since) >= Duration::from_secs(12) {
                self.pending = None;
                self.active = Some(call);
            } else {
                *last = now;
            }
        } else {
            self.pending = None;
        }
        self.active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALL: Call = Call {
        label: "Teams",
        pid: 1,
        window: 11,
    };

    #[test]
    fn only_exact_client_processes() {
        assert_eq!(client_name("WeMeetApp.EXE"), Some("腾讯会议"));
        assert_eq!(client_name("Zoom.exe"), Some("Zoom"));
        assert_eq!(client_name("ms-teams.exe"), Some("Teams"));
        for exe in [
            "ZoomIt.exe",
            "TeamsUpdater.exe",
            "msedgewebview2.exe",
            "WeMeetApp.exe.bak",
        ] {
            assert_eq!(client_name(exe), None);
        }
    }

    #[test]
    fn idle_clients_and_calendar_do_not_count_even_when_playing_audio() {
        for (label, title) in [
            ("腾讯会议", "腾讯会议"),
            ("Zoom", "Zoom Workplace"),
            ("Zoom", "Zoom Meeting"),
            ("Teams", "Chat | Microsoft Teams"),
            ("Teams", "周例会 - Microsoft Teams"),
            ("Teams", "Calendar | Meeting with Chris | Microsoft Teams"),
        ] {
            assert!(!in_call(label, title, "", || false), "{title}");
        }
    }

    #[test]
    fn reject_prejoin_settings_and_finished_windows_before_inspecting_controls() {
        for title in [
            "加入会议 - 腾讯会议",
            "Zoom Meeting - Waiting Room",
            "Incoming call | Teams",
            "邀请你参加会议",
            "Teams | Lobby",
            "音频设置",
            "會議已結束",
            "Zoom Meeting Preview",
            "会议详情",
            "Sign in",
        ] {
            assert!(
                !in_call("Zoom", title, "ZPContentViewWndClass", || panic!()),
                "{title}"
            );
        }
    }

    #[test]
    fn accept_dedicated_window_status_or_hangup_button() {
        assert!(in_call("Zoom", "Design", "ZPContentViewWndClass", || false));
        assert!(in_call("腾讯会议", "腾讯会议 - 会议中", "", || false));
        assert!(in_call("Teams", "Design | Microsoft Teams", "", || true));
        assert!(!in_call("Teams", "Zoom Meeting", "", || false));
    }

    #[test]
    fn unrelated_audio_is_ignored() {
        let sys = System::new();
        assert!(owns_audio(&sys, 42, 42));
        assert!(!owns_audio(&sys, 42, 99));
    }

    #[test]
    fn switching_window_process_or_losing_signal_restarts_confirmation() {
        for replacement in [
            Some(Call { window: 22, ..CALL }),
            Some(Call { pid: 2, ..CALL }),
            None,
        ] {
            let mut presence = Presence::default();
            let start = Instant::now();
            for i in 0..=8 {
                let sample = if i == 4 { replacement } else { Some(CALL) };
                assert_eq!(
                    presence.update(sample, start + Duration::from_secs(i * 3)),
                    None
                );
            }
        }
    }

    #[test]
    fn stable_for_twelve_seconds_and_two_misses_to_end() {
        let mut presence = Presence::default();
        let start = Instant::now();
        let mut tick = |sec, call| presence.update(call, start + Duration::from_secs(sec));
        assert_eq!(tick(0, Some(CALL)), None);
        // 挂起 60 秒，唤醒后必须重新确认。
        for sec in [60, 63, 66, 69] {
            assert_eq!(tick(sec, Some(CALL)), None);
        }
        assert_eq!(tick(72, Some(CALL)), Some(CALL));
        assert_eq!(tick(75, None), Some(CALL));
        assert_eq!(tick(78, Some(CALL)), Some(CALL));
        assert_eq!(tick(81, None), Some(CALL));
        assert_eq!(tick(84, None), None);
        assert_eq!(tick(87, Some(CALL)), None);
    }
}
