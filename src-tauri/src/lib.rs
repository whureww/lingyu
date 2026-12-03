use tauri::Emitter;

mod adb;
mod agent;
mod ai;
mod battery;
mod capture;
mod clipboard;
mod commands;
mod hotspot;
mod lyrics;
mod media;
mod monitor;
mod phone_sync;
mod quick;
mod quick_apps;
mod tray;
mod weather;
mod window;

/// 主窗口固定尺寸（逻辑像素），三种岛形态都在这个窗口内渲染，避免 WebView2 缩放闪烁
pub const MAIN_W: f64 = 640.0;
pub const MAIN_H: f64 = 440.0;
/// 前端布局顶部留白，与 island.css 中 #app padding-top 保持一致
pub const TOP_MARGIN: f64 = 12.0;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_shortcuts(["ctrl+alt+s", "ctrl+alt+i", "ctrl+alt+v"])
                .expect("注册全局快捷键失败")
                .with_handler(|app, shortcut, event| {
                    use tauri::Manager;

                    if event.state() != tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        return;
                    }
                    match shortcut.into_string().as_str() {
                        // 全局截图：唤起岛并自动截屏
                        "ctrl+alt+s" => {
                            if let Some(win) = app.get_webview_window("main") {
                                let _ = win.show();
                            }
                            let _ = app.emit("shortcut-screenshot", ());
                        }
                        // 剪贴板历史
                        "ctrl+alt+v" => {
                            if let Some(win) = app.get_webview_window("main") {
                                let _ = win.show();
                            }
                            let _ = app.emit("shortcut-clipboard", ());
                        }
                        // 显示 / 隐藏岛
                        "ctrl+alt+i" => tray::toggle_window(app),
                        _ => {}
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::set_island_mode,
            commands::autostart_status,
            commands::autostart_toggle,
            clipboard::get_clipboard_history,
            clipboard::copy_clipboard_text,
            monitor::get_monitor_stats,
            monitor::get_idle_ms,
            quick::get_volume,
            quick::set_volume,
            quick::toggle_mute,
            quick::toggle_dark_mode,
            quick::get_dark_mode,
            capture::take_screenshot,
            capture::open_path,
            capture::start_recording,
            capture::stop_recording,
            adb::phone_tools_status,
            adb::phone_devices,
            adb::phone_start_mirror,
            adb::phone_stop_mirror,
            adb::phone_start_camera,
            adb::phone_wireless_enable,
            adb::phone_wireless_connect,
            adb::phone_list_dir,
            adb::phone_pull_file,
            adb::phone_delete_remote,
            adb::open_url,
            adb::phone_install_tools,
            lyrics::lyrics_fetch,
            commands::toggle_desktop_lyrics,
            quick_apps::get_quick_apps,
            quick_apps::add_quick_app,
            quick_apps::remove_quick_app,
            quick_apps::launch_quick_app,
            media::media_toggle_play,
            media::media_next,
            media::media_prev,
            media::media_swap,
            hotspot::set_secondary_visible,
            battery::battery_status,
            phone_sync::phone_server_info,
            phone_sync::phone_refresh_code,
            phone_sync::phone_status,
            phone_sync::phone_history,
            phone_sync::phone_clear_history,
            phone_sync::phone_unpair,
            phone_sync::phone_send_text,
            ai::ai_get_config,
            ai::ai_save_config,
            ai::ai_chat,
            ai::ai_read_file,
            agent::ai_agent_send,
            agent::ai_agent_approve,
            weather::weather_get_city,
            weather::weather_save_city,
            weather::weather_fetch
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            window::init_main_window(&handle)?;
            tray::create_tray(&handle)?;
            clipboard::start_poller(handle.clone());
            hotspot::start_hotspot(handle.clone());
            media::start_poller(handle.clone());
            phone_sync::start_server(handle.clone());
            weather::start_location_warmup(handle.clone());
            commands::autostart_selfheal(&handle);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
