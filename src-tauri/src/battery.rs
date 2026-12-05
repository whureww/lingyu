use serde::Serialize;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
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

/// 蓝牙设备「最后已知电量」缓存：GATT 读取偶发失败时保留旧值，
/// 避免岛体上的设备电量一会消失一会出现。TTL 10 分钟
const BT_CACHE_TTL: Duration = Duration::from_secs(600);
static BT_CACHE: LazyLock<Mutex<Vec<(String, BatteryInfo, Instant)>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));

/// 采集电量：内置电池走 GetSystemPowerStatus，蓝牙设备走 GATT 电池服务
/// （Uncached 实时读），WMI Win32_Battery 作补充兜底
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

    // ---- 蓝牙设备电池（GATT 电池服务实时读，鼠标/键盘/耳机等）----
    out.extend(query_bt_batteries_runtime());

    // ---- WMI Win32_Battery 兜底（BLUETOOTHDEVICE_/HID 电池变体出现在这里）----
    let wmi = query_bluetooth_batteries_wmi(internal_pct);
    for w in wmi {
        // 同名设备 GATT 已读到则跳过，避免重复条目
        if out.iter().any(|b| b.name == w.name) {
            continue;
        }
        out.push(w);
    }

    merge_with_cache(out)
}

/// 把本轮结果与「最后已知电量」缓存合并：本轮没读到的设备保留 10 分钟内的旧值
fn merge_with_cache(fresh: Vec<BatteryInfo>) -> Vec<BatteryInfo> {
    let now = Instant::now();
    let mut cache = BT_CACHE.lock().unwrap();

    for f in &fresh {
        if let Some(slot) = cache.iter_mut().find(|(k, _, _)| *k == f.name) {
            slot.1 = f.clone();
            slot.2 = now;
        } else {
            cache.push((f.name.clone(), f.clone(), now));
        }
    }
    cache.retain(|(_, _, t)| now.duration_since(*t) < BT_CACHE_TTL);

    let mut out = fresh;
    for (k, info, _) in cache.iter() {
        if !out.iter().any(|b| b.name == *k) {
            out.push(info.clone());
        }
    }
    out
}

/// Windows 运行时：枚举已配对蓝牙设备，通过 GATT 电池服务（0x180F/0x2A19）
/// 实时读取电量（Uncached，保证与系统蓝牙设置显示一致）。
/// 设备不支持电量上报时读不到特征值，自动跳过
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
        // WinRT 异步阻塞等待，单设备失败不拖垮整体；服务列表走缓存加速，
        // 电量值用 Uncached 实时读（Cached 会读到过期电量，与系统显示不符）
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
                let Ok(val_op) =
                    ch.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
                else {
                    break;
                };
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

/// WMI 查询兜底：蓝牙 HID 设备以 BLUETOOTHDEVICE_ 前缀出现在 Win32_Battery；
/// 非蓝牙非 ACPI 的条目（如部分整机电池）在 GetSystemPowerStatus 未报告时
/// 归类为内置电池，避免被误当成蓝牙设备显示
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
        // 内置电池（ACPI 标准电池）由 GetSystemPowerStatus 报告，这里跳过
        if id.contains("ACPI") {
            continue;
        }
        if id.contains("BLUETOOTHDEVICE") {
            // 蓝牙 HID 设备电池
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
        } else if internal_pct.is_none() {
            // GetSystemPowerStatus 没报告内置电池时（部分整机 ACPI 电池返回 255），
            // Win32_Battery 里的非蓝牙条目就是整机内置电池（如 mini PC 的电池）
            out.push(BatteryInfo {
                name: r
                    .name
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| "笔记本".into()),
                percentage: r.estimated_charge_remaining.unwrap_or(0).min(100),
                charging: matches!(r.battery_status, Some(s) if (6..=9).contains(&s)),
                is_internal: true,
            });
        }
    }
    out
}
