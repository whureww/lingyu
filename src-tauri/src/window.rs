use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::TOP_MARGIN;

/// 将窗口调整为指定逻辑尺寸，并水平居中于当前显示器工作区顶部
/// 工作区 = 屏幕减去任务栏，无论任务栏在上/下/左/右都能避开
pub fn place_top_center(
    window: &tauri::WebviewWindow,
    width: f64,
    height: f64,
) -> tauri::Result<()> {
    let Some(monitor) = window.current_monitor()? else {
        return Ok(());
    };
    let scale = monitor.scale_factor();
    let mon_pos = monitor.position();

    // 默认退化为整个屏幕
    let mut area_x = 0.0;
    let mut area_y = 0.0;
    let mut area_w = monitor.size().width as f64 / scale;

    // 尝试取主显示器工作区（物理像素），失败则维持整屏
    unsafe {
        let mut rect = RECT::default();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut RECT as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        if ok.is_ok() {
            let wx = (rect.left as f64 - mon_pos.x as f64) / scale;
            let wy = (rect.top as f64 - mon_pos.y as f64) / scale;
            let ww = (rect.right - rect.left) as f64 / scale;
            if ww > 0.0 {
                area_x = wx;
                area_y = wy;
                area_w = ww;
            }
        }
    }

    let x = area_x + (area_w - width) / 2.0;
    let y = area_y + TOP_MARGIN;
    window.set_size(LogicalSize::new(width, height))?;
    window.set_position(LogicalPosition::new(x, y))?;
    Ok(())
}

/// 启动时把固定尺寸的主窗口摆到工作区顶部居中，此后不再改变窗口大小
pub fn init_main_window(app: &AppHandle) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    place_top_center(&window, crate::MAIN_W, crate::MAIN_H)
}

/// 桌面歌词窗口：工作区底部居中
pub fn place_bottom_center(
    window: &tauri::WebviewWindow,
    width: f64,
    height: f64,
) -> tauri::Result<()> {
    let Some(monitor) = window.current_monitor()? else {
        return Ok(());
    };
    let scale = monitor.scale_factor();
    let mon_pos = monitor.position();
    let mut area_x = 0.0;
    let mut area_y = 0.0;
    let mut area_w = monitor.size().width as f64 / scale;
    let mut area_h = monitor.size().height as f64 / scale;

    unsafe {
        let mut rect = RECT::default();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut RECT as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        if ok.is_ok() {
            let wx = (rect.left as f64 - mon_pos.x as f64) / scale;
            let wy = (rect.top as f64 - mon_pos.y as f64) / scale;
            let ww = (rect.right - rect.left) as f64 / scale;
            let wh = (rect.bottom - rect.top) as f64 / scale;
            if ww > 0.0 && wh > 0.0 {
                area_x = wx;
                area_y = wy;
                area_w = ww;
                area_h = wh;
            }
        }
    }

    let x = area_x + (area_w - width) / 2.0;
    let y = area_y + area_h - height - 24.0;
    window.set_size(LogicalSize::new(width, height))?;
    window.set_position(LogicalPosition::new(x, y))?;
    Ok(())
}
