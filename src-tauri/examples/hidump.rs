/// HID 电量诊断：枚举所有 HID 集合，找出含电池用法的（页 0x06 用法 0x20、页 0x85 用法 0x65），
/// 尝试读取电量值。参考 BatteryHub PollGenericHid
use windows::core::GUID;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W, SETUP_DI_GET_CLASS_DEVS_FLAGS,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid,
    HidD_GetInputReport, HidD_GetPreparsedData, HidD_GetProductString, HidP_GetCaps,
    HidP_GetUsageValue, HidP_GetValueCaps, HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_VALUE_CAPS,
    PHIDP_PREPARSED_DATA, HidP_Feature, HidP_Input,
};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_SHARING_VIOLATION, INVALID_HANDLE_VALUE, STATUS_SUCCESS,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES,
};

fn is_battery_usage(page: u16, usage: u16) -> bool {
    (page == 0x06 && usage == 0x20) || (page == 0x85 && usage == 0x65)
}

fn main() {
    unsafe {
        let hid_guid = HidD_GetHidGuid();
        let di = SetupDiGetClassDevsW(
            Some(&hid_guid),
            None,
            None,
            SETUP_DI_GET_CLASS_DEVS_FLAGS(DIGCF_PRESENT.0 | DIGCF_DEVICEINTERFACE.0),
        )
        .expect("SetupDiGetClassDevsW");

        let mut idx = 0u32;
        loop {
            let mut ifd = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                InterfaceClassGuid: GUID::zeroed(),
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
            // DevicePath 紧跟 cbSize 之后（offset 4）
            let path_ptr = (det as *const u8).add(4) as *const u16;
            let mut plen = 0usize;
            while *path_ptr.add(plen) != 0 {
                plen += 1;
            }
            let path = String::from_utf16_lossy(std::slice::from_raw_parts(path_ptr, plen));
            let low = path.to_lowercase();
            let vid_from_path = |tag: &str| -> u16 {
                let p = low.find(tag).map(|i| i + tag.len()).unwrap_or(0);
                u16::from_str_radix(&low[p..p + 4], 16).unwrap_or(0)
            };

            let h = CreateFileW(
                &windows::core::HSTRING::from(&path),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
            .unwrap_or(INVALID_HANDLE_VALUE);
            let shared_violation =
                h == INVALID_HANDLE_VALUE && GetLastError() == ERROR_SHARING_VIOLATION;

            let mut vid = 0u16;
            let mut pid = 0u16;
            let mut name = String::new();
            let mut caps = HIDP_CAPS::default();
            let mut pp = PHIDP_PREPARSED_DATA(0);

            if h != INVALID_HANDLE_VALUE {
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
                }
                let mut wbuf = [0u16; 127];
                if HidD_GetProductString(h, wbuf.as_mut_ptr().cast(), 254) {
                    let l = wbuf.iter().position(|&c| c == 0).unwrap_or(0);
                    name = String::from_utf16_lossy(&wbuf[..l]);
                }
            } else if shared_violation {
                vid = vid_from_path("vid_");
                pid = vid_from_path("pid_");
            }
            if vid == 0 && pid == 0 {
                continue;
            }
            let mi = low.find("&mi_").map(|i| &low[i + 4..i + 6]).unwrap_or("-");

            println!(
                "{:04X}:{:04X} mi={} usage={:04X}:{:04X} featLen={} inLen={} outLen={} \"{}\"{}",
                vid,
                pid,
                mi,
                caps.UsagePage,
                caps.Usage,
                caps.FeatureReportByteLength,
                caps.InputReportByteLength,
                caps.OutputReportByteLength,
                name,
                if shared_violation { " [独占占用]" } else { "" }
            );

            if h != INVALID_HANDLE_VALUE && pp.0 != 0 {
                for (rtype, label, count, len) in [
                    (HidP_Feature, "feat", caps.NumberFeatureValueCaps, caps.FeatureReportByteLength),
                    (HidP_Input, "in  ", caps.NumberInputValueCaps, caps.InputReportByteLength),
                ] {
                    if count == 0 || len == 0 {
                        continue;
                    }
                    let mut n = count;
                    let mut vc = vec![HIDP_VALUE_CAPS::default(); n as usize];
                    if HidP_GetValueCaps(rtype, vc.as_mut_ptr(), &mut n, pp) != STATUS_SUCCESS {
                        continue;
                    }
                    let mut hit = None;
                    for v in &vc[..n as usize] {
                        let u = if v.IsRange {
                            v.Anonymous.Range.UsageMin
                        } else {
                            v.Anonymous.NotRange.Usage
                        };
                        if is_battery_usage(v.UsagePage, u) {
                            hit = Some((v.UsagePage, u, v.ReportID, v.LogicalMin, v.LogicalMax, v.LinkCollection));
                        }
                    }
                    let Some((page, usage, rid, lmin, lmax, link)) = hit else {
                        println!("    {} 无电池用法", label);
                        continue;
                    };
                    let mut report = vec![0u8; len as usize];
                    report[0] = rid;
                    let got = if rtype == HidP_Feature {
                        HidD_GetFeature(h, report.as_mut_ptr().cast(), len as u32)
                    } else {
                        HidD_GetInputReport(h, report.as_mut_ptr().cast(), len as u32)
                    };
                    if !got {
                        println!("    {} {:04X}:{:04X} rid={} 读取报表失败", label, page, usage, rid);
                        continue;
                    }
                    let mut val = 0u32;
                    let st = HidP_GetUsageValue(
                        rtype,
                        page,
                        Some(link),
                        usage,
                        &mut val,
                        pp,
                        &report,
                    );
                    if st == STATUS_SUCCESS {
                        let pct = if lmax > lmin {
                            ((val as i32 - lmin) * 100 / (lmax - lmin)).clamp(0, 100)
                        } else if val <= 100 {
                            val as i32
                        } else {
                            -1
                        };
                        println!(
                            "    {} {:04X}:{:04X} rid={} raw={} logical={}..{} => {}%",
                            label, page, usage, rid, val, lmin, lmax, pct
                        );
                    } else {
                        println!("    {} {:04X}:{:04X} 取值失败 ntstatus={:#x}", label, page, usage, st.0);
                    }
                }
                HidD_FreePreparsedData(pp);
            }
            if h != INVALID_HANDLE_VALUE {
                let _ = CloseHandle(h);
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(di);
    }
}
