//! 官网只发布签名的标准版元数据。客户端自行构造同源地址，绝不执行前端传入的路径。
use reqwest::{StatusCode, blocking::Client, header::CACHE_CONTROL, redirect::Policy};
use ring::{digest, signature};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

const BASE: &str = "https://www.island.sliyin.cn/downloads";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const KEY: &[u8] = include_bytes!("update-public.bin");
const MAX_MANIFEST: u64 = 16384;
static READY: Mutex<Option<Release>> = Mutex::new(None);
static BUSY: Mutex<()> = Mutex::new(());

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    version: String,
    size: u64,
    sha256: String,
    notes: String,
    signature: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    has_update: bool,
    version: String,
    size: u64,
    notes: String,
}

fn version(v: &str) -> Result<[u32; 3], String> {
    let mut nums = [0; 3];
    let mut parts = v.split('.');
    let err = "更新版本号无效";
    for n in &mut nums {
        let part = parts.next().ok_or(err)?;
        *n = part.parse::<u32>().map_err(|_| err)?;
        if part != n.to_string() {
            return Err(err.into());
        }
    }
    if parts.next().is_some() || nums[1] > 10 || nums[2] > 10 {
        return Err(err.into());
    }
    Ok(nums)
}

fn decode_hex<const N: usize>(s: &str) -> Result<[u8; N], String> {
    if s.len() != 2 * N || !s.is_ascii() {
        return Err("更新校验数据无效".into());
    }
    let mut out = [0u8; N];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| "更新校验数据格式无效")?;
    }
    Ok(out)
}

impl Release {
    fn message(&self) -> String {
        format!(
            "LingYu-windows-x64-standard-v1\n{}\n{}\n{}\n{}",
            self.version, self.size, self.sha256, self.notes
        )
    }
    fn validate(&self, key: &[u8]) -> Result<(), String> {
        version(&self.version)?;
        if !(1_048_576..=100 * 1024 * 1024).contains(&self.size) || self.notes.len() > 8192 {
            return Err("更新清单信息不完整或标准版大小异常".into());
        }
        decode_hex::<32>(&self.sha256)?;
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, key)
            .verify(
                self.message().as_bytes(),
                &decode_hex::<64>(&self.signature)?,
            )
            .map_err(|_| "更新清单签名无效，已停止更新".into())
    }
    fn requested(&self, wanted: &str) -> Result<(), String> {
        if wanted != self.version || version(&self.version)? <= version(CURRENT)? {
            return Err("版本已变化，请重新检查更新".into());
        }
        Ok(())
    }
    fn filename(&self) -> String {
        format!("LingYu-{}-standard-setup.exe", self.version)
    }
}

fn client() -> Result<Client, String> {
    Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("LingYu/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "无法初始化更新服务".into())
}

fn latest(c: &Client) -> Result<Release, String> {
    let response = c
        .get(format!("{BASE}/latest.json"))
        .header(CACHE_CONTROL, "no-cache")
        .timeout(Duration::from_secs(15))
        .send()
        .map_err(|_| "无法连接灵屿官网")?;
    if response.status() != StatusCode::OK {
        return Err(format!("官网检查失败（{}）", response.status()));
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "读取更新信息失败")?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err("更新清单过大".into());
    }
    let release: Release = serde_json::from_slice(&bytes).map_err(|_| "无法解析更新清单")?;
    release.validate(KEY)?;
    Ok(release)
}

#[tauri::command]
pub async fn check_update() -> Result<UpdateCheck, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let r = latest(&client()?)?;
        Ok(UpdateCheck {
            has_update: version(&r.version)? > version(CURRENT)?,
            version: r.version,
            notes: r.notes,
            size: r.size,
        })
    })
    .await
    .map_err(|_| "检查更新任务失败")?
}

fn folder(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|p| p.join("update"))
        .map_err(|_| "无法获取更新目录".into())
}

// 同一套流式校验既用于下载写入，也在提权安装前重新读取磁盘执行。
fn verify_stream(
    r: &Release,
    mut input: impl Read,
    mut output: impl Write,
    mut progress: impl FnMut(u8),
) -> Result<(), String> {
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut got = 0u64;
    let mut last = 0;
    let mut buf = [0u8; 65536];
    loop {
        let n = input
            .read(&mut buf)
            .map_err(|_| "读取安装包失败，请重新下载")?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > r.size {
            return Err("安装包大小异常".into());
        }
        hash.update(&buf[..n]);
        output
            .write_all(&buf[..n])
            .map_err(|_| "无法保存安装包，请检查磁盘空间")?;
        let pct = (got * 99 / r.size) as u8;
        if pct != last {
            progress(pct);
            last = pct;
        }
    }
    if got != r.size || hash.finish().as_ref() != decode_hex::<32>(&r.sha256)? {
        return Err("安装包校验失败，请重新下载".into());
    }
    Ok(())
}

fn download(app: &AppHandle, r: &Release, c: &Client, dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|_| "无法创建更新目录")?;
    let name = r.filename();
    let dest = dir.join(&name);
    let part = dest.with_extension("part");
    let response = c
        .get(format!("{BASE}/{name}"))
        .timeout(Duration::from_secs(480))
        .send()
        .map_err(|_| "无法连接官网，请检查网络后重试")?;
    if response.status() != StatusCode::OK || response.content_length().is_some_and(|n| n != r.size)
    {
        return Err("官网标准版暂不可用，请稍后重新检查".into());
    }
    if part.exists() {
        fs::remove_file(&part).map_err(|_| "请关闭占用下载文件的程序")?;
    }
    let mut out = File::create_new(&part).map_err(|_| "无法创建下载文件")?;
    let send = |percent: u8| {
        let _ = app.emit(
            "update-download-progress",
            serde_json::json!({"percent":percent}),
        );
    };
    let result = verify_stream(r, response, &mut out, send)
        .and_then(|_| out.sync_all().map_err(|_| String::from("无法保存更新文件")));
    drop(out);
    if let Err(e) = result.and_then(|_| {
        fs::rename(&part, &dest).map_err(|_| String::from("安装包正在被占用，请稍后重试"))
    }) {
        let _ = fs::remove_file(part);
        return Err(e);
    }
    send(100);
    Ok(())
}

#[tauri::command]
pub async fn download_update(app: AppHandle, version: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = BUSY.try_lock().map_err(|_| "更新任务正在进行")?;
        let c = client()?;
        let r = latest(&c)?;
        r.requested(&version)?;
        download(&app, &r, &c, &folder(&app)?)?;
        *READY.lock().map_err(|_| "更新状态错误")? = Some(r);
        Ok(())
    })
    .await
    .map_err(|_| "下载任务失败")?
}

#[tauri::command]
pub async fn install_update(app: AppHandle, version: String) -> Result<(), String> {
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    use windows::core::{HSTRING, w};
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = BUSY.try_lock().map_err(|_| "更新任务正在进行")?;
        let r = READY
            .lock()
            .map_err(|_| "更新状态错误")?
            .clone()
            .ok_or("请先下载更新")?;
        r.validate(KEY)?;
        r.requested(&version)?;
        let path = folder(&app)?.join(r.filename());
        let file = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .map_err(|_| "无法读取安装包，请重新下载")?;
        verify_stream(&r, &file, std::io::sink(), |_| {})?;
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(path.as_os_str()),
                w!("/SILENT /NORESTART /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS"),
                None,
                SW_SHOWNORMAL,
            )
        };
        drop(file);
        if result.0 as isize <= 32 {
            return Err("安装未启动，请确认 Windows 授权后再试".into());
        }
        Ok(())
    })
    .await
    .map_err(|_| "安装任务失败")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::KeyPair;
    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02X}")).collect()
    }
    fn sample() -> Release {
        Release {
            version: "10.1.2".into(),
            size: 2_000_000,
            sha256: "00".repeat(32),
            notes: "更新".into(),
            signature: String::new(),
        }
    }
    #[test]
    fn numeric_versions_and_upgrade_only() {
        assert!(version("0.2.10").unwrap() > version("0.2.9").unwrap());
        assert!(version("0.3.0").unwrap() > version("0.2.10").unwrap());
        for value in [
            "0.2.11",
            "x.2.0",
            "0.02.8",
            "v1.0.1",
            "1.2.3/..",
            "0.2",
            "1.1.1-beta",
            "1.11.0",
        ] {
            assert!(version(value).is_err());
        }
        for v in [CURRENT, "0.0.1"] {
            let mut r = sample();
            r.version = v.into();
            assert!(r.requested(v).is_err());
        }
        let r = sample();
        assert!(r.requested("0.0.0").is_err());
        assert_eq!(r.filename(), "LingYu-10.1.2-standard-setup.exe");
    }
    #[test]
    fn modified_manifest_is_rejected() {
        let rng = ring::rand::SystemRandom::new();
        let alg = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
        let doc = signature::EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        let pair = signature::EcdsaKeyPair::from_pkcs8(alg, doc.as_ref(), &rng).unwrap();
        let mut r = sample();
        r.signature = hex(pair.sign(&rng, r.message().as_bytes()).unwrap().as_ref());
        assert!(r.validate(pair.public_key().as_ref()).is_ok());
        assert!(r.validate(KEY).is_err());
        r.size += 1;
        assert!(r.validate(pair.public_key().as_ref()).is_err());
    }
    #[test]
    fn verify_exact_size_and_content() {
        let mut r = sample();
        r.size = 3;
        r.sha256 = hex(digest::digest(&digest::SHA256, b"abc").as_ref());
        for s in ["abc", "ab", "abcd", "xyz"] {
            assert_eq!(
                verify_stream(&r, s.as_bytes(), std::io::sink(), |_| {}).is_ok(),
                s == "abc"
            );
        }
    }
    #[test]
    #[ignore = "核验本机构建产物，需先生成官网更新清单"]
    fn verify_published_package() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../website/deploy/www/downloads");
        let r: Release =
            serde_json::from_slice(&fs::read(dir.join("latest.json")).unwrap()).unwrap();
        r.validate(KEY).unwrap();
        assert_eq!(r.version, CURRENT);
        verify_stream(
            &r,
            File::open(dir.join(r.filename())).unwrap(),
            std::io::sink(),
            |_| {},
        )
        .unwrap();
    }
}
