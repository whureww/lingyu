//! 锁屏/解锁监听：注册 Windows 会话通知（WTS），锁屏 = 主人离开的准确信号
//! （比键鼠空闲检测可靠得多），解锁 = 主人回来。
//! 独立线程创建隐藏消息窗口接收 WM_WTSSESSION_CHANGE，转发事件给前端

use std::sync::OnceLock;

use tauri::{AppHandle, Emitter};
use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW, MSG,
};

static APP_H: OnceLock<AppHandle> = OnceLock::new();

/// WM_WTSSESSION_CHANGE（crate 未导出的常量）与 wParam 会话事件码
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_LOCK_CODE: usize = 0x7;
const WTS_SESSION_UNLOCK_CODE: usize = 0x8;

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_WTSSESSION_CHANGE {
        if let Some(app) = APP_H.get() {
            if wp.0 == WTS_SESSION_LOCK_CODE {
                let _ = app.emit("session-lock", ());
            } else if wp.0 == WTS_SESSION_UNLOCK_CODE {
                let _ = app.emit("session-unlock", ());
            }
        }
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

pub fn start_session_watcher(app: AppHandle) {
    let _ = APP_H.set(app);
    std::thread::spawn(move || unsafe {
        let class_name = w!("LingYuSessionWnd");
        let hmodule = GetModuleHandleW(None).unwrap_or_default();
        let hinstance = HINSTANCE(hmodule.0);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            lpszClassName: class_name,
            hInstance: hinstance,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return;
        }
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        ) else {
            return;
        };
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, Some(HWND::default()), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}
