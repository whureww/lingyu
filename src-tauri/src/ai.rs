use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct AiConfig {
    pub api_base: String,
    pub api_key: String,
    pub model: String,
    /// 快速模型：值守/自主任务/记忆提取等后台小任务用（留空则用主模型）
    pub fast_model: String,
    /// 权限模式：safe=高危操作需用户审批（默认），max=最大权限无需审批
    pub permission: String,
}

fn with_defaults(mut cfg: AiConfig) -> AiConfig {
    if cfg.api_base.is_empty() {
        cfg.api_base = "https://api.openai.com/v1".into();
    }
    if cfg.model.is_empty() {
        cfg.model = "gpt-4o-mini".into();
    }
    if cfg.permission != "max" {
        cfg.permission = "safe".into();
    }
    cfg
}

fn config_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("config.json"))
}

pub fn load_config(app: &AppHandle) -> AiConfig {
    let Some(path) = config_path(app) else {
        return with_defaults(AiConfig::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => with_defaults(serde_json::from_str(&text).unwrap_or_default()),
        Err(_) => with_defaults(AiConfig::default()),
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct ChatMsg {
    pub role: String,
    pub content: String,
}

#[tauri::command]
pub fn ai_get_config(app: AppHandle) -> AiConfig {
    load_config(&app)
}

#[tauri::command]
pub fn ai_save_config(app: AppHandle, config: AiConfig) -> Result<(), String> {
    let Some(path) = config_path(&app) else {
        return Err("无法定位配置目录".into());
    };
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
    let text = serde_json::to_string_pretty(&with_defaults(config)).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

/// 调用 OpenAI 兼容接口，返回助手回复文本
#[tauri::command]
pub fn ai_chat(app: AppHandle, messages: Vec<ChatMsg>) -> Result<String, String> {
    let cfg = load_config(&app);
    if cfg.api_key.is_empty() {
        return Err("请先点击右上角设置，填写 API Key".into());
    }

    let url = format!("{}/chat/completions", cfg.api_base.trim_end_matches('/'));
    let body = serde_json::json!({
        "model": cfg.model,
        "messages": messages,
        "stream": false
    });

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(&url)
        .bearer_auth(&cfg.api_key)
        .json(&body)
        .send()
        .map_err(|e| format!("请求失败: {e}"))?;

    let status = resp.status();
    let text = resp.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("接口返回 {status}: {text}"));
    }

    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let content = value
        .pointer("/choices/0/message/content")
        .and_then(|c| c.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("响应格式异常: {text}"))?;
    Ok(content)
}

#[derive(Serialize)]
pub struct FilePreview {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_text: bool,
    pub content: String,
}

/// 从 docx（zip 包里的 word/document.xml）提取纯文本
fn docx_text(p: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(p).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .ok()?
        .read_to_string(&mut xml)
        .ok()?;
    // 段落结束换成换行，再剥掉所有 XML 标签
    let stripped = xml.replace("</w:p>", "\n");
    let mut out = String::with_capacity(stripped.len() / 2);
    let mut in_tag = false;
    for ch in stripped.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    Some(
        out.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'"),
    )
}

/// 读取文件预览：文本/docx 返回开头片段，供拖拽投喂后交给 AI 总结。
/// 读大文件不能在主线程做，改为 spawn_blocking 异步命令
#[tauri::command]
pub async fn ai_read_file(path: String) -> Result<FilePreview, String> {
    tauri::async_runtime::spawn_blocking(move || ai_read_file_blocking(path))
        .await
        .map_err(|e| format!("任务执行失败: {e}"))?
}

pub fn ai_read_file_blocking(path: String) -> Result<FilePreview, String> {
    let p = std::path::Path::new(&path);
    let meta = std::fs::metadata(p).map_err(|e| format!("无法读取文件: {e}"))?;
    let name = p
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let size = meta.len();

    const TEXT_EXTS: [&str; 28] = [
        "txt", "md", "json", "rs", "py", "js", "ts", "vue", "html", "css", "java", "c", "cpp",
        "h", "go", "yaml", "yml", "toml", "xml", "csv", "log", "ini", "bat", "sql", "sh", "kt",
        "swift", "rb",
    ];
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    let content: Option<String> = if ext == "docx" {
        // Word 文档：解包提取正文文本
        if size <= 20 * 1024 * 1024 {
            docx_text(p).filter(|s| !s.trim().is_empty())
        } else {
            None
        }
    } else if size <= 2 * 1024 * 1024 && TEXT_EXTS.contains(&ext.as_str()) {
        let bytes = std::fs::read(p).map_err(|e| format!("无法读取文件: {e}"))?;
        Some(String::from_utf8_lossy(&bytes[..bytes.len().min(8000)]).to_string())
    } else {
        None
    };

    let is_text = content.is_some();
    Ok(FilePreview {
        name,
        path,
        size,
        is_text,
        content: content.unwrap_or_default(),
    })
}
