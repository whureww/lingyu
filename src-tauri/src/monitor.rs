use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use serde::Serialize;
use sysinfo::{Networks, System};

static SYS: LazyLock<Mutex<System>> = LazyLock::new(|| Mutex::new(System::new_all()));
static NETS: LazyLock<Mutex<Networks>> = LazyLock::new(|| Mutex::new(Networks::new()));
/// (上次采样时刻, 累计接收字节, 累计发送字节)
static NET_PREV: LazyLock<Mutex<Option<(Instant, u64, u64)>>> =
    LazyLock::new(|| Mutex::new(None));

#[derive(Serialize)]
pub struct MonitorStats {
    cpu: f32,
    mem_used_gb: f32,
    mem_total_gb: f32,
    rx_kbps: f32,
    tx_kbps: f32,
    /// 系统盘剩余空间（GB）：团子主动预警磁盘快满
    disk_free_gb: f32,
    disk_total_gb: f32,
}

#[tauri::command]
pub fn get_monitor_stats() -> MonitorStats {
    let mut sys = SYS.lock().unwrap();
    sys.refresh_all();
    let cpu = sys.global_cpu_usage();
    let mem_total = sys.total_memory() as f32 / 1024.0 / 1024.0 / 1024.0;
    let mem_used = sys.used_memory() as f32 / 1024.0 / 1024.0 / 1024.0;
    drop(sys);

    let mut nets = NETS.lock().unwrap();
    nets.refresh(true);
    let mut rx_total = 0u64;
    let mut tx_total = 0u64;
    for (_name, data) in &*nets {
        rx_total += data.total_received();
        tx_total += data.total_transmitted();
    }
    drop(nets);

    let mut prev = NET_PREV.lock().unwrap();
    let (rx_kbps, tx_kbps) = match *prev {
        Some((t, prx, ptx)) => {
            let secs = t.elapsed().as_secs_f32();
            if secs > 0.05 {
                (
                    (rx_total.saturating_sub(prx)) as f32 / secs / 1024.0,
                    (tx_total.saturating_sub(ptx)) as f32 / secs / 1024.0,
                )
            } else {
                (0.0, 0.0)
            }
        }
        None => (0.0, 0.0),
    };
    *prev = Some((Instant::now(), rx_total, tx_total));

    // 系统盘（Windows 所在盘）剩余空间
    let (disk_free_gb, disk_total_gb) = unsafe {
        use windows::core::w;
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let mut free: u64 = 0;
        let mut total: u64 = 0;
        let mut _free: u64 = 0;
        if GetDiskFreeSpaceExW(w!("C:\\"), Some(&mut free), Some(&mut total), Some(&mut _free))
            .is_ok()
        {
            (
                free as f64 / 1024.0 / 1024.0 / 1024.0,
                total as f64 / 1024.0 / 1024.0 / 1024.0,
            )
        } else {
            (0.0, 0.0)
        }
    };

    MonitorStats {
        cpu,
        mem_used_gb: (mem_used * 10.0).round() / 10.0,
        mem_total_gb: (mem_total * 10.0).round() / 10.0,
        rx_kbps: (rx_kbps * 10.0).round() / 10.0,
        tx_kbps: (tx_kbps * 10.0).round() / 10.0,
        disk_free_gb: ((disk_free_gb * 10.0).round() / 10.0) as f32,
        disk_total_gb: ((disk_total_gb * 10.0).round() / 10.0) as f32,
    }
}

/// 系统键鼠空闲毫秒数（供 AI 久坐提醒与使用时长统计使用）
pub fn idle_ms() -> u64 {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe {
        if GetLastInputInfo(&mut info).as_bool() {
            return GetTickCount().saturating_sub(info.dwTime) as u64;
        }
    }
    0
}

/// 系统键鼠空闲毫秒数，用于 AI 久坐提醒
#[tauri::command]
pub fn get_idle_ms() -> u64 {
    idle_ms()
}
