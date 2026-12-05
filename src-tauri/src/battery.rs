use serde::Serialize;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatteryInfo {
    pub name: String,
    pub percentage: u32,
    pub charging: bool,
    /// true=笔记本/整机内置电池，false=蓝牙等无线设备
    pub is_internal: bool,
}

/// 采集电量：内置电池走 GetSystemPowerStatus，蓝牙设备走 Windows 运行时
/// BatteryReport（GATT/HID 电量上报），WMI Win32_Battery 作补充兜底
#[tauri::command]
pub async fn battery_status() -> Vec<BatteryInfo> {
    // WinRT 枚举 + WMI 都是耗时阻塞调用，放线程池避免卡主线程
    tauri::async_runtime::spawn_blocking(battery_status_blocking)
        .await
        .unwrap_or_default()
}

fn battery_status_blocking() -> Vec<BatteryInfo> {
    let mut out = Vec::new();

    // ---- 笔记本/整机内置电池 ----
    let mut internal_pct: Option<u32> = None;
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
                internal_pct = Some(pct);
            }
        }
    }

    // ---- 蓝牙设备电池（Windows 运行时 BatteryReport，鼠标/键盘/耳机等）----
    out.extend(query_bt_batteries_runtime());

    // ---- WMI Win32_Battery 兜底（部分设备以 BLUETOOTHDEVICE_/HID 前缀出现在这里）----
    out.extend(query_bluetooth_batteries_wmi(internal_pct));

    out
}

/// Windows 运行时：枚举已配对蓝牙设备，通过 GATT 电池服务（0x180F/0x2A19）
/// 读取电量。设备不支持电量上报时读不到特征值，自动跳过
fn query_bt_batteries_runtime() -> Vec<BatteryInfo> {
    use windows::Devices::Bluetooth::BluetoothCacheMode;
    use windows::Devices::Bluetooth::BluetoothDevice;
    use windows::Devices::Bluetooth::BluetoothLEDevice;
    use windows::Devices::Enumeration::DeviceInformation;
    use windows::Storage::Streams::DataReader;
    use windows::core::GUID;

    const BATTERY_SERVICE: GUID = GUID::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb);
    const BATTERY_LEVEL: GUID = GUID::from_u128(0x00002a19_0000_1000_8000_00805f9b34fb);

    let Ok(selector) = BluetoothDevice::GetDeviceSelectorFromPairingState(true) else {
        return Vec::new();
    };
    let Ok(op) = DeviceInformation::FindAllAsyncAqsFilter(&selector) else {
        return Vec::new();
    };
    let Ok(col) = op.join() else {
        return Vec::new();
    };
    let Ok(size) = col.Size() else {
        return Vec::new();
    };

    let mut out: Vec<BatteryInfo> = Vec::new();
    for i in 0..size {
        let Ok(info) = col.GetAt(i) else { continue };
        let name = info.Name().map(|n| n.to_string()).unwrap_or_default();
        // 设备 ID 形如 "Bluetooth#BluetoothAA:BB:CC:DD:EE:FF-..."，解析出蓝牙地址
        let Some(addr) = mac_from_device_id(&info.Id().map(|s| s.to_string()).unwrap_or_default())
        else {
            continue;
        };
        let Ok(dev_op) = BluetoothLEDevice::FromBluetoothAddressAsync(addr) else { continue };
        // WinRT 异步阻塞等待，单设备失败不拖垮整体；Cached 模式避免逐设备慢速发现
        let Ok(dev) = dev_op.join() else { continue };
        let Ok(svc_op) = dev.GetGattServicesForUuidWithCacheModeAsync(
            BATTERY_SERVICE,
            BluetoothCacheMode::Cached,
        ) else {
            continue;
        };
        let Ok(svc_result) = svc_op.join() else { continue };
        let Ok(services) = svc_result.Services() else { continue };

        let Ok(service_count) = services.Size() else { break };
        for s in 0..service_count {
            let Ok(service) = services.GetAt(s) else { continue };
            let Ok(char_op) = service.GetCharacteristicsAsync() else { break };
            let Ok(char_result) = char_op.join() else { break };
            let Ok(chars) = char_result.Characteristics() else { break };

            let Ok(char_count) = chars.Size() else { break };
            for c in 0..char_count {
                let Ok(ch) = chars.GetAt(c) else { continue };
                if !ch.Uuid().map(|u| u == BATTERY_LEVEL).unwrap_or(false) {
                    continue;
                }
                let Ok(val_op) = ch.ReadValueAsync() else { break };
                let Ok(read) = val_op.join() else { break };
                let Ok(buf) = read.Value() else { break };
                if let Ok(reader) = DataReader::FromBuffer(&buf) {
                    let len = reader.UnconsumedBufferLength().unwrap_or(0) as usize;
                    if len == 0 {
                        break;
                    }
                    let mut bytes = vec![0u8; len];
                    if reader.ReadBytes(&mut bytes).is_ok() {
                        out.push(BatteryInfo {
                            name: if name.trim().is_empty() {
                                "蓝牙设备".into()
                            } else {
                                name.clone()
                            },
                            percentage: (bytes[0] as u32).min(100),
                            charging: false,
                            is_internal: false,
                        });
                    }
                }
                break;
            }
            break;
        }
    }
    out
}

/// 从设备 ID（"Bluetooth#BluetoothAA:BB:CC:DD:EE:FF-..."）解析蓝牙地址
fn mac_from_device_id(id: &str) -> Option<u64> {
    for mark in ["BluetoothLE#BluetoothLE", "Bluetooth#Bluetooth"] {
        if let Some(pos) = id.find(mark) {
            let start = pos + mark.len();
            let seg: String = id[start..].chars().take(17).collect();
            let hex: String = seg.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            if hex.len() == 12 {
                if let Ok(v) = u64::from_str_radix(&hex, 16) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// WMI 查询兜底：蓝牙 HID 设备常以 BLUETOOTHDEVICE_ 前缀出现在 Win32_Battery，
/// 其他非 ACPI 的电池条目（HID 电池变体）也一并纳入。
/// 与内置电池同电量的条目视为同一块电池去重
fn query_bluetooth_batteries_wmi(internal_pct: Option<u32>) -> Vec<BatteryInfo> {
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

    let Ok(com) = COMLibrary::new() else { return Vec::new() };
    let Ok(con) = WMIConnection::new(com) else { return Vec::new() };
    let Ok(rows) = con
        .raw_query::<BatteryRow>(
            "SELECT Name, DeviceID, EstimatedChargeRemaining, BatteryStatus \
             FROM Win32_Battery",
        )
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for r in rows {
        let Some(device_id) = r.device_id else { continue };
        let id = device_id.to_uppercase();
        // 内置电池（ACPI）由 GetSystemPowerStatus 报告，这里跳过；
        // 与内置电池电量相同的条目也视为同一块电池
        if id.contains("ACPI") {
            continue;
        }
        if let Some(pct) = internal_pct {
            if r.estimated_charge_remaining.unwrap_or(0).min(100) == pct {
                continue;
            }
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
    out
}
