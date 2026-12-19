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
    let gatt = query_bt_batteries_runtime();
    let gatt_names: Vec<String> = gatt.iter().map(|b| b.name.clone()).collect();
    out.extend(gatt);

    // ---- 经典蓝牙设备电量（AVRCP/HFP，如耳机/音箱）----
    // Windows 把电量存在 BTHENUM 服务节点的设备属性上，与系统蓝牙设置显示同源。
    // 第二个返回值是本轮确认离线的设备名：先从缓存清除，避免断开后残留旧电量
    let (classic, offline) = query_classic_bt_batteries();
    let classic_names: Vec<String> = classic.iter().map(|b| b.name.clone()).collect();
    if !offline.is_empty() {
        BT_CACHE.lock()
            .unwrap()
            .retain(|(k, _, _)| !offline.iter().any(|n| n == k));
    }
    out.extend(classic);

    // ---- WMI Win32_Battery 兜底（BLUETOOTHDEVICE_/HID 电池变体出现在这里）----
    let wmi = query_bluetooth_batteries_wmi(internal_pct);
    let wmi_names: Vec<String> = wmi.iter().map(|b| b.name.clone()).collect();
    for w in wmi {
        // 同名设备 GATT/BTHENUM 已读到则跳过，避免重复条目；离线设备也不兜底
        if out.iter().any(|b| b.name == w.name) || offline.iter().any(|n| *n == w.name) {
            continue;
        }
        out.push(w);
    }

    let mut merged = merge_with_cache(out);

    // ---- 2.4G 无线外设（罗技 HID++ / SONiX 键盘接收器私有协议）----
    // 不进缓存直连上报：设备关机后立即消失，避免残留
    let hid_vendor = query_hid_vendor_batteries();
    let hid_names: Vec<String> = hid_vendor.iter().map(|b| b.name.clone()).collect();
    for v in hid_vendor {
        if !merged.iter().any(|b| b.name == v.name) {
            merged.push(v);
        }
    }

    // 稳定排序：内置电池在前，其余按名字排序——顺序固定，岛体图标位置不跳动
    merged.sort_by(|a, b| {
        b.is_internal.cmp(&a.is_internal).then_with(|| a.name.cmp(&b.name))
    });
    let final_names: Vec<String> = merged.iter().map(|b| b.name.clone()).collect();
    battery_debug_log(&format!(
        "GATT={:?} 经典={:?} 离线={:?} WMI={:?} HID={:?} → 结果={:?}",
        gatt_names, classic_names, offline, wmi_names, hid_names, final_names
    ));
    merged
}

/// 电量诊断日志：%APPDATA%\com.sliy.island\battery_debug.log（>100KB 删重写）
fn battery_debug_log(line: &str) {
    use std::io::Write as _;
    if let Some(dir) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
        let dir = dir.join("com.sliy.island");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("battery_debug.log");
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > 100_000 {
                let _ = std::fs::remove_file(&path);
            }
        }
        let ts = chrono::Local::now().format("%H:%M:%S");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "[{}] {}", ts, line);
        }
    }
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

// ==================== 2.4G 无线外设（接收器私有协议） ====================
// 无线鼠标/键盘通常走 2.4G USB 接收器而非蓝牙，Windows 不为其暴露电量属性。
// 参考BatteryHub 实现两套协议：罗技 HID++（Unifying/Bolt/Lightspeed 接收器）
// 与 SONiX 兼容键盘 dongle（AJAZZ/MCHOSE/EPOMAKER 等大量国产键盘共用）

/// HID 接口采集列表项
#[allow(dead_code)]
#[doc(hidden)]
pub struct HidCollInfo {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub iface: i32,
    pub page: u16,
    pub usage: u16,
    pub in_len: u16,
    pub out_len: u16,
    pub product: String,
}

/// 枚举当前所有 HID 接口采集（独占占用的设备从路径恢复 VID/PID）
#[doc(hidden)]
pub fn enum_hid_collections_debug() -> Vec<HidCollInfo> {
    enum_hid_collections()
}

fn enum_hid_collections() -> Vec<HidCollInfo> {
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
        SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
        SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SETUP_DI_GET_CLASS_DEVS_FLAGS,
    };
    use windows::Win32::Devices::HumanInterfaceDevice::{
        HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetHidGuid, HidD_GetPreparsedData,
        HidD_GetProductString, HidP_GetCaps, HIDD_ATTRIBUTES, HIDP_CAPS,
    };
    use windows::Win32::Foundation::{GetLastError, ERROR_SHARING_VIOLATION, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES,
    };

    let mut out = Vec::new();
    unsafe {
        let hid_guid = HidD_GetHidGuid();
        let Ok(di) = SetupDiGetClassDevsW(
            Some(&hid_guid),
            None,
            None,
            SETUP_DI_GET_CLASS_DEVS_FLAGS(DIGCF_PRESENT.0 | DIGCF_DEVICEINTERFACE.0),
        ) else {
            return out;
        };

        let mut idx = 0u32;
        loop {
            let mut ifd = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                InterfaceClassGuid: windows::core::GUID::zeroed(),
                Flags: 0,
                Reserved: 0,
            };
            if SetupDiEnumDeviceInterfaces(di, None, &hid_guid, idx, &mut ifd).is_err() {
                break;
            }
            idx += 1;

            let mut need = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(di, &ifd, None, 0, Some(&mut need), None);
            if need == 0 {
                continue;
            }
            let mut buf = vec![0u8; need as usize];
            let det = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            *(det as *mut u32) = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(di, &ifd, Some(det), need, None, None).is_err() {
                continue;
            }
            let path_ptr = (det as *const u8).add(4) as *const u16;
            let mut plen = 0usize;
            while *path_ptr.add(plen) != 0 {
                plen += 1;
            }
            let path = String::from_utf16_lossy(std::slice::from_raw_parts(path_ptr, plen));
            let low = path.to_lowercase();
            let from_path = |tag: &str| -> u16 {
                let p = low.find(tag).map(|i| i + tag.len()).unwrap_or(0);
                u16::from_str_radix(&low[p..p + 4], 16).unwrap_or(0)
            };

            let Ok(h) = CreateFileW(
                &windows::core::HSTRING::from(&path),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            ) else {
                // 被厂商软件独占：从路径恢复 VID/PID，无报表信息
                if GetLastError() == ERROR_SHARING_VIOLATION {
                    let (vid, pid) = (from_path("vid_"), from_path("pid_"));
                    if vid != 0 || pid != 0 {
                        out.push(HidCollInfo {
                            path,
                            vid,
                            pid,
                            iface: parse_iface(&low),
                            page: 0,
                            usage: 0,
                            in_len: 0,
                            out_len: 0,
                            product: String::new(),
                        });
                    }
                }
                continue;
            };

            let mut vid = 0u16;
            let mut pid = 0u16;
            let mut caps = HIDP_CAPS::default();
            let mut product = String::new();
            let mut pp = windows::Win32::Devices::HumanInterfaceDevice::PHIDP_PREPARSED_DATA(0);
            let mut a = HIDD_ATTRIBUTES {
                Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32,
                ..Default::default()
            };
            if HidD_GetAttributes(h, &mut a) {
                vid = a.VendorID;
                pid = a.ProductID;
            }
            if HidD_GetPreparsedData(h, &mut pp) {
                let _ = HidP_GetCaps(pp, &mut caps);
                HidD_FreePreparsedData(pp);
            }
            let mut wbuf = [0u16; 127];
            if HidD_GetProductString(h, wbuf.as_mut_ptr().cast(), 254) {
                let l = wbuf.iter().position(|&c| c == 0).unwrap_or(0);
                product = String::from_utf16_lossy(&wbuf[..l]);
            }
            let _ = windows::Win32::Foundation::CloseHandle(h);

            if vid == 0 && pid == 0 {
                continue;
            }
            out.push(HidCollInfo {
                path,
                vid,
                pid,
                iface: parse_iface(&low),
                page: caps.UsagePage,
                usage: caps.Usage,
                in_len: caps.InputReportByteLength,
                out_len: caps.OutputReportByteLength,
                product,
            });
        }
        let _ = SetupDiDestroyDeviceInfoList(di);
    }
    out
}

fn parse_iface(low: &str) -> i32 {
    low.find("&mi_")
        .and_then(|i| i32::from_str_radix(&low[i + 4..i + 6], 16).ok())
        .unwrap_or(-1)
}

/// 打开的 HID 设备句柄（OVERLAPPED 读写带超时，防止设备无响应时阻塞）
#[doc(hidden)]
pub struct HidDev {
    h: windows::Win32::Foundation::HANDLE,
    in_len: usize,
    out_len: usize,
}

impl HidDev {
    #[doc(hidden)]
    pub fn debug_wrap(h: windows::Win32::Foundation::HANDLE, in_len: u16, out_len: u16) -> Self {
        HidDev {
            h,
            in_len: in_len as usize,
            out_len: out_len as usize,
        }
    }

    #[doc(hidden)]
    pub fn debug_open(path: &str, in_len: u16, out_len: u16) -> Option<Self> {
        HidDev::open(path, in_len, out_len)
    }

    /// 发送 feature report（buf 首字节为 report id），长度须等于集合的 feature 长度
    #[doc(hidden)]
    pub fn debug_set_feature(&self, buf: &[u8]) -> bool {
        use windows::Win32::Devices::HumanInterfaceDevice::HidD_SetFeature;
        unsafe { HidD_SetFeature(self.h, buf.as_ptr() as *const _, buf.len() as u32) }
    }

    /// 读取 feature report（返回完整缓冲，首字节为 report id）
    #[doc(hidden)]
    pub fn debug_get_feature(&self, len: usize) -> Option<Vec<u8>> {
        use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetFeature;
        let mut buf = vec![0u8; len];
        if unsafe { HidD_GetFeature(self.h, buf.as_mut_ptr() as *mut _, buf.len() as u32) } {
            Some(buf)
        } else {
            None
        }
    }
    fn open(path: &str, in_len: u16, out_len: u16) -> Option<Self> {
        use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        let h = unsafe {
            CreateFileW(
                &windows::core::HSTRING::from(path),
                (GENERIC_READ.0 | GENERIC_WRITE.0) as u32,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .ok()?;
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        Some(HidDev {
            h,
            in_len: in_len as usize,
            out_len: out_len as usize,
        })
    }

    #[doc(hidden)]
    pub fn flush(&self) {
        use windows::Win32::Devices::HumanInterfaceDevice::HidD_FlushQueue;
        unsafe { HidD_FlushQueue(self.h) };
    }

    #[doc(hidden)]
    pub fn write(&self, buf: &[u8]) -> bool {
        use windows::Win32::Foundation::{GetLastError, ERROR_IO_PENDING, WAIT_OBJECT_0};
        use windows::Win32::Storage::FileSystem::WriteFile;
        use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
        if self.out_len == 0 {
            return false;
        }
        let Ok(ev) = (unsafe { CreateEventW(None, true, false, None) }) else {
            return false;
        };
        let mut ov = OVERLAPPED::default();
        ov.hEvent = ev;
        let started = unsafe { WriteFile(self.h, Some(buf), None, Some(&mut ov)) };
        if started.is_err() && unsafe { GetLastError() } != ERROR_IO_PENDING {
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(ev) };
            return false;
        }
        let w = unsafe { WaitForSingleObject(ev, 500) };
        let mut got = 0u32;
        let ok = if w == WAIT_OBJECT_0 {
            unsafe { GetOverlappedResult(self.h, &ov, &mut got, false).is_ok() }
        } else {
            unsafe { CancelIoEx(self.h, Some(&ov)) };
            unsafe { GetOverlappedResult(self.h, &ov, &mut got, true).is_ok() }
        };
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(ev) };
        ok
    }

    /// 读一条输入报表（完整原始数据，含 report id 字节），超时返回 None
    #[doc(hidden)]
    pub fn read(&self, timeout_ms: u32) -> Option<Vec<u8>> {
        use windows::Win32::Foundation::{GetLastError, ERROR_IO_PENDING, WAIT_OBJECT_0};
        use windows::Win32::Storage::FileSystem::ReadFile;
        use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
        if self.in_len == 0 {
            return None;
        }
        let mut buf = vec![0u8; self.in_len];
        let Ok(ev) = (unsafe { CreateEventW(None, true, false, None) }) else {
            return None;
        };
        let mut ov = OVERLAPPED::default();
        ov.hEvent = ev;
        let started = unsafe { ReadFile(self.h, Some(&mut buf), None, Some(&mut ov)) };
        if started.is_err() && unsafe { GetLastError() } != ERROR_IO_PENDING {
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(ev) };
            return None;
        }
        let w = unsafe { WaitForSingleObject(ev, timeout_ms) };
        let mut got = 0u32;
        let done = if w == WAIT_OBJECT_0 {
            unsafe { GetOverlappedResult(self.h, &ov, &mut got, false).is_ok() }
        } else {
            unsafe { CancelIoEx(self.h, Some(&ov)) };
            // 取消后再等一次：报表可能恰好已完成
            unsafe { GetOverlappedResult(self.h, &ov, &mut got, true).is_ok() }
        };
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(ev) };
        if done && got > 0 {
            buf.truncate(got as usize);
            Some(buf)
        } else {
            None
        }
    }
}

impl Drop for HidDev {
    fn drop(&mut self) {
        unsafe { windows::Win32::Foundation::CloseHandle(self.h) };
    }
}

/// 去掉 report id 0 字节（无编号报表），返回有效负载
fn strip_report_id(raw: &[u8]) -> &[u8] {
    if raw.first() == Some(&0) {
        &raw[1..]
    } else {
        raw
    }
}

/// 名称保证含设备类型关键词（前端据此选图标）
fn ensure_kind_keyword(name: &str, keyword: &str) -> String {
    let n = name.to_lowercase();
    let has = match keyword {
        "鼠标" => n.contains("mouse") || n.contains("mice"),
        "键盘" => n.contains("keyboard") || n.contains("keys"),
        "耳机" => n.contains("headset") || n.contains("headphone"),
        _ => false,
    } || name.contains(keyword);
    if has {
        name.to_string()
    } else {
        format!("{} {}", name, keyword)
    }
}

// ---- SONiX 兼容键盘 dongle：[20 01 00 ... 校验和] → [20 01 00 电量 ...] ----

/// iface < 0：任意接口的厂商采集都接受
const SONIX_DONGLES: &[(u16, u16, i32)] = &[
    (0x05AC, 0x024F, 3),  // AJAZZ AK820 MAX / AULA F108 Pro / MCHOSE（实测 VK99Pro）
    (0x0C45, 0xFEFE, 3),  // AJAZZ AK980 V2
    (0x0C45, 0xFDFD, 3),  // AJAZZ AK820 Pro
    (0x342D, 0xE479, -1), // EPOMAKER P75
    (0x342D, 0xE411, 1),  // RSQ_20055_2.4G
    (0x342D, 0xE489, 2),  // EPOMAKER Galaxy100
    (0x342D, 0xE485, -1), // RK R75
    (0x342D, 0xE4BC, -1), // Redragon Arlokks K742B
    (0x342D, 0xE4C2, -1), // M1 V5 VIA
    (0x342D, 0xE407, -1), // Lucky65V2
    (0x388D, 0x0003, -1), // Lofree Flow2
    (0x0DB0, 0x0CA0, -1), // MSI FORGE TKL W
    (0x36B0, 0x30BD, -1), // Essential75
    (0x342D, 0xE51A, -1), // NUT65
    (0x342D, 0xE487, -1), // RK 2.4G Dongle
    (0x342D, 0xE537, -1), // WEIKAV MAX102
    (0x19F5, 0x3245, -1), // NuPhy Air75V2
    (0x362D, 0xD028, -1), // SKN Qinglong
    (0x362D, 0xD030, -1), // Lemokey Link
    (0x362D, 0xD101, -1), // Wireless Link
    (0x342D, 0xE49F, -1), // Spade65-QMK-2.4GHz
    (0x0DB0, 0x8A8F, -1), // MSI FORGE GK600
    (0x373B, 0x111F, -1), // ATK A87Pro
    (0x55D4, 0x0664, -1), // W-SOFLE
    (0xFFFE, 0x003D, -1), // CM81 Zeno
    (0xFFFE, 0x0047, -1), // Vortex NS75
    (0x373B, 0x1053, -1), // MAD60
    (0x6D66, 0x8888, -1), // Zoom 75
    (0x373B, 0x1151, -1), // ATK A98 Pro
    (0x373B, 0x1193, -1), // REKT Hiro 60
    (0x373B, 0x11FF, -1), // ATK YOGO 75 PRO
    (0x6D66, 0x8572, -1), // Meletrix Zoom64
    (0x36B0, 0x3122, -1), // CIDOO QK104PRO
    (0x342D, 0xE4C5, -1), // M1 V5 VIA 2.4G KB
    (0x342D, 0xE471, -1), // EPOMAKER TIDE 75
    (0x19F5, 0x32F5, -1), // NuPhy Halo75 V2
    (0x36B0, 0x3035, -1), // CIDOO QK61
    (0x36B0, 0x3005, -1), // Linky87
    (0x342D, 0xEA80, -1), // IO Custom 68
    (0x36B0, 0x2003, -1), // wireless 2.4G Dongle
    (0x362D, 0xD107, -1), // JZM5
];

const SONIX_PAYLOAD: usize = 32;

fn sonix_query_level(d: &HidDev) -> Option<u8> {
    let mut req = vec![0u8; 1 + SONIX_PAYLOAD]; // [0] = report id 0
    req[1] = 0x20;
    req[2] = 0x01;
    let sum: u8 = req[1..1 + SONIX_PAYLOAD - 1].iter().sum();
    req[1 + SONIX_PAYLOAD - 1] = sum;
    d.flush();
    if !d.write(&req) {
        return None;
    }
    let end = Instant::now() + Duration::from_millis(500);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let raw = d.read(left.as_millis() as u32)?;
        let p = strip_report_id(&raw);
        if p.len() < 4 {
            continue;
        }
        if p[0] == 0x20 && p[1] == 0x01 && p[2] == 0x00 {
            return Some(p[3]);
        }
    }
}

fn query_sonix_batteries(colls: &[HidCollInfo]) -> Vec<BatteryInfo> {
    let mut out = Vec::new();
    for (vid, pid, iface) in SONIX_DONGLES {
        for c in colls.iter() {
            if c.vid != *vid || c.pid != *pid || c.page != 0xFF60 || c.usage != 0x0061 {
                continue;
            }
            if *iface >= 0 && c.iface != *iface {
                continue;
            }
            if c.in_len != 1 + SONIX_PAYLOAD as u16 || c.out_len != 1 + SONIX_PAYLOAD as u16 {
                continue;
            }
            let Some(dev) = HidDev::open(&c.path, c.in_len, c.out_len) else {
                continue;
            };
            // 2.4G 链路唤醒期间第一条请求可能无应答，重试一次
            let Some(level) = sonix_query_level(&dev).or_else(|| sonix_query_level(&dev)) else {
                continue;
            };
            if !(1..=100).contains(&level) {
                continue; // 0 = 键盘关机/超范围/其他模式
            }
            let mut name = c.product.clone();
            for suf in [" 2.4G", " Wireless Receiver"] {
                if let Some(stripped) = name.strip_suffix(suf) {
                    name = stripped.to_string();
                }
            }
            if name.trim().is_empty() {
                name = "无线键盘".into();
            }
            out.push(BatteryInfo {
                name: ensure_kind_keyword(&name, "键盘"),
                percentage: level as u32,
                charging: false,
                is_internal: false,
            });
            break;
        }
    }
    out
}

// ---- 罗技 HID++ 2.0（Unifying/Bolt/Lightspeed 接收器与直连设备） ----

const HIDPP_SW_ID: u8 = 0x0D;

enum HidppReply {
    Reply(Vec<u8>), // 报文参数（自第 4 字节起）
    Error(u8),      // HID++ 错误码
    Silence,        // 无应答
}

struct HidppDevs {
    short: Option<HidDev>,
    long: Option<HidDev>,
}

impl HidppDevs {
    /// 发送 HID++ 请求并等待匹配应答
    fn request(
        &self,
        idx: u8,
        b2: u8,
        b3: u8,
        params: &[u8],
        force_short: bool,
        timeout_ms: u32,
    ) -> HidppReply {
        let use_long = self.long.is_some() && !force_short;
        if !use_long && self.short.is_none() {
            return HidppReply::Silence;
        }
        let len = if use_long { 20 } else { 7 };
        let mut msg = vec![0u8; len];
        msg[0] = if use_long { 0x11 } else { 0x10 };
        msg[1] = idx;
        msg[2] = b2;
        msg[3] = b3;
        for (i, v) in params.iter().enumerate() {
            if 4 + i < len {
                msg[4 + i] = *v;
            }
        }
        if let Some(d) = &self.long {
            d.flush();
        }
        if let Some(d) = &self.short {
            d.flush();
        }
        let write_dev = if use_long { self.long.as_ref() } else { self.short.as_ref() };
        if !write_dev.map(|d| d.write(&msg)).unwrap_or(false) {
            return HidppReply::Silence;
        }
        let end = Instant::now() + Duration::from_millis(timeout_ms as u64);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return HidppReply::Silence;
            }
            for dev in [&self.long, &self.short].into_iter().flatten() {
                // 15ms 切片轮询两个通道，直到超时
                while let Some(raw) = dev.read(left.as_millis().min(15) as u32) {
                    if raw.len() < 7 || (raw[0] != 0x10 && raw[0] != 0x11) || raw[1] != idx {
                        continue;
                    }
                    if raw[2] == b2 && raw[3] == b3 {
                        return HidppReply::Reply(raw[4..].to_vec());
                    }
                    if (raw[2] == 0xFF || raw[2] == 0x8F) && raw[3] == b2 && raw[4] == b3 {
                        return HidppReply::Error(raw[5]);
                    }
                }
            }
        }
    }

    /// HID++ 2.0 调用：feature + 功能号。应答参数
    fn call(&self, idx: u8, feature: u8, func: u8, params: &[u8]) -> Option<Vec<u8>> {
        match self.request(idx, feature, (func << 4) | HIDPP_SW_ID, params, false, 500) {
            HidppReply::Reply(p) => Some(p),
            _ => None,
        }
    }

    /// 通过根 feature (0x0000) 查询 featureId 的短索引
    fn feature_index(&self, idx: u8, feature_id: u16) -> u8 {
        self.call(idx, 0x00, 0, &[(feature_id >> 8) as u8, feature_id as u8])
            .and_then(|p| p.first().copied())
            .unwrap_or(0)
    }
}

/// 锂电池电压 → 电量（鼠标/键盘通用曲线）
fn li_ion_percent(mv: i32) -> u32 {
    const V: [i32; 13] = [4186, 4067, 3989, 3922, 3859, 3811, 3778, 3751, 3717, 3671, 3646, 3579, 3500];
    const P: [i32; 13] = [100, 90, 80, 70, 60, 50, 40, 30, 20, 10, 5, 2, 0];
    interpolate(mv, &V, &P)
}

fn interpolate(mv: i32, v: &[i32], p: &[i32]) -> u32 {
    if mv >= v[0] {
        return p[0] as u32;
    }
    for i in 1..v.len() {
        if mv >= v[i] {
            let span = (v[i - 1] - v[i]).max(1);
            let pct = p[i] + (p[i - 1] - p[i]) * (mv - v[i]) / span;
            return pct.clamp(0, 100) as u32;
        }
    }
    p[v.len() - 1] as u32
}

/// 统一电池 / 电量状态 / 电压三种 feature 依次尝试
fn read_battery_hidpp20(h: &HidppDevs, idx: u8) -> Option<(u32, bool)> {
    // UNIFIED_BATTERY (0x1004) get_status
    let f = h.feature_index(idx, 0x1004);
    if f != 0 {
        if let Some(p) = h.call(idx, f, 1, &[]) {
            if p.len() >= 3 {
                let (soc, level, st) = (p[0], p[1], p[2]);
                let pct = if (1..=100).contains(&soc) {
                    soc as u32
                } else if level & 8 != 0 {
                    100
                } else if level & 4 != 0 {
                    60
                } else if level & 2 != 0 {
                    20
                } else if level != 0 {
                    5
                } else {
                    0
                };
                if pct > 0 {
                    return Some((pct, st == 1 || st == 2 || st == 3));
                }
            }
        }
    }
    // BATTERY_LEVEL_STATUS (0x1000) get_battery_level_status
    let f = h.feature_index(idx, 0x1000);
    if f != 0 {
        if let Some(r) = h.call(idx, f, 0, &[]) {
            if r.len() >= 3 {
                let (pct, st) = (r[0], r[2]);
                let mut pct = if pct <= 100 { pct as u32 } else { 0 };
                let charging = (1..=4).contains(&st);
                if pct == 0 && st == 3 {
                    pct = 100; // 充电完成显示满电
                }
                if pct > 0 {
                    return Some((pct, charging));
                }
            }
        }
    }
    // BATTERY_VOLTAGE (0x1001) get_battery_info
    let f = h.feature_index(idx, 0x1001);
    if f != 0 {
        if let Some(r) = h.call(idx, f, 0, &[]) {
            if r.len() >= 3 {
                let mv = ((r[0] as i32) << 8) | r[1] as i32;
                let charging = r[2] & 0x80 != 0;
                if mv > 0 {
                    return Some((li_ion_percent(mv), charging));
                }
            }
        }
    }
    None
}

/// 读设备名（DEVICE_NAME 0x0005）与类型
fn read_name_hidpp20(h: &HidppDevs, idx: u8) -> (Option<String>, u8) {
    let f = h.feature_index(idx, 0x0005);
    if f == 0 {
        return (None, 0);
    }
    let mut name = String::new();
    if let Some(r) = h.call(idx, f, 0, &[]) {
        let len = r[0] as usize;
        while name.len() < len {
            let offset = name.len() as u8;
            match h.call(idx, f, 1, &[offset]) {
                Some(chunk) if !chunk.is_empty() => {
                    let before = name.len();
                    for ch in chunk {
                        if name.len() >= len || ch == 0 {
                            break;
                        }
                        name.push(ch as char);
                    }
                    if name.len() == before {
                        break;
                    }
                }
                _ => break,
            }
        }
    }
    let mut kind = 0u8;
    if let Some(r) = h.call(idx, f, 2, &[]) {
        kind = r[0];
    }
    (Some(name), kind)
}

/// HID++ 1.0 老设备：寄存器 0x0D（百分比）或 0x07（1..7 档位）
fn read_battery_hidpp10(h: &HidppDevs, idx: u8) -> Option<(u32, bool)> {
    match h.request(idx, 0x81, 0x0D, &[], true, 500) {
        HidppReply::Reply(p) if p.len() >= 3 && p[0] > 0 && p[0] <= 100 => {
            return Some((p[0] as u32, (0x21..=0x26).contains(&p[2])));
        }
        _ => {}
    }
    match h.request(idx, 0x81, 0x07, &[], true, 500) {
        HidppReply::Reply(p) if p.len() >= 2 && p[0] > 0 => {
            const PCT: [u32; 8] = [0, 5, 10, 20, 35, 50, 75, 100];
            return Some((PCT[(p[0] as usize).min(7)], (0x21..=0x26).contains(&p[1])));
        }
        _ => {}
    }
    None
}

/// 罗技 HID++ 设备分组键（同一物理设备的短/长采集归一组）
fn logitech_group_key(path: &str) -> String {
    let p = path.to_lowercase();
    let parts: Vec<&str> = p.split('#').collect();
    if parts.len() < 3 {
        return p;
    }
    let mut hw = parts[1].to_string();
    let mut inst = parts[2].to_string();
    if let Some(col) = hw.find("&col") {
        hw.truncate(col);
    }
    if let Some(amp) = inst.rfind('&') {
        inst.truncate(amp);
    }
    format!("{}#{}", hw, inst)
}

fn query_logitech_batteries(colls: &[HidCollInfo]) -> Vec<BatteryInfo> {
    let mut out = Vec::new();
    let shorts: Vec<&HidCollInfo> = colls
        .iter()
        .filter(|c| c.vid == 0x046D && c.page == 0xFF00 && c.usage == 0x0001 && c.out_len == 7)
        .collect();
    let longs: Vec<&HidCollInfo> = colls
        .iter()
        .filter(|c| c.vid == 0x046D && c.page == 0xFF00 && c.usage == 0x0002 && c.out_len == 20)
        .collect();
    if shorts.is_empty() && longs.is_empty() {
        return out;
    }

    // 按物理设备分组
    let mut groups: Vec<String> = Vec::new();
    for c in shorts.iter().chain(longs.iter()) {
        let k = logitech_group_key(&c.path);
        if !groups.contains(&k) {
            groups.push(k);
        }
    }
    for key in groups {
        let s = shorts.iter().find(|c| logitech_group_key(&c.path) == key);
        let l = longs.iter().find(|c| logitech_group_key(&c.path) == key);
        let short_dev = s.and_then(|c| HidDev::open(&c.path, c.in_len, c.out_len));
        let long_dev = l.and_then(|c| HidDev::open(&c.path, c.in_len, c.out_len));
        if short_dev.is_none() && long_dev.is_none() {
            continue;
        }
        let hidpp = HidppDevs {
            short: short_dev,
            long: long_dev,
        };
        let product = s.or(l).map(|c| c.product.clone()).unwrap_or_default();
        let is_receiver = product.contains("Receiver");

        // 直连设备（USB 线/蓝牙）ping 0xFF 应答；接收器则探测 1..6 号槽位
        let path = s.or(l).map(|c| c.path.clone()).unwrap_or_default();
        let bluetooth = path.contains("{00001812-") || path.contains("{00001124-");
        let direct = bluetooth
            || (!is_receiver
                && matches!(
                    hidpp.request(0xFF, 0x00, 0x10 | HIDPP_SW_ID, &[0, 0, 0x5A], false, 400),
                    HidppReply::Reply(ref p) if p.len() >= 3 && p[0] >= 2
                ));
        let indices: Vec<u8> = if direct {
            vec![0xFF]
        } else {
            vec![1, 2, 3, 4, 5, 6]
        };

        for idx in indices {
            // 接收器槽位无设备时约 20ms 返回错误，睡醒的设备给 1s 唤醒时间
            let timeout = if idx == 0xFF { 400 } else { 1000 };
            let r = hidpp.request(idx, 0x00, 0x10 | HIDPP_SW_ID, &[0, 0, 0x5A], false, timeout);
            match &r {
                HidppReply::Reply(p) if p.len() >= 3 && p[0] >= 2 => {
                    let (dev_name, kind) = read_name_hidpp20(&hidpp, idx);
                    let mut name = dev_name.unwrap_or_default();
                    if name.is_empty() {
                        name = "罗技无线设备".into();
                    } else if !(name.starts_with("Logitech")
                        || name.starts_with("G ")
                        || name.starts_with("MX")
                        || name.starts_with("罗技"))
                    {
                        name = format!("Logitech {}", name);
                    }
                    let Some((pct, charging)) = read_battery_hidpp20(&hidpp, idx)
                        .or_else(|| read_battery_hidpp10(&hidpp, idx))
                    else {
                        continue;
                    };
                    let name = match kind {
                        0x00 | 0x02 => ensure_kind_keyword(&name, "键盘"),
                        0x03..=0x05 => ensure_kind_keyword(&name, "鼠标"),
                        0x08 => ensure_kind_keyword(&name, "耳机"),
                        _ => name,
                    };
                    out.push(BatteryInfo {
                        name,
                        percentage: pct,
                        charging,
                        is_internal: false,
                    });
                }
                HidppReply::Error(0x01) => {
                    // HID++ 1.0 设备
                    if let Some((pct, charging)) = read_battery_hidpp10(&hidpp, idx) {
                        out.push(BatteryInfo {
                            name: "罗技无线设备".into(),
                            percentage: pct,
                            charging,
                            is_internal: false,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// 汇总 2.4G 接收器外设电量（罗技 HID++ + SONiX 兼容键盘）
fn query_hid_vendor_batteries() -> Vec<BatteryInfo> {
    let colls = enum_hid_collections();
    let mut out = query_logitech_batteries(&colls);
    out.extend(query_sonix_batteries(&colls));
    out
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
