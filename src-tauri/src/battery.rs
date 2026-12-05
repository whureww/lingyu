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

pub fn battery_status_blocking() -> Vec<BatteryInfo> {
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

    // ---- 经典蓝牙设备电量（AVRCP/HFP，如耳机/音箱）----
    // Windows 把电量存在 BTHENUM 服务节点的设备属性上，与系统蓝牙设置显示同源。
    // 第二个返回值是本轮确认离线的设备名：先从缓存清除，避免断开后残留旧电量
    let (classic, offline) = query_classic_bt_batteries();
    if !offline.is_empty() {
        BT_CACHE.lock()
            .unwrap()
            .retain(|(k, _, _)| !offline.iter().any(|n| n == k));
    }
    out.extend(classic);

    // ---- WMI Win32_Battery 兜底（BLUETOOTHDEVICE_/HID 电池变体出现在这里）----
    let wmi = query_bluetooth_batteries_wmi(internal_pct);
    for w in wmi {
        // 同名设备 GATT/BTHENUM 已读到则跳过，避免重复条目；离线设备也不兜底
        if out.iter().any(|b| b.name == w.name) || offline.iter().any(|n| *n == w.name) {
            continue;
        }
        out.push(w);
    }

    merge_with_cache(out)
}

/// 经典蓝牙（BTHENUM）电量：Windows 把 AVRCP/HFP 读到的电量写在每个服务节点的
/// 设备属性 {104EA319-6EE2-4701-BD47-8DDBF425BBE5},2（BYTE 百分比）上，
/// 与系统蓝牙设置显示同源。主节点（BTHENUM\DEV_<mac>）提供名称与在线状态。
/// 方案参考 BatteryHub（Wireless-Device-Battery-Monitor）
fn query_classic_bt_batteries() -> (Vec<BatteryInfo>, Vec<String>) {
    use std::collections::BTreeMap;
    use windows::Win32::Devices::Properties::DEVPROPTYPE;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_PropertyW, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
        SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, DIGCF_ALLCLASSES, DIGCF_PRESENT,
        SP_DEVINFO_DATA, SETUP_DI_GET_CLASS_DEVS_FLAGS,
    };
    use windows::Win32::Foundation::DEVPROPKEY;
    use windows::core::GUID;

    const BT_BATTERY: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5),
        pid: 2,
    };
    const IS_CONNECTED: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29),
        pid: 15,
    };
    const FRIENDLY_NAME: DEVPROPKEY = DEVPROPKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    const TYPE_BYTE: DEVPROPTYPE = DEVPROPTYPE(3);
    const TYPE_BOOLEAN: DEVPROPTYPE = DEVPROPTYPE(0x11); // 17
    const TYPE_STRING: DEVPROPTYPE = DEVPROPTYPE(0x12); // 18

    // SetupDiGetDevicePropertyW 在部分系统上对 DEVPROPKEY 查询返回 ERROR_NOT_FOUND
    // （PowerShell 的 Get-PnpDeviceProperty 用的 CM 接口却能读到），故走 CfgMgr32
    fn byte_prop(devinst: u32, key: &DEVPROPKEY) -> Option<u8> {
        let mut ptype = DEVPROPTYPE(0);
        let mut val = 0u8;
        let mut size = 1u32;
        unsafe {
            CM_Get_DevNode_PropertyW(devinst, key, &mut ptype, Some(&mut val), &mut size, 0);
        }
        (ptype == TYPE_BYTE && size == 1).then_some(val)
    }

    fn bool_prop(devinst: u32, key: &DEVPROPKEY) -> Option<bool> {
        let mut ptype = DEVPROPTYPE(0);
        let mut val = 0u8;
        let mut size = 1u32;
        unsafe {
            CM_Get_DevNode_PropertyW(devinst, key, &mut ptype, Some(&mut val), &mut size, 0);
        }
        (ptype == TYPE_BOOLEAN && size == 1).then(|| val != 0)
    }

    fn string_prop(devinst: u32, key: &DEVPROPKEY) -> Option<String> {
        let mut ptype = DEVPROPTYPE(0);
        let mut wbuf = [0u16; 256];
        let mut size = 512u32;
        unsafe {
            CM_Get_DevNode_PropertyW(
                devinst,
                key,
                &mut ptype,
                Some(wbuf.as_mut_ptr().cast::<u8>()),
                &mut size,
                0,
            );
        }
        if ptype != TYPE_STRING || size == 0 {
            return None;
        }
        let wlen = (size as usize) / 2;
        let len = wbuf[..wlen.min(256)].iter().position(|&c| c == 0).unwrap_or(wlen.min(256));
        Some(String::from_utf16_lossy(&wbuf[..len]))
    }

    /// 从实例 ID 提取蓝牙地址：主节点 "bthenum\dev_<12hex>\..."，
    /// 服务节点 "...&0&<12hex>_c00000000"
    fn mac_of(instance: &str) -> Option<u64> {
        let l = instance.to_lowercase();
        let hex12 = |seg: &str| -> Option<u64> {
            if seg.len() == 12 && seg.chars().all(|c| c.is_ascii_hexdigit()) {
                u64::from_str_radix(seg, 16).ok()
            } else {
                None
            }
        };
        if let Some(pos) = l.find("\\dev_") {
            if let Some(v) = hex12(&l[pos + 5..pos + 17]) {
                return Some(v);
            }
        }
        let idx = l.rfind("_c00000000")?;
        let before = &l[..idx];
        let tail: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_hexdigit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let start = tail.len().saturating_sub(12);
        hex12(&tail[start..])
    }

    /// 去掉 Windows 在蓝牙服务节点上附加的配置文件后缀
    fn clean_name(n: &str) -> String {
        for suf in [
            " Hands-Free AG",
            " Hands-Free",
            " Avrcp 传输",
            " Avrcp Transport",
            " Stereo",
            " Audio Gateway",
        ] {
            if let Some(stripped) = n.strip_suffix(suf) {
                return stripped.to_string();
            }
        }
        n.to_string()
    }

    unsafe {
        let di = match SetupDiGetClassDevsW(
            None,
            None,
            None,
            SETUP_DI_GET_CLASS_DEVS_FLAGS(DIGCF_ALLCLASSES.0 | DIGCF_PRESENT.0),
        ) {
            Ok(h) => h,
            Err(_) => return (Vec::new(), Vec::new()),
        };

        struct Node {
            name: Option<String>,
            pct: Option<u32>,
            connected: Option<bool>,
            is_main: bool,
        }
        let mut devs: BTreeMap<u64, Node> = BTreeMap::new();

        let mut index = 0u32;
        loop {
            let mut dd = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ClassGuid: GUID::zeroed(),
                DevInst: 0,
                Reserved: 0,
            };
            if SetupDiEnumDeviceInfo(di, index, &mut dd).is_err() {
                break;
            }
            index += 1;

            let mut idbuf = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(di, &dd, Some(&mut idbuf), None).is_err() {
                continue;
            }
            let len = idbuf.iter().position(|&c| c == 0).unwrap_or(512);
            let instance = String::from_utf16_lossy(&idbuf[..len]);
            let low = instance.to_lowercase();
            if !(low.starts_with("bthenum") || low.starts_with("bthle")) {
                continue;
            }
            let Some(mac) = mac_of(&instance) else { continue };
            let is_main = low.contains("\\dev_");

            let name = string_prop(dd.DevInst, &FRIENDLY_NAME).map(|n| clean_name(&n));
            let pct = byte_prop(dd.DevInst, &BT_BATTERY).map(|v| v as u32);
            let connected = bool_prop(dd.DevInst, &IS_CONNECTED);

            let node = devs.entry(mac).or_insert(Node {
                name: None,
                pct: None,
                connected: None,
                is_main: false,
            });
            if is_main || node.name.as_deref().map(|n| n.is_empty()).unwrap_or(true) {
                if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
                    node.name = Some(n);
                }
            }
            if node.pct.is_none() {
                node.pct = pct;
            }
            if is_main || node.connected.is_none() {
                if connected.is_some() {
                    node.connected = connected;
                }
            }
            if is_main {
                node.is_main = true;
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(di);

        let mut out = Vec::new();
        let mut offline: Vec<String> = Vec::new();
        for (mac, node) in devs {
            // 确认离线的设备：返回给调用方，让缓存层立即清除，岛体不再残留
            if node.connected == Some(false) {
                if let Some(n) = node.name.as_deref().filter(|n| !n.trim().is_empty()) {
                    offline.push(n.to_string());
                }
            }
            // 主节点在线状态优先；完全离线的设备不显示
            let connected = node.connected.unwrap_or(false);
            if !connected {
                continue;
            }
            // Windows 对从未收到过电量的设备会填 0，跳过
            let Some(pct) = node.pct.filter(|p| (1..=100).contains(p)) else {
                continue;
            };
            let name = node
                .name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| format!("蓝牙设备 {:012X}", mac));
            out.push(BatteryInfo {
                name,
                percentage: pct,
                charging: false,
                is_internal: false,
            });
        }
        (out, offline)
    }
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
