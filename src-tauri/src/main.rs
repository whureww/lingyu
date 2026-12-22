// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // 仅在安装器启用了应用专用运行时时指定路径，不改变其他应用的 WebView2 设置。
    #[cfg(windows)]
    if let Some(runtime) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("LingYu.WebView2")))
        .filter(|dir| dir.join("use-local").is_file() && dir.join("msedgewebview2.exe").is_file())
    {
        // SAFETY: 此时尚未启动 Tauri 或其他线程。
        unsafe { std::env::set_var("WEBVIEW2_BROWSER_EXECUTABLE_FOLDER", runtime) };
    }
    island_lib::run()
}
