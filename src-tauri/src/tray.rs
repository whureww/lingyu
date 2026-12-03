use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};
use tauri_plugin_autostart::ManagerExt;

pub fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let toggle = MenuItem::with_id(app, "toggle", "显示 / 隐藏灵屿", true, None::<&str>)?;
    // 初始文字按真实状态显示，避免重启程序后菜单永远显示「关」
    let autostart_text = if app.autolaunch().is_enabled().unwrap_or(false) {
        "开机自启：开"
    } else {
        "开机自启：关"
    };
    let autostart = MenuItem::with_id(app, "autostart", autostart_text, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle, &autostart, &quit])?;
    let autostart_item = autostart.clone();

    TrayIconBuilder::with_id("island-tray")
        .icon(app.default_window_icon().expect("no default icon").clone())
        .tooltip("灵屿")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "toggle" => toggle_window(app),
            "autostart" => {
                let enabled = !app.autolaunch().is_enabled().unwrap_or(false);
                crate::commands::set_autostart(app, enabled);
                let _ = autostart_item.set_text(if enabled {
                    "开机自启：开"
                } else {
                    "开机自启：关"
                });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

pub fn toggle_window(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    if win.is_visible().unwrap_or(false) {
        let _ = win.hide();
    } else {
        let _ = win.show();
        let _ = win.set_focus();
    }
}
