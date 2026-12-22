use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use tauri::{Emitter, Manager};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// 岛屿形态：0=收起 1=展开 2=卡片视图 3=全屏圆点，由前端 set_island_mode 命令同步
pub static ISLAND_MODE: AtomicU8 = AtomicU8::new(0);
pub const TINY: u8 = 3;

/// 副媒体挂件是否可见（compact 模式下岛体右侧），由前端 set_secondary_visible 命令同步
pub static SEC_PENDANT_VISIBLE: AtomicU8 = AtomicU8::new(0);

/// 挂件可交互区宽度（逻辑像素）：14px 间距 + 48px 挂件
const PENDANT_EXTRA_W: f64 = 62.0;

/// 各形态下岛体在窗口内的位置与尺寸（逻辑像素），与前端 CSS 保持一致
const ISLAND_W: [f64; 3] = [380.0, 640.0, 460.0];
const ISLAND_H: [f64; 3] = [48.0, 400.0, 380.0];
const DOT_RADIUS: f64 = 20.0;

fn inside_island(mode: u8, x: f64, y: f64, pendant: bool) -> bool {
    let dx = x - crate::MAIN_W / 2.0;
    let dy = y - crate::TOP_MARGIN;
    if mode == TINY {
        return dx * dx + (dy - DOT_RADIUS).powi(2) <= DOT_RADIUS.powi(2);
    }
    let half = ISLAND_W[mode as usize] / 2.0;
    let extra = if mode == 0 && pendant { PENDANT_EXTRA_W } else { 0.0 };
    dx >= -half && dx <= half + extra && dy >= 0.0 && dy <= ISLAND_H[mode as usize]
}

#[test]
fn tiny_hotspot_is_a_centered_circle_even_with_secondary_media() {
    assert!(inside_island(TINY, 320.0, 32.0, true));
    for (x, y) in [(300.0, 32.0), (340.0, 32.0), (320.0, 12.0), (320.0, 52.0)] {
        assert!(inside_island(TINY, x, y, false));
    }
    for (x, y) in [(300.0, 12.0), (339.0, 51.0), (341.0, 32.0), (520.0, 32.0)] {
        assert!(!inside_island(TINY, x, y, true));
        assert!(inside_island(0, x, y, true));
    }
}

/// 离开判定需要连续采样次数（50ms/次），防止边界抖动
const LEAVE_STREAK: u32 = 3;

/// 同步副媒体挂件可见性（挂件在岛体外，可见时需扩展非穿透热区）
#[tauri::command]
pub fn set_secondary_visible(visible: bool) {
    SEC_PENDANT_VISIBLE.store(visible as u8, Ordering::Relaxed);
}

/// 热区线程：轮询光标位置，动态切换鼠标穿透，并向前端发送进入/离开事件
pub fn start_hotspot(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        let Some(win) = app.get_webview_window("main") else {
            return;
        };
        let mut prev_inside = false;
        let mut outside_streak = 0u32;
        let mut ignored = false;
        let mut lyrics_ignored = false;

        loop {
            std::thread::sleep(Duration::from_millis(50));
            let mode = ISLAND_MODE.load(Ordering::Relaxed);
            let Ok(scale) = win.scale_factor() else {
                continue;
            };
            let Ok(pos) = win.outer_position() else {
                continue;
            };
            let mut pt = POINT::default();
            let Ok(_) = (unsafe { GetCursorPos(&mut pt) }) else {
                continue;
            };

            let cx = pt.x as f64;
            let cy = pt.y as f64;
            let inside = inside_island(
                mode,
                (cx - pos.x as f64) / scale,
                (cy - pos.y as f64) / scale,
                SEC_PENDANT_VISIBLE.load(Ordering::Relaxed) == 1,
            );

            if inside {
                outside_streak = 0;
                if !prev_inside {
                    prev_inside = true;
                    let _ = app.emit("island-mouse-enter", ());
                }
            } else {
                if prev_inside {
                    outside_streak += 1;
                    if mode == TINY || outside_streak >= LEAVE_STREAK {
                        prev_inside = false;
                        let _ = app.emit("island-mouse-leave", ());
                    }
                }
            }

            // 岛体外区域鼠标穿透，不挡桌面点击
            let want_ignore = !prev_inside;
            if want_ignore != ignored {
                if win.set_ignore_cursor_events(want_ignore).is_ok() {
                    ignored = want_ignore;
                }
            }

            // 桌面歌词窗口同样处理：光标在外则穿透，进入可拖动/关闭
            if let Some(lw) = app.get_webview_window("lyrics") {
                if lw.is_visible().unwrap_or(false) {
                    let inside_l = match (lw.outer_position(), lw.outer_size()) {
                        (Ok(p), Ok(s)) => {
                            let lx = p.x as f64;
                            let ly = p.y as f64;
                            let lw_w = s.width as f64;
                            let lw_h = s.height as f64;
                            cx >= lx && cx <= lx + lw_w && cy >= ly && cy <= ly + lw_h
                        }
                        _ => false,
                    };
                    let want = !inside_l;
                    if want != lyrics_ignored {
                        if lw.set_ignore_cursor_events(want).is_ok() {
                            lyrics_ignored = want;
                        }
                    }
                }
            }
        }
    });
}
