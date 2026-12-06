/// SONiX 协议探针：对 05AC:024F mi=3 FF60:0061 采集发送电量查询并打印全部原始应答
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

fn main() {
    unsafe {
        let h = CreateFileW(
            &windows::core::HSTRING::from(r"\\?\HID#VID_05AC&PID_024F&MI_03#8&65A313E&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"),
            (GENERIC_READ.0 | GENERIC_WRITE.0) as u32,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED,
            None,
        );
        // 路径实例序号可能变化：枚举方式兜底
        let h = match h {
            Ok(h) => h,
            Err(e) => {
                println!("直接打开失败: {e}，改用枚举");
                let path = find_path();
                let Some(path) = path else {
                    println!("未找到 05AC:024F mi=3 FF60 采集");
                    return;
                };
                println!("枚举路径: {path}");
                match CreateFileW(
                    &windows::core::HSTRING::from(&path),
                    (GENERIC_READ.0 | GENERIC_WRITE.0) as u32,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    None,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        println!("打开失败: {e}");
                        return;
                    }
                }
            }
        };
        if h == INVALID_HANDLE_VALUE {
            println!("句柄无效");
            return;
        }
        let dev = island_lib::battery::HidDev::debug_wrap(h, 33, 33);

        // 找 mi=04 的 65 字节通道
        let path65 = find_path_of(4);
        let dev65 = path65.and_then(|p| {
            println!("mi=04 路径: {p}");
            island_lib::battery::HidDev::debug_open(&p, 65, 65)
        });

        for round in 0..2 {
            println!("---- 第 {} 轮 ----", round + 1);
            if let Some(ref d65) = dev65 {
                // 把 vkhub 的 feature 命令改为输出报表写 mi=04，观察应答差异
                // F7 = 查 24G 状态（应答 s[1]=键盘电量 s[2]=鼠标电量 s[6]=设备类型）
                // F6 0A = 切键盘通道；encodeCmd(8F,Bit7) = GetNormalID
                let mut f7 = vec![0u8; 65];
                f7[1] = 0xF7;
                println!("输出 F7...");
                d65.flush();
                if d65.write(&f7) {
                    drain(d65, 800, "out-F7");
                }
                let mut f6 = vec![0u8; 65];
                f6[1] = 0xF6;
                f6[2] = 0x0A;
                println!("输出 F6-0A...");
                d65.flush();
                if d65.write(&f6) {
                    drain(d65, 800, "out-F6");
                }
                let mut nc = vec![0u8; 65];
                nc[1] = 0x8F;
                let sum: u8 = nc[1..8].iter().fold(0u8, |a, b| a.wrapping_add(*b));
                nc[8] = 255u8.wrapping_sub(sum); // encodeCmd Bit7: 校验和放 [7]，此处偏移 +1（report id）
                println!("输出 8F(GetNormalID)...");
                d65.flush();
                if d65.write(&nc) {
                    drain(d65, 800, "out-8F");
                }
            }
        }
    }
}

fn find_path() -> Option<String> {
    // 简单枚举：借 island_lib 的枚举器
    let colls = island_lib::battery::enum_hid_collections_debug();
    colls.into_iter()
        .find(|c| c.vid == 0x05AC && c.pid == 0x024F && c.iface == 3 && c.page == 0xFF60)
        .map(|c| c.path)
}

fn find_path_of(iface: i32) -> Option<String> {
    let colls = island_lib::battery::enum_hid_collections_debug();
    colls.into_iter()
        .find(|c| c.vid == 0x05AC && c.pid == 0x024F && c.iface == iface && c.page == 0xFF60)
        .map(|c| c.path)
}

/// 通用收包：在 deadline 内打印所有应答，返回是否收到过
fn drain(dev: &island_lib::battery::HidDev, ms: u64, tag: &str) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    let mut got = false;
    while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
        match dev.read(left.as_millis() as u32) {
            Some(raw) => {
                got = true;
                println!("{} 应答({}B): {:02X?}", tag, raw.len(), raw);
            }
            None => break,
        }
    }
    if !got {
        println!("{} 无应答", tag);
    }
    got
}

fn probe_sonix(dev: &island_lib::battery::HidDev, _round: usize) {
    let mut req = vec![0u8; 33];
    req[1] = 0x20;
    req[2] = 0x01;
    req[32] = req[1..32].iter().sum();
    println!("SONiX33 请求: {:02X?}", &req[..8]);
    dev.flush();
    if dev.write(&req) {
        drain(dev, 800, "SONiX33");
    } else {
        println!("SONiX33 写入失败");
    }
}

fn probe_via(dev: &island_lib::battery::HidDev) {
    let mut req = vec![0u8; 33];
    req[1] = 0x01;
    req[2] = 0xB2;
    println!("VIA33-B2 请求: {:02X?}", &req[..8]);
    dev.flush();
    if dev.write(&req) {
        drain(dev, 600, "VIA33-B2");
    } else {
        println!("VIA33-B2 写入失败");
    }
}

fn probe_via65(dev: &island_lib::battery::HidDev) {
    let mut req = vec![0u8; 65];
    req[1] = 0x01;
    req[2] = 0xB2;
    println!("VIA65-B2 请求: {:02X?}", &req[..8]);
    dev.flush();
    if dev.write(&req) {
        drain(dev, 600, "VIA65-B2");
    } else {
        println!("VIA65-B2 写入失败");
    }
}

/// keychron Query 帧：payload[0]=cmd [2]=0x81 [3]=sub [63]=0xA1-校验和，64 字节 + report id
fn probe_keychron(dev: &island_lib::battery::HidDev) {
    for (cmd, sub, tag) in [(0xB2u8, 0x01u8, "KC-B2"), (0xA7, 0x31, "KC-A7"), (0x08, 0x01, "KC-08")] {
        let mut payload = vec![0u8; 64];
        payload[0] = cmd;
        payload[2] = 0x81;
        payload[3] = sub;
        let sum: u8 = payload[..63].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        payload[63] = 0xA1u8.wrapping_sub(sum);
        let mut req = vec![0u8];
        req.extend_from_slice(&payload);
        println!("{} 请求: {:02X?}", tag, &req[..8]);
        dev.flush();
        if dev.write(&req) {
            drain(dev, 600, tag);
        } else {
            println!("{} 写入失败", tag);
        }
    }
}

/// VIA 通用通道帧（channel, cmd）
fn probe_via65_cmd(dev: &island_lib::battery::HidDev, ch: u8, cmd: u8, tag: &str) {
    let mut req = vec![0u8; 65];
    req[1] = ch;
    req[2] = cmd;
    println!("{} 请求: {:02X?}", tag, &req[..8]);
    dev.flush();
    if dev.write(&req) {
        drain(dev, 600, tag);
    } else {
        println!("{} 写入失败", tag);
    }
}

/// VIA 自定义通道：[0F 01 value_id] 读值，对比不同 value_id 的应答差异
fn probe_via65_custom(dev: &island_lib::battery::HidDev, value_id: u8) {
    let mut req = vec![0u8; 65];
    req[1] = 0x0F;
    req[2] = 0x01;
    req[3] = value_id;
    println!("VIA65-custom-{:02X} 请求", value_id);
    dev.flush();
    if dev.write(&req) {
        drain(dev, 400, &format!("VIA65-custom-{:02X}", value_id));
    } else {
        println!("VIA65-custom-{:02X} 写入失败", value_id);
    }
}

fn probe_sonix65(dev: &island_lib::battery::HidDev) {
    let mut req = vec![0u8; 65];
    req[1] = 0x20;
    req[2] = 0x01;
    req[64] = req[1..64].iter().sum();
    println!("SONiX65 请求: {:02X?}", &req[..8]);
    dev.flush();
    if dev.write(&req) {
        drain(dev, 600, "SONiX65");
    } else {
        println!("SONiX65 写入失败");
    }
}
