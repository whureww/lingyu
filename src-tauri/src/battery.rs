use serde::Serialize;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryInfo {
    pub name: String,
    pub percentage: u32,
    pub charging: bool,
    /// true=笔记本内置电池，false=蓝牙等无线设备
    pub is_internal: bool,
}

/// 采集电量：笔记本电池走 GetSystemPowerStatus，蓝牙设备走 WMI Win32Battery
#[tauri::command]
pub fn battery_status() -> Vec<BatteryInfo> {
    let mut out = Vec::new();

    // ---- 笔记本内置电池 ----
    unsafe {
        let mut sps = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut sps).is_ok() {
            let pct = sps.BatteryLifePercent as u32; // 0-100，255=未知
            if pct <= 100 {
                // BatteryFlag bit3 (0x08) = Charging；ACLineStatus 1 = 接通电源
                out.push(BatteryInfo {
                    name: "笔记本".into(),
                    percentage: pct,
                    charging: sps.BatteryFlag & 8 != 0 || sps.ACLineStatus == 1,
                    is_internal: true,
                });
            }
        }
    }

    // ---- 蓝牙等无线设备电池（WMI Win32Battery，DeviceID 以 BLUETOOTHDEVICE_ 开头）----
    if let Ok(devs) = query_bluetooth_batteries() {
        out.extend(devs);
    }
    out
}

/// WMI 查询蓝牙设备电池。蓝牙 HID（鼠标/键盘）与部分耳机会在这里上报电量，
/// 不支持的设备不会出现，自动跳过。
fn query_bluetooth_batteries() -> Result<Vec<BatteryInfo>, String> {
    use serde::Deserialize;
    use wmi::{COMLibrary, WMIConnection};

    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct BatteryRow {
        name: Option<String>,
        device_id: Option<String>,
        estimated_charge_remaining: Option<u32>,
        battery_status: Option<u32>,
    }

    let com = COMLibrary::new().map_err(|e| e.to_string())?;
    let con = WMIConnection::new(com).map_err(|e| e.to_string())?;
    let rows: Vec<BatteryRow> = con
        .raw_query(
            "SELECT Name, DeviceID, EstimatedChargeRemaining, BatteryStatus \
             FROM Win32Battery",
        )
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for r in rows {
        let Some(device_id) = r.device_id else {
            continue;
        };
        if !device_id.to_uppercase().starts_with("BLUETOOTHDEVICE") {
            continue;
        }
        let pct = r.estimated_charge_remaining.unwrap_or(0).min(100);
        // BatteryStatus：6-9 = 充电相关状态
        let charging = matches!(r.battery_status, Some(s) if (6..=9).contains(&s));
        out.push(BatteryInfo {
            name: r
                .name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| "蓝牙设备".into()),
            percentage: pct,
            charging,
            is_internal: false,
        });
    }
    Ok(out)
}
