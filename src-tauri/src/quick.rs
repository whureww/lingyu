use serde::Serialize;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};
use winreg::enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE};
use winreg::RegKey;

const PERSONALIZE_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

#[derive(Serialize)]
pub struct VolumeState {
    pub volume: u32,
    pub muted: bool,
}

fn endpoint_volume() -> windows::core::Result<IAudioEndpointVolume> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
    }
}

#[tauri::command]
pub fn get_volume() -> Result<VolumeState, String> {
    let vol = unsafe {
        let v = endpoint_volume().map_err(|e| e.to_string())?;
        VolumeState {
            volume: (v.GetMasterVolumeLevelScalar().unwrap_or(0.0) * 100.0).round() as u32,
            muted: v.GetMute().map(|b| b.as_bool()).unwrap_or(false),
        }
    };
    Ok(vol)
}

#[tauri::command]
pub fn set_volume(level: f32) -> Result<(), String> {
    unsafe {
        let v = endpoint_volume().map_err(|e| e.to_string())?;
        v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null())
            .map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub fn toggle_mute() -> Result<bool, String> {
    unsafe {
        let v = endpoint_volume().map_err(|e| e.to_string())?;
        let muted = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        v.SetMute(!muted, std::ptr::null())
            .map_err(|e| e.to_string())?;
        Ok(!muted)
    }
}

fn is_dark_mode() -> bool {
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    let Ok(key) = hk.open_subkey_with_flags(PERSONALIZE_PATH, KEY_QUERY_VALUE) else {
        return false;
    };
    let light: u32 = key
        .get_value("AppsUseLightTheme")
        .unwrap_or(1);
    light == 0
}

/// 切换系统深色/浅色模式（应用 + 系统），返回切换后是否为深色
#[tauri::command]
pub fn toggle_dark_mode() -> Result<bool, String> {
    let new_dark = !is_dark_mode();
    let light_value: u32 = if new_dark { 0 } else { 1 };
    let hk = RegKey::predef(HKEY_CURRENT_USER);
    let key = hk
        .open_subkey_with_flags(PERSONALIZE_PATH, KEY_SET_VALUE)
        .map_err(|e| e.to_string())?;
    key.set_value("AppsUseLightTheme", &light_value)
        .map_err(|e| e.to_string())?;
    key.set_value("SystemUsesLightTheme", &light_value)
        .map_err(|e| e.to_string())?;

    // 广播系统主题变更，让正在运行的程序即时感知
    unsafe {
        let lparam = windows::core::w!("ImmersiveColorSet");
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            windows::Win32::Foundation::WPARAM(0),
            windows::Win32::Foundation::LPARAM(lparam.0 as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
    Ok(new_dark)
}

/// 读取当前是否为深色模式（前端初始化用）
#[tauri::command]
pub fn get_dark_mode() -> bool {
    is_dark_mode()
}
