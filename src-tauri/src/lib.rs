use tauri::Emitter;

mod adb;
mod agent;
mod ai;
pub mod battery;
mod capture;
mod clipboard;
mod commands;
mod fullscreen;
mod hotspot;
mod lyrics;
mod media;
mod meeting;
mod monitor;
mod notify;
mod pet;
mod phone_sync;
mod quick;
mod quick_apps;
mod reminder;
mod rules;
mod session;
mod skills;
mod tray;
mod updater;
mod watcher;
mod weather;
mod window;

/// 主窗口固定尺寸（逻辑像素），三种岛形态都在这个窗口内渲染，避免 WebView2 缩放闪烁
pub const MAIN_W: f64 = 640.0;
pub const MAIN_H: f64 = 440.0;
/// 前端布局顶部留白，与 island.css 中 #app padding-top 保持一致
pub const TOP_MARGIN: f64 = 12.0;

/// 全局 panic 钩子：release 构建配置 panic=abort，任何线程 panic 都会静默闪退。
/// 把 panic 内容、代码位置、线程名追加写入 %APPDATA%\com.sliy.island\panic.log，
/// 用户复现闪退后即可凭日志定位
fn install_panic_logger() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| info.payload().downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| format!("{:?}", info.payload()));
        let msg = format!(
            "panic: {}\r\n  at: {}\r\n  thread: {}\r\n",
            payload,
            info.location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown>".into()),
            std::thread::current().name().unwrap_or("unnamed"),
        );
        eprintln!("{}", msg);
        if let Some(dir) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
            let dir = dir.join("com.sliy.island");
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join("panic.log");
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                use std::io::Write;
                let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
                let _ = writeln!(f, "[{}] {}", ts, msg);
            }
        }
        default_hook(info);
    }));
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_panic_logger();
    tauri::Builder::default()
        // 程序禁止多开：必须第一个注册。第二个实例启动时，已有实例在这里收到回调
        // （把岛唤回前台），新实例随即自动退出
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            use tauri::Manager;
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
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
                        // 划词唤起：模拟 Ctrl+C 抓取选中文本，发给前端让团子解读
                        "ctrl+alt+q" => {
                            if let Some(text) = crate::clipboard::copy_selection_text() {
                                let _ = app.emit("clip-ask", text);
                            }
                        }
                        _ => {}
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::set_island_mode,
            commands::autostart_status,
            commands::autostart_toggle,
            commands::toggle_island_visible,
            commands::quit_app,
            updater::check_update,
            updater::download_update,
            updater::install_update,
            clipboard::get_clipboard_history,
            clipboard::copy_clipboard_text,
            monitor::get_monitor_stats,
            monitor::get_idle_ms,
            fullscreen::usage_today,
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
            adb::phone_push_file,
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
            pet::pet_memory_list,
            pet::pet_memory_clear,
            pet::pet_last_inject_at,
            pet::pet_log_write,
            pet::chat_apps_running,
            reminder::reminder_list,
            reminder::reminder_remove,
            rules::rule_list,
            rules::rule_remove,
            meeting::meeting_status,
            meeting::meeting_set_enabled,
            skills::skill_list,
            skills::skill_remove,
            watcher::watcher_list,
            watcher::watcher_remove,
            notify::pet_notify_status,
            weather::weather_get_city,
            weather::weather_save_city,
            weather::weather_fetch
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            // 全局快捷键逐个注册：某个热键被其它软件占用时只跳过该键，
            // 不能让整个应用起不来（之前 with_shortcuts+expect 会直接 panic）
            {
                use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
                for sc in ["ctrl+alt+s", "ctrl+alt+i", "ctrl+alt+v", "ctrl+alt+q"] {
                    match sc.parse::<Shortcut>() {
                        Ok(s) => {
                            if let Err(e) = handle.global_shortcut().register(s) {
                                eprintln!("全局快捷键 {sc} 注册失败（可能被其它软件占用）: {e}");
                            }
                        }
                        Err(e) => eprintln!("全局快捷键 {sc} 解析失败: {e}"),
                    }
                }
            }
            window::init_main_window(&handle)?;
            tray::create_tray(&handle)?;
            clipboard::start_poller(handle.clone());
            hotspot::start_hotspot(handle.clone());
            media::start_poller(handle.clone());
            fullscreen::start_fullscreen_poller(handle.clone());
            meeting::start_meeting_poller(handle.clone());
            session::start_session_watcher(handle.clone());
            reminder::start_reminder_poller(handle.clone());
            watcher::start_watcher_poller(handle.clone());
            phone_sync::start_server(handle.clone());
            weather::start_location_warmup(handle.clone());
            notify::start_notify_poller(handle.clone());
            commands::autostart_selfheal(&handle);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
