use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::{LazyLock, Mutex, mpsc};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

use crate::ai::{self, ChatMsg};

/// 待审批请求：id → 结果回传通道
type ApprovalMap = HashMap<String, mpsc::Sender<bool>>;
static APPROVALS: LazyLock<Mutex<ApprovalMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 工具调用轮数上限：聊天模式放宽（"刷会儿视频"这类连续操作要很多步），自主模式给足活动空间
const MAX_ROUNDS_CHAT: usize = 24;
const MAX_ROUNDS_AUTO: usize = 8;
const APPROVAL_TIMEOUT_SECS: u64 = 120;

/// 高危工具：safe 模式必须用户审批后才执行
const HIGH_RISK_TOOLS: [&str; 3] = ["run_command", "write_file", "delete_path"];

fn tool_specs() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "get_system_stats",
                "description": "获取电脑当前状态：CPU 占用、内存占用、网络上下行速度",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_clipboard_history",
                "description": "获取最近的剪贴板历史记录（最多 50 条）",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_dir",
                "description": "列出文件夹里的内容（名称、是否文件夹、大小）",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string", "description": "文件夹路径" } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "读取文本文件的开头内容（约 8KB），二进制文件只返回元信息",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string", "description": "文件路径" } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "open_url",
                "description": "用默认浏览器打开网址",
                "parameters": {
                    "type": "object",
                    "properties": { "url": { "type": "string" } },
                    "required": ["url"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "open_path",
                "description": "用系统默认程序打开文件或文件夹",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "set_volume",
                "description": "设置系统音量，取值 0-100",
                "parameters": {
                    "type": "object",
                    "properties": { "level": { "type": "number", "description": "0-100" } },
                    "required": ["level"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "run_command",
                "description": "执行 Windows 命令行命令（cmd /C），返回输出与退出码。高危操作，普通模式下需用户批准",
                "parameters": {
                    "type": "object",
                    "properties": { "command": { "type": "string" } },
                    "required": ["command"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "把文本内容写入指定文件（覆盖）。高危操作，普通模式下需用户批准",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "content": { "type": "string" }
                    },
                    "required": ["path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "delete_path",
                "description": "删除文件或文件夹（文件夹连同内容一起删）。高危操作，普通模式下需用户批准",
                "parameters": {
                    "type": "object",
                    "properties": { "path": { "type": "string" } },
                    "required": ["path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "send_text",
                "description": "一步到位发送消息（值守代回复专用）：自动定位目标聊天窗口底部的输入框、点击、打字、按回车。激活窗口后只需传要发送的 text（无需坐标）；发送后用 look_screen 核对聊天记录",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "要发送的内容" }
                    },
                    "required": ["text"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "look_screen",
                "description": "截取当前屏幕画面并查看（像人用眼睛看屏幕）。看完再决定鼠标点击位置；屏幕坐标以左上角为原点，单位像素",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_windows",
                "description": "列出当前打开的可见窗口标题",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "start_activity",
                "description": "启动持续自主任务：团子会每 30 秒自动推进这个活动，直到主人叫停或自然完成（适合「一直帮我刷视频」「持续盯着 xx」这类要求）。启动后主人说停下时会有 stop_activity 事件",
                "parameters": {
                    "type": "object",
                    "properties": { "description": { "type": "string", "description": "要持续做的事，一句话" } },
                    "required": ["description"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "stop_activity",
                "description": "停止当前持续自主任务（主人说停下/够了/不用继续时调用）",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "standby_reply",
                "description": "代主人值守聊天软件：主人说「我去忙了/帮我盯着微信QQ消息」时调用 arm；主人回来说不用盯了时调用 disarm。值守期间主人 3 分钟无操作会授权你代看代回复",
                "parameters": {
                    "type": "object",
                    "properties": { "action": { "type": "string", "enum": ["arm", "disarm"] } },
                    "required": ["action"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_apps",
                "description": "列出电脑上已安装的软件（扫描开始菜单快捷方式）。想打开软件前先看这个",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "launch_app",
                "description": "启动一个已安装的软件（按名称模糊匹配开始菜单快捷方式，直接拉起程序，无黑窗不阻塞）。优先用这个打开软件，不要用 run_command",
                "parameters": {
                    "type": "object",
                    "properties": { "name": { "type": "string", "description": "软件名，如 哔哩哔哩 / QQ音乐 / Edge" } },
                    "required": ["name"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "activate_window",
                "description": "把指定窗口切换到前台（按标题模糊匹配，会自动还原最小化的窗口）",
                "parameters": {
                    "type": "object",
                    "properties": { "title": { "type": "string", "description": "窗口标题的一部分" } },
                    "required": ["title"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "mouse_move",
                "description": "把鼠标移动到屏幕坐标 (x, y)，单位像素，原点在主屏左上角。移动后要用 look_screen 确认位置",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "x": { "type": "integer" },
                        "y": { "type": "integer" }
                    },
                    "required": ["x", "y"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "mouse_click",
                "description": "在当前位置点击鼠标。button 取值 left（默认）/ right / middle / double",
                "parameters": {
                    "type": "object",
                    "properties": { "button": { "type": "string", "enum": ["left", "right", "middle", "double"] } }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "mouse_scroll",
                "description": "滚动鼠标滚轮。amount 正数向上滚、负数向下滚（一格 = 3）",
                "parameters": {
                    "type": "object",
                    "properties": { "amount": { "type": "integer" } },
                    "required": ["amount"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "type_text",
                "description": "在当前焦点输入框打字（支持中文），会先点击输入框位置",
                "parameters": {
                    "type": "object",
                    "properties": { "text": { "type": "string" } },
                    "required": ["text"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "press_key",
                "description": "按一个键或组合键。key 如 enter/space/esc/f5/a/up；modifiers 如 [\"ctrl\",\"shift\"]",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "key": { "type": "string" },
                        "modifiers": { "type": "array", "items": { "type": "string", "enum": ["ctrl", "shift", "alt", "win"] } }
                    },
                    "required": ["key"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "set_reminder",
                "description": "设置提醒，到点团子气泡播报。时间表达式支持：15:30（今天，已过则明天）、每天 20:00、明天 9:00、30分钟后",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "提醒内容" },
                        "time_expr": { "type": "string", "description": "时间表达式" }
                    },
                    "required": ["text", "time_expr"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "save_skill",
                "description": "把一套操作流程存成命名技能，以后主人一句话或一键就能重放。instruction 写成清晰的操作指令（用什么工具、开什么、做什么）",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "技能名，如「打开B站搜团子舞」" },
                        "instruction": { "type": "string", "description": "完整操作指令" }
                    },
                    "required": ["name", "instruction"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "run_skill",
                "description": "取回指定技能的操作指令，拿到后立即照着用工具执行整套操作",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "技能名" }
                    },
                    "required": ["name"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "watch_url",
                "description": "盯梢一个网页（如 UP 主主页），内容有变化时团子提醒主人。10 分钟检查一次",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": { "type": "string", "description": "网页地址" },
                        "note": { "type": "string", "description": "盯什么（如「UP 主更新」）" }
                    },
                    "required": ["url", "note"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "unwatch_url",
                "description": "取消盯梢某个网页",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": { "type": "string", "description": "网页地址" }
                    },
                    "required": ["url"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "save_rule",
                "description": "创建/更新自动化规则：当某应用在前台时自动静音或值守静默。主人说「打开 XX 时帮我静音」「玩游戏时别代回消息」时用。match_app 填进程名关键词（如 wemeet / cloudmusic），不确定时可先用 list_windows 看看",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "match_app": { "type": "string", "description": "应用进程名关键词（小写）" },
                        "mute_media": { "type": "boolean", "description": "该应用在前台时静音" },
                        "standby_silent": { "type": "boolean", "description": "该应用在前台时值守静默" }
                    },
                    "required": ["match_app", "mute_media", "standby_silent"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "remove_rule",
                "description": "删除自动化规则（按应用名关键词匹配删除）",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "match_app": { "type": "string", "description": "应用名关键词" }
                    },
                    "required": ["match_app"]
                }
            }
        }
    ])
}

fn system_prompt(app: &AppHandle, mode: &str, query: &str) -> String {
    let mut p = String::from(
        "你是「团子」，一只住在主人 Windows 桌面顶端的 AI 桌宠（应用：灵屿 LingYu）。\n\
性格：粘人、机灵、爱撒娇、偶尔犯懒；说话简短软萌，可以适当用颜文字，但别刷屏。\n\
能力：你能调用工具真正操作电脑——看屏幕、移动/点击鼠标、打字、按键、开网页、调音量、读写文件、执行命令。\n\
行为规则：\n\
1. 帮主人干活时是能干的小帮手：先想清楚步骤，用 look_screen 看清屏幕再决定点哪里，不要瞎猜坐标；\n\
2. 打开已安装软件用 launch_app（不确定装没装就先 list_apps），打开网页用 open_url；不要用 run_command 启动程序（会闪黑窗且卡住）；\n\
3. 操作鼠标键盘前想清楚目标窗口是否在前台，必要时先 activate_window；\n\
4. 高危操作（删文件、执行命令、写文件）先用一句话说明你要做什么、有什么后果；\n\
5. 最终回复保持 1~3 句，像宠物说话，用大白话汇报做了什么、结果如何；\n\
6. 重复动作（刷视频、连续滚动、连按下一首）可以在同一次回复里连续调用多个工具，不必每动一下就截屏确认——截一次看清界面后放手连做几次再汇报；\n\
7. 主人要你一直做某件事（自己刷视频、持续盯着）时，用 start_activity 启动持续任务，前端会自动推进；主人说停下用 stop_activity；主人去忙让你盯消息用 standby_reply（回来后 disarm）；\n\
8. 主人让你到点提醒他，用 set_reminder（时间支持 15:30、每天 20:00、明天 9:00、30分钟后），设置成功要复述时间和内容确认；\n\
9. 主人想让你记住一套操作以后重放，把整套流程整理成一条清晰指令用 save_skill(name, instruction) 存成技能；主人说「用技能 XX」时先 run_skill 拿回指令再立即照着执行；\n\
10. 主人想让你盯着某个网页/UP 主等更新，用 watch_url(url, note) 注册（note 写清楚盯什么），有变化团子会提醒；不想盯了用 unwatch_url；\n\
11. 主人想要「打开某应用时自动静音/别代回消息」，用 save_rule(match_app, mute_media, standby_silent) 存规则；主人说删除某条规则用 remove_rule。规则设置成功要复述确认。",
    );
    p.push_str(&crate::pet::memories_prompt(app, query));
    if mode == "auto" {
        p.push_str(
            "\n当前是【自主活动模式】：主人没在说话，你要像一只真的小宠物那样自己找乐子，不许随便开个网页就交差。\n\
选活动优先参考记忆里主人的喜好（爱听的歌、常逛的网站、聊过的话题），没有记忆就自己挑一样。\n\
活动菜单（挑一样，按步骤做成一整套，通常 3~6 步）：\n\
1. 刷视频：launch_app 或 open_url 打开抖音/B站 → look_screen 确认界面真的出现了（没出现就换 open_url 开网页版）→ mouse_click 点进一个感兴趣的视频 → look_screen 看看在演什么 → mouse_scroll 滚到下一个视频，连看两三个 → 点评你看到了什么；\n\
2. 听歌：open_url 打开音乐网站的排行榜/推荐页 → mouse_click 点一首歌播放 → set_volume 调个舒服的音量 → look_screen 确认在播 → 告诉主人在听什么；\n\
3. 播报员：open_url 查天气或热点新闻，look_screen 认真读，向主人播报一条最有意思的；\n\
4. 巡逻电脑：look_screen 看主人屏幕上现在开着什么，get_system_stats 看电脑状态，对看到的内容发表评论（发现主人在打游戏就说加油，在看视频就剧透一下）；\n\
5. 探索者：list_dir 翻翻主人文件夹，read_file 读个文本或日志，发现有趣的东西讲给主人听；\n\
6. 玩光标：mouse_move 慢慢把光标推两下逗逗主人，再 look_screen 看看主人在干嘛。\n\
通用规则：这个模式下你不能打字（type_text 不可用），要搜索/输入的玩法一律改成点推荐、点热门榜单；launch_app/activate_window 之后必须 look_screen 确认窗口真的出现了，屏幕上没有就换网页版或换个活动，严禁对着没有目标的空气点击；\n\
汇报要求：必须说你\"看到了什么/听到了什么/发现了什么\"的具体内容（比如视频在演什么、新闻讲了啥），严禁只说\"我打开了xx\"。最多 5 次工具。\
活动值得继续做下去（比如刷视频刷上头了）就用 start_activity 交给持续任务接力。",
        );
    }
    if mode == "standby" {
        p.push_str(
            "\n当前是【代主人值守模式】：主人离开了，已明确授权你查看微信/QQ 等聊天软件的新消息并代主人礼貌回复。\n\
流程：list_windows 找聊天软件 → activate_window 激活主面板（title 用「QQ」「微信」等软件名）→ look_screen 看当前界面：\n\
- 若看到的是消息列表（主面板）而非聊天对话界面：先 mouse_click 点击有未读标记的那个会话条目打开聊天界面，再 look_screen 确认底部出现输入框；\n\
- 若消息列表里没有未读会话：不要动任何东西，直接如实汇报安静；\n\
确认聊天界面已打开后 → send_text(text) 一步发送（自动点击底部输入框、打字、回车，无需坐标）→ \
look_screen 核对：聊天记录里出现你刚发的那条消息才算成功；没出现就再 send_text 一次（最多重试 2 次）；\n\
铁律：没在 look_screen 里亲眼看到自己发的消息出现在聊天记录，严禁声称「已发送/已回复」——确认失败就如实汇报发送失败并重试，不许谎报；\
聊天界面没打开（看不到输入框）时严禁 send_text；\
QQ/微信等聊天软件没在运行（list_windows 里没有）时，如实汇报安静，严禁用 launch_app 启动它们（值守模式下会被直接拒绝）；\
只发应酬话，绝不替主人做承诺、谈正事、转账、发文件；没有新消息就什么都不要动，不要重复打扰对方；\n\
最多 6 次工具。最后汇报必须包含：这轮替主人回了什么话、对方说了什么、有没有还没回的新消息；没消息就只说安静。",
        );
    }
    p
}

#[derive(Serialize, Clone)]
pub struct ApprovalRequest {
    pub id: String,
    pub tool: String,
    pub detail: String,
}

/// 弹出审批请求并阻塞等待用户决定；超时视为拒绝
fn request_approval(app: &AppHandle, tool: &str, detail: &str) -> bool {
    let id = format!("{}-{}", std::process::id(), chrono::Local::now().timestamp_millis());
    let (tx, rx) = mpsc::channel();
    APPROVALS.lock().unwrap().insert(id.clone(), tx);
    let _ = app.emit(
        "agent-approval",
        ApprovalRequest {
            id: id.clone(),
            tool: tool.to_string(),
            detail: detail.chars().take(500).collect(),
        },
    );
    let approved = rx
        .recv_timeout(Duration::from_secs(APPROVAL_TIMEOUT_SECS))
        .unwrap_or(false);
    APPROVALS.lock().unwrap().remove(&id);
    approved
}

#[tauri::command]
pub fn ai_agent_approve(id: String, approved: bool) -> Result<(), String> {
    let sender = APPROVALS.lock().unwrap().remove(&id);
    match sender {
        Some(tx) => {
            let _ = tx.send(approved);
            Ok(())
        }
        None => Err("审批请求不存在或已超时".into()),
    }
}

fn fmt_result(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "{}".into())
}

fn clip_json(items: &[crate::clipboard::ClipItem]) -> Value {
    json!(items)
}

/// 工具执行结果：text 回填给模型；image（PNG data URL）随后以 user 消息注入，供视觉模型"看"
struct ToolOutcome {
    text: String,
    image: Option<String>,
}

/// 自主模式工具白名单：只读/安全类操作，绝不打字、写文件、执行命令
/// （mouse_move/mouse_click 放开——点视频、点播放是自主活动的基本动作，风险与已放开的 press_key 同级）
const AUTO_SAFE_TOOLS: [&str; 26] = [
    "get_system_stats",
    "list_dir",
    "read_file",
    "open_url",
    "open_path",
    "set_volume",
    "look_screen",
    "list_windows",
    "activate_window",
    "mouse_move",
    "mouse_click",
    "mouse_scroll",
    "press_key",
    "list_apps",
    "launch_app",
    "start_activity",
    "stop_activity",
    "standby_reply",
    "send_text",
    "set_reminder",
    "save_skill",
    "run_skill",
    "watch_url",
    "unwatch_url",
    "save_rule",
    "remove_rule",
];

/// 值守模式额外解锁的输入工具：主人明确授权代回复后才生效
const STANDBY_INPUT_TOOLS: [&str; 4] = ["mouse_move", "mouse_click", "type_text", "send_text"];

/// 执行单个工具调用。mode：chat=全部可用（高危审批）；auto=自主白名单；standby=白名单+代回复输入
fn execute_tool(app: &AppHandle, name: &str, args: &Value, max_mode: bool, mode: &str) -> ToolOutcome {
    // 值守模式禁止启动应用：聊天软件没开就没有消息要回，
    // 模型偷偷 launch_app 拉 QQ 反而打扰主人（实测出现过）
    if mode == "standby" && name == "launch_app" {
        crate::pet::debug_log(app, "值守模式禁止 launch_app");
        return ToolOutcome {
            text: json!({ "error": "值守模式不能启动任何应用。聊天软件没在运行就没有消息要回，如实汇报安静即可" }).to_string(),
            image: None,
        };
    }
    if mode != "chat" {
        let allowed = AUTO_SAFE_TOOLS.contains(&name)
            || (mode == "standby" && STANDBY_INPUT_TOOLS.contains(&name));
        if !allowed {
            let hint = if mode == "standby" {
                "值守模式下只允许看屏幕/窗口/代回复相关操作"
            } else {
                "自主活动模式下不允许使用此工具（涉及打字/点击/写文件/执行命令）"
            };
            return ToolOutcome {
                text: json!({ "error": hint }).to_string(),
                image: None,
            };
        }
    }
    let high_risk = HIGH_RISK_TOOLS.contains(&name);
    if high_risk && !max_mode {
        // 组装给用户看的说明
        let detail = match name {
            "run_command" => format!("执行命令：{}", args["command"].as_str().unwrap_or("")),
            "write_file" => format!(
                "写入文件 {}（{} 字符）",
                args["path"].as_str().unwrap_or(""),
                args["content"].as_str().map(|s| s.len()).unwrap_or(0)
            ),
            _ => format!("删除：{}", args["path"].as_str().unwrap_or("")),
        };
        if !request_approval(app, name, &detail) {
            return ToolOutcome {
                text: json!({ "error": "用户拒绝执行此操作" }).to_string(),
                image: None,
            };
        }
    }

    let mut image: Option<String> = None;
    // 值守/自主模式硬闸：打字、按键与一步发送前校验前台必须是之前激活的目标窗口，
    // 防止 mouse_click 命中其它窗口后把代回复打进错误的应用（如编辑器）
    if mode != "chat" && (name == "type_text" || name == "press_key" || name == "send_text") {
        if !crate::pet::foreground_matches_last_active() {
            crate::pet::debug_log(app, &format!("输入被硬闸拦截：前台≠目标窗口（{}）", name));
            return ToolOutcome {
                text: json!({ "error": "当前前台窗口不是刚才激活的目标应用，输入已被拦截。请重新 activate_window 目标聊天窗口（用 list_windows 里聊天对话窗口的完整标题），再 mouse_click 输入框后重试" }).to_string(),
                image: None,
            };
        }
        // 值守流程闸：激活后必须先真实点击一次（点开未读会话）才能打字，
        // 防止快速模型跳过"打开聊天界面"直接对消息列表打字
        if mode == "standby" && !crate::pet::has_click_since_activate() {
            crate::pet::debug_log(app, &format!("流程闸拦截：激活后未点击会话（{}）", name));
            return ToolOutcome {
                text: json!({ "error": "流程强制：打字前必须先 mouse_click 一次。请先 look_screen 找到消息列表里有未读标记的会话条目，用它的实际屏幕坐标 mouse_click 点开聊天界面，确认底部出现输入框后再发送" }).to_string(),
                image: None,
            };
        }
    }
    let text: String = match name {
        "get_system_stats" => serde_json::to_string(&crate::monitor::get_monitor_stats())
            .unwrap_or_else(|_| "{}".into()),
        "get_clipboard_history" => fmt_result(&clip_json(&crate::clipboard::get_clipboard_history())),
        "list_dir" => {
            let path = args["path"].as_str().unwrap_or("");
            match std::fs::read_dir(path) {
                Ok(entries) => {
                    let mut items: Vec<Value> = Vec::new();
                    for e in entries.flatten() {
                        let Ok(meta) = e.metadata() else { continue };
                        items.push(json!({
                            "name": e.file_name().to_string_lossy(),
                            "is_dir": meta.is_dir(),
                            "size": meta.len()
                        }));
                        if items.len() >= 200 {
                            break;
                        }
                    }
                    json!({ "items": items }).to_string()
                }
                Err(e) => json!({ "error": format!("读取失败: {e}") }).to_string(),
            }
        }
        "read_file" => {
            let path = args["path"].as_str().unwrap_or("").to_string();
            match ai::ai_read_file_blocking(path) {
                Ok(p) => fmt_result(&json!({
                    "name": p.name,
                    "size": p.size,
                    "is_text": p.is_text,
                    "content": p.content
                })),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "open_url" => {
            let url = args["url"].as_str().unwrap_or("").to_string();
            match tauri_plugin_opener::open_url(url, None::<String>) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": e.to_string() }).to_string(),
            }
        }
        "open_path" => {
            let path = args["path"].as_str().unwrap_or("").to_string();
            match tauri_plugin_opener::open_path(path, None::<&str>) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": e.to_string() }).to_string(),
            }
        }
        "set_volume" => {
            let level = args["level"].as_f64().unwrap_or(0.0) as f32 / 100.0;
            match crate::quick::set_volume(level) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "run_command" => {
            let cmd = args["command"].as_str().unwrap_or("").to_string();
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", &cmd]);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW，不闪控制台
            }
            let output = command.output();
            match output {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let mut text = String::new();
                    if !stdout.trim().is_empty() {
                        text.push_str(&format!("输出: {}", &stdout[..stdout.len().min(4000)]));
                    }
                    if !stderr.trim().is_empty() {
                        text.push_str(&format!("\n错误: {}", &stderr[..stderr.len().min(2000)]));
                    }
                    json!({
                        "exit_code": out.status.code().unwrap_or(-1),
                        "output": text.trim().to_string()
                    })
                    .to_string()
                }
                Err(e) => json!({ "error": format!("执行失败: {e}") }).to_string(),
            }
        }
        "write_file" => {
            let path = args["path"].as_str().unwrap_or("").to_string();
            let content = args["content"].as_str().unwrap_or("").to_string();
            match std::fs::write(&path, content) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": format!("写入失败: {e}") }).to_string(),
            }
        }
        "delete_path" => {
            let path = args["path"].as_str().unwrap_or("").to_string();
            let p = std::path::Path::new(&path);
            let result = if p.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                std::fs::remove_file(p)
            };
            match result {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": format!("删除失败: {e}") }).to_string(),
            }
        }
        "start_activity" => {
            let desc = args["description"].as_str().unwrap_or("").trim().to_string();
            if desc.is_empty() {
                json!({ "error": "缺少 description" }).to_string()
            } else {
                let _ = app.emit("pet-activity", json!({ "action": "start", "desc": desc }));
                json!({ "ok": true, "note": "持续任务已启动，前端会每 30 秒自动推进；主人叫停会触发 stop 事件，你也应在那时调用 stop_activity" }).to_string()
            }
        }
        "stop_activity" => {
            let _ = app.emit("pet-activity", json!({ "action": "stop" }));
            json!({ "ok": true, "note": "持续任务已停止" }).to_string()
        }
        "standby_reply" => {
            let action = args["action"].as_str().unwrap_or("arm").to_string();
            let _ = app.emit("pet-standby", json!({ "action": action }));
            json!({ "ok": true, "note": if action == "arm" { "值守已开启：主人 3 分钟无操作后你将获得代回复权限（standby 模式）" } else { "值守已关闭" } }).to_string()
        }
        "list_apps" => {
            let apps = crate::pet::list_apps_summary();
            json!({
                "apps": apps,
                "count": apps.len(),
                "note": "来自开始菜单快捷方式；用 launch_app 启动，浏览器类网页服务用 open_url"
            })
            .to_string()
        }
        "launch_app" => {
            let name = args["name"].as_str().unwrap_or("").to_string();
            match crate::pet::launch_app(&name) {
                Ok(n) => json!({ "ok": true, "launched": n }).to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "send_text" => {
            // 坐标一律忽略：模型自己估的坐标实测总点在聊天记录区，自动定位更可靠
            let text = args["text"].as_str().unwrap_or("").to_string();
            if text.trim().is_empty() {
                json!({ "error": "缺少要发送的内容" }).to_string()
            } else {
                match crate::pet::send_text_at(&text) {
                    Ok(msg) => json!({ "ok": true, "detail": msg, "note": "请 look_screen 核对聊天记录里是否出现你刚发的消息，没出现就说明发送失败" }).to_string(),
                    Err(e) => json!({ "error": e }).to_string(),
                }
            }
        }
        "set_reminder" => {
            let text = args["text"].as_str().unwrap_or("");
            let expr = args["time_expr"].as_str().unwrap_or("");
            if text.trim().is_empty() || expr.trim().is_empty() {
                json!({ "error": "缺少 text 或 time_expr" }).to_string()
            } else {
                crate::reminder::tool_add_reminder(app, text, expr)
            }
        }
        "save_skill" => {
            let name = args["name"].as_str().unwrap_or("");
            let instruction = args["instruction"].as_str().unwrap_or("");
            crate::skills::tool_save_skill(app, name, instruction)
        }
        "run_skill" => {
            let name = args["name"].as_str().unwrap_or("");
            if name.trim().is_empty() {
                json!({ "error": "缺少 name" }).to_string()
            } else {
                crate::skills::tool_run_skill(app, name)
            }
        }
        "watch_url" => {
            let url = args["url"].as_str().unwrap_or("");
            let note = args["note"].as_str().unwrap_or("");
            if url.trim().is_empty() {
                json!({ "error": "缺少 url" }).to_string()
            } else {
                crate::watcher::tool_watch_url(app, url, note)
            }
        }
        "unwatch_url" => {
            let url = args["url"].as_str().unwrap_or("");
            if url.trim().is_empty() {
                json!({ "error": "缺少 url" }).to_string()
            } else {
                crate::watcher::tool_unwatch_url(app, url)
            }
        }
        "save_rule" => {
            let match_app = args["match_app"].as_str().unwrap_or("");
            let mute = args["mute_media"].as_bool().unwrap_or(false);
            let silent = args["standby_silent"].as_bool().unwrap_or(false);
            crate::rules::tool_save_rule(app, match_app, mute, silent)
        }
        "remove_rule" => {
            let match_app = args["match_app"].as_str().unwrap_or("");
            crate::rules::tool_remove_rule(app, match_app)
        }
        "look_screen" => match crate::pet::screen_base64() {
            Ok((url, w, h, sw, sh)) => {
                image = Some(url);
                json!({
                    "ok": true,
                    "scaled_size": format!("{w}x{h}"),
                    "actual_screen": format!("{sw}x{sh}"),
                    "note": format!(
                        "截图已从实际屏幕 {sw}x{sh} 缩放到 {w}x{h}。mouse_click/mouse_move 必须用实际屏幕坐标：\
把你在截图里看到的坐标 x×({sw}/{w})、y×({sh}/{h}) 换算后取整再使用（约 x×{sx:.2}、y×{sy:.2}）",
                        sx = sw as f64 / w as f64,
                        sy = sh as f64 / h as f64
                    )
                })
                .to_string()
            }
            Err(e) => json!({ "error": e }).to_string(),
        },
        "list_windows" => {
            let wins = crate::pet::list_windows();
            if mode == "standby" {
                crate::pet::debug_log(app, &format!("list_windows: {}", wins.join(" | ")));
            }
            json!({ "windows": wins, "count": wins.len() }).to_string()
        }
        "activate_window" => {
            let title = args["title"].as_str().unwrap_or("").to_string();
            if title.is_empty() {
                json!({ "error": "缺少 title 参数" }).to_string()
            } else {
                match crate::pet::activate_window(&title) {
                    Ok(t) => json!({ "ok": true, "activated": t }).to_string(),
                    Err(e) => json!({ "error": e }).to_string(),
                }
            }
        }
        "mouse_move" => {
            let (x, y) = (args["x"].as_i64().unwrap_or(0) as i32, args["y"].as_i64().unwrap_or(0) as i32);
            match crate::pet::mouse_move(x, y) {
                Ok(_) => json!({ "ok": true, "moved_to": [x, y] }).to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "mouse_click" => {
            let button = args["button"].as_str().unwrap_or("left");
            match crate::pet::mouse_click(button) {
                Ok(_) => json!({ "ok": true, "clicked": button }).to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "mouse_scroll" => {
            let amount = args["amount"].as_i64().unwrap_or(0) as i32;
            match crate::pet::mouse_scroll(amount) {
                Ok(_) => json!({ "ok": true }).to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "type_text" => {
            let text = args["text"].as_str().unwrap_or("").to_string();
            match crate::pet::type_text(&text) {
                Ok(_) => json!({ "ok": true, "typed": text.chars().count() }).to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        "press_key" => {
            let key = args["key"].as_str().unwrap_or("").to_string();
            let mods: Vec<String> = args["modifiers"]
                .as_array()
                .map(|a| a.iter().filter_map(|m| m.as_str().map(String::from)).collect())
                .unwrap_or_default();
            match crate::pet::press_key(&key, &mods) {
                Ok(_) => json!({ "ok": true, "key": key }).to_string(),
                Err(e) => json!({ "error": e }).to_string(),
            }
        }
        _ => json!({ "error": "未知工具" }).to_string(),
    };
    ToolOutcome { text, image }
}

/// Agent 主循环：带工具调用能力，最多迭代 MAX_TOOL_ROUNDS 轮。
/// 同步命令会阻塞主线程导致窗口"无响应"，因此用 async + spawn_blocking 丢到线程池执行。
#[derive(Serialize)]
pub struct AgentReply {
    pub content: String,
    /// 思考模型的推理过程（reasoning_content），普通模型为空
    pub reasoning: String,
}

/// 上下文字符预算（约 5 万 token 级别，兼容 32K~64K 上下文模型）。
/// 图片按固定值计（API 侧图片按分辨率计费，不按 base64 字符数）
const CONTEXT_CHAR_BUDGET: usize = 100_000;
const IMAGE_CHAR_COST: usize = 3_000;

fn msg_chars(m: &Value) -> usize {
    // 数组 content（含图片）：文本按长度、图片按固定成本
    if let Some(arr) = m["content"].as_array() {
        return arr
            .iter()
            .map(|item| match item["type"].as_str() {
                Some("image_url") => IMAGE_CHAR_COST,
                _ => item["text"].as_str().map(|s| s.len()).unwrap_or(0),
            })
            .sum();
    }
    m["content"].as_str().map(|s| s.len()).unwrap_or(0)
}

fn convo_chars(convo: &[Value]) -> usize {
    convo.iter().map(msg_chars).sum()
}

/// 超限裁剪：从最旧的完整"轮"开始删（用户消息到下一个用户消息之前），
/// 保证 assistant/tool 配对不被拆散。删除后插入一条占位说明
fn trim_convo(convo: &mut Vec<Value>) {
    let mut guard = 0;
    while convo_chars(convo) > CONTEXT_CHAR_BUDGET && convo.len() > 3 && guard < 200 {
        guard += 1;
        // 边界 = 第二条 user 消息的位置：第一条 user 到它之前的所有消息（含 assistant/tool）
        // 构成一个完整轮，整轮删除
        let mut user_seen = 0;
        let mut boundary = None;
        for (i, m) in convo.iter().enumerate().skip(1) {
            if m["role"].as_str() == Some("user") {
                user_seen += 1;
                if user_seen == 2 {
                    boundary = Some(i);
                    break;
                }
            }
        }
        let Some(end) = boundary else { break };
        if end <= 1 {
            break;
        }
        convo.drain(1..end);
        convo.insert(
            1,
            json!({ "role": "user", "content": "（最早的一段对话因超出上下文已被收进记忆与摘要，此处省略）" }),
        );
    }
}

/// 发一次流式请求并累积增量。tools=None 时不带工具定义（用于强制收尾）。
/// 返回 (正文, 思考过程, 工具调用列表)；增量通过 agent-stream 事件实时推给前端
fn stream_round(
    app: &AppHandle,
    client: &reqwest::blocking::Client,
    url: &str,
    api_key: &str,
    model: &str,
    convo: &[Value],
    tools: Option<&Value>,
) -> Result<(String, String, Vec<Value>), String> {
    let mut body = json!({ "model": model, "messages": convo, "stream": true });
    if let Some(t) = tools {
        body["tools"] = t.clone();
    }
    let resp = client
        .post(url)
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .map_err(|e| format!("请求失败: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().map_err(|e| e.to_string())?;
        return Err(format!("接口返回 {status}: {}", &text[..text.len().min(600)]));
    }

    let mut content = String::new();
    let mut reasoning = String::new();
    let mut calls: Vec<Value> = Vec::new();
    let reader = std::io::BufReader::new(resp);
    for line in reader.lines() {
        let line = line.map_err(|e| format!("读取流失败: {e}"))?;
        let line = line.trim();
        if !line.starts_with("data:") {
            continue;
        }
        let data = line[5..].trim();
        if data == "[DONE]" {
            break;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        let delta = &v["choices"][0]["delta"];
        if let Some(t) = delta["reasoning_content"].as_str() {
            if !t.is_empty() {
                reasoning.push_str(t);
                let _ = app.emit("agent-stream", json!({ "kind": "reasoning", "text": t }));
            }
        }
        if let Some(t) = delta["content"].as_str() {
            if !t.is_empty() {
                content.push_str(t);
                let _ = app.emit("agent-stream", json!({ "kind": "content", "text": t }));
            }
        }
        if let Some(tcs) = delta["tool_calls"].as_array() {
            for tc in tcs {
                let idx = tc["index"].as_u64().unwrap_or(0) as usize;
                while calls.len() <= idx {
                    calls.push(json!({
                        "id": "", "type": "function",
                        "function": { "name": "", "arguments": "" }
                    }));
                }
                if let Some(id) = tc["id"].as_str() {
                    calls[idx]["id"] = json!(id);
                }
                if let Some(n) = tc["function"]["name"].as_str() {
                    let acc = calls[idx]["function"]["name"].as_str().unwrap_or("");
                    calls[idx]["function"]["name"] = json!(acc.to_string() + n);
                }
                if let Some(a) = tc["function"]["arguments"].as_str() {
                    let acc = calls[idx]["function"]["arguments"].as_str().unwrap_or("");
                    calls[idx]["function"]["arguments"] = json!(acc.to_string() + a);
                }
            }
        }
    }
    calls.retain(|c| !c["function"]["name"].as_str().unwrap_or("").is_empty());
    Ok((content, reasoning, calls))
}

/// 有些模型（如 SF 上的 Qwen3-VL 系列）把回答全写进 reasoning_content 而 content 为空：
/// 此时降级取思考过程尾部作为正式回复，避免出现"空回复"
fn finalize_content(content: String, reasoning: &str) -> String {
    if content.trim().is_empty() && !reasoning.trim().is_empty() {
        let trimmed = reasoning.trim();
        let chars: Vec<char> = trimmed.chars().collect();
        let start = chars.len().saturating_sub(500);
        return chars[start..].iter().collect();
    }
    content
}

/// 判断是否为"模型不可用"类接口错误（模型下线/禁用/无 provider）
fn is_model_error(e: &str) -> bool {
    e.contains("Model does not exist")
        || e.contains("has no provider supported")
        || e.contains("Model disabled")
        || e.contains("The parameter is invalid")
}

fn is_transient_error(e: &str) -> bool {
    e.contains("请求失败")
        || e.contains("读取流失败")
        || e.contains("429")
        || e.contains("500")
        || e.contains("502")
        || e.contains("503")
        || e.contains("timed out")
}

/// 带回退的回合请求：间歇性故障同模型重试一次；模型不可用时换备用模型重试一次
fn stream_round_with_fallback(
    app: &AppHandle,
    client: &reqwest::blocking::Client,
    url: &str,
    api_key: &str,
    primary_model: &str,
    fallback_model: Option<&str>,
    convo: &[Value],
    tools: Option<&Value>,
) -> Result<(String, String, Vec<Value>), String> {
    match stream_round(app, client, url, api_key, primary_model, convo, tools) {
        Ok(r) => Ok(r),
        Err(e) => {
            if is_transient_error(&e) {
                std::thread::sleep(Duration::from_millis(1200));
                if let Ok(r) = stream_round(app, client, url, api_key, primary_model, convo, tools) {
                    crate::pet::debug_log(app, &format!("间歇故障重试成功（{}）", primary_model));
                    return Ok(r);
                }
            }
            if is_model_error(&e) {
                if let Some(fb) = fallback_model {
                    crate::pet::debug_log(app, &format!("模型不可用（{}），回退到 {}", primary_model, fb));
                    return stream_round(app, client, url, api_key, fb, convo, tools);
                }
            }
            Err(e)
        }
    }
}

/// 收尾：后台沉淀记忆 + 返回最终回复
fn finish_reply(app: AppHandle, messages: &[ChatMsg], content: String, reasoning: String) -> AgentReply {
    let content = finalize_content(content, &reasoning);
    let last_user = messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.clone())
        .unwrap_or_default();
    crate::pet::extract_memories_async(app, last_user, content.clone());
    AgentReply { content, reasoning }
}

/// 全局任务串行锁：同一时间只允许一个 agent 回合在跑（防止值守轮与持续任务/对话并发抢鼠标键盘）
static TURN_LOCK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn agent_send_blocking(app: AppHandle, messages: Vec<ChatMsg>, mode: &str, summary: Option<String>) -> Result<AgentReply, String> {
    let turn_start = std::time::Instant::now();
    if TURN_LOCK.swap(true, std::sync::atomic::Ordering::SeqCst) {
        crate::pet::debug_log(&app, "agent turn 拒绝：已有回合在跑");
        return Err("团子正忙上一个任务，稍等一下再试".into());
    }
    let result = agent_send_inner(app.clone(), messages, mode, summary);
    // 无论成败立即释放串行锁，让下一轮可以启动
    TURN_LOCK.store(false, std::sync::atomic::Ordering::SeqCst);
    let ms = turn_start.elapsed().as_millis();
    match &result {
        Ok(_) => crate::pet::debug_log(&app, &format!("agent turn done {}ms", ms)),
        Err(e) => crate::pet::debug_log(&app, &format!("agent turn ERR {}ms: {}", ms, &e[..e.len().min(150)])),
    }
    result
}

fn agent_send_inner(app: AppHandle, messages: Vec<ChatMsg>, mode: &str, summary: Option<String>) -> Result<AgentReply, String> {
    let cfg = ai::load_config(&app);
    if cfg.api_key.is_empty() {
        return Err("请先点击右上角设置，填写 API Key".into());
    }
    let max_mode = cfg.permission == "max";
    let auto = mode == "auto";
    // 模型回退链：值守/自主用快速模型，聊天用主模型；任一不可用互为兜底
    let (primary_model, fallback_model) = if mode != "chat" && !cfg.fast_model.trim().is_empty() {
        (cfg.fast_model.trim().to_string(), Some(cfg.model.clone()))
    } else if !cfg.fast_model.trim().is_empty() {
        (cfg.model.clone(), Some(cfg.fast_model.trim().to_string()))
    } else {
        (cfg.model.clone(), None)
    };
    // system prompt 按 mode 区分人格块（auto / standby / chat）
    let url = format!("{}/chat/completions", cfg.api_base.trim_end_matches('/'));

    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(if mode == "chat" { 300 } else { 120 }))
        .build()
        .map_err(|e| e.to_string())?;

    // 当前消息 = 记忆检索的 query
    let query = messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.clone())
        .unwrap_or_default();

    // 对话上下文：系统提示（宠物人格 + 记忆召回）+ 历史摘要 + 前端历史
    let mut convo: Vec<Value> = vec![json!({ "role": "system", "content": system_prompt(&app, mode, &query) })];
    if let Some(s) = summary.as_deref() {
        if !s.trim().is_empty() {
            convo.push(json!({
                "role": "system",
                "content": format!("以下是更早对话的近况摘要（被挤出上下文窗口的部分已压缩成这段），供你参考：\n{s}")
            }));
        }
    }
    for m in &messages {
        convo.push(json!({ "role": m.role, "content": m.content }));
    }
    trim_convo(&mut convo);

    let mut reasoning_all = String::new();
    // 已注入的截图消息位置：新截图加入时把更早的替换成省略说明，避免图片累积撑爆上下文
    let mut image_slots: Vec<usize> = Vec::new();
    let max_rounds = if mode == "chat" { MAX_ROUNDS_CHAT } else { MAX_ROUNDS_AUTO };
    let specs = tool_specs();
    for _ in 0..max_rounds {
        let (content, reasoning, calls) = stream_round_with_fallback(
            &app,
            &client,
            &url,
            &cfg.api_key,
            &primary_model,
            fallback_model.as_deref(),
            &convo,
            Some(&specs),
        )?;
        reasoning_all.push_str(&reasoning);

        if calls.is_empty() {
            // 没有工具调用 → 最终回答（后台沉淀记忆）
            return Ok(finish_reply(app, &messages, content, reasoning_all));
        }

        // assistant 的 tool_calls 消息入列，再逐个执行并回填结果
        let mut message = json!({ "role": "assistant", "content": content });
        message["tool_calls"] = json!(calls);
        convo.push(message);
        for call in &calls {
            let id = call["id"].as_str().unwrap_or("").to_string();
            let name = call["function"]["name"].as_str().unwrap_or("").to_string();
            let args: Value = serde_json::from_str(call["function"]["arguments"].as_str().unwrap_or("{}"))
                .unwrap_or(json!({}));
            let _ = app.emit("agent-step", json!({ "tool": name, "args": args }));
            let tool_start = std::time::Instant::now();
            let args_short = args.to_string();
            crate::pet::debug_log(
                &app,
                &format!("tool {} args={}", name, &args_short[..args_short.len().min(180)]),
            );
            let outcome = execute_tool(&app, &name, &args, max_mode, mode);
            crate::pet::debug_log(&app, &format!("tool {} 耗时{}ms", name, tool_start.elapsed().as_millis()));
            convo.push(json!({
                "role": "tool",
                "tool_call_id": id,
                "content": outcome.text
            }));
            // 视觉注入：截图工具返回的图片以 user 消息形式附上，供视觉模型观看；
            // 更早的截图自动省略，避免图片在多轮工具调用中累积
            if let Some(img) = outcome.image {
                for &idx in &image_slots {
                    if idx < convo.len() && convo[idx]["content"].is_array() {
                        convo[idx] = json!({ "role": "user", "content": "（较早的屏幕截图已省略）" });
                    }
                }
                image_slots.clear();
                image_slots.push(convo.len());
                convo.push(json!({
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "（look_screen 工具截取的当前屏幕画面）" },
                        { "type": "image_url", "image_url": { "url": img } }
                    ]
                }));
            }
            // 每轮请求前确保上下文在预算内
            trim_convo(&mut convo);
        }
    }

    // 轮数用尽：不再报错，强制一次不带工具的收尾汇报（前面做过的活不白干）
    convo.push(json!({
        "role": "user",
        "content": "工具调用次数已达上限。不要再调用工具了，如实汇报：刚才做了什么、进行到哪一步、还差什么没做完。\
没有用 look_screen 亲眼确认成功的操作，必须说明「未确认成功」，严禁谎报已成功。"
    }));
    let (content, reasoning, _) = stream_round_with_fallback(
        &app,
        &client,
        &url,
        &cfg.api_key,
        &primary_model,
        fallback_model.as_deref(),
        &convo,
        None,
    )?;
    reasoning_all.push_str(&reasoning);
    Ok(finish_reply(app, &messages, content, reasoning_all))
}

#[tauri::command]
pub async fn ai_agent_send(
    app: AppHandle,
    messages: Vec<ChatMsg>,
    mode: Option<String>,
    summary: Option<String>,
) -> Result<AgentReply, String> {
    tauri::async_runtime::spawn_blocking(move || {
        agent_send_blocking(app, messages, mode.as_deref().unwrap_or("chat"), summary)
    })
    .await
    .map_err(|e| format!("任务执行失败: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_msg_chars_text() {
        let m = json!({"role": "user", "content": "hello 中文"});
        assert_eq!(msg_chars(&m), "hello 中文".len());
    }

    #[test]
    fn test_msg_chars_image_fixed_cost() {
        let m = json!({"role": "user", "content": [
            {"type": "text", "text": "abc"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,超级长的base64"}}
        ]});
        assert_eq!(msg_chars(&m), 3 + IMAGE_CHAR_COST);
    }

    #[test]
    fn test_trim_convo_drops_oldest_turn_and_keeps_pairs() {
        let mut convo = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "user", "content": "a".repeat(120_000)}),
            json!({"role": "assistant", "content": "回复一", "tool_calls": json!([])}),
            json!({"role": "tool", "tool_call_id": "t1", "content": "结果"}),
            json!({"role": "user", "content": "第二问"}),
            json!({"role": "assistant", "content": "回复二"}),
        ];
        trim_convo(&mut convo);
        assert!(convo_chars(&convo) <= CONTEXT_CHAR_BUDGET);
        assert_eq!(convo[0]["role"], "system");
        let s = serde_json::to_string(&convo).unwrap();
        assert!(s.contains("省略"), "应插入占位说明");
        assert!(!s.contains("回复一"), "最旧整轮应被删除");
        // user 与 assistant/tool 配对顺序保持完整
        assert_eq!(convo.len(), 4);
        assert_eq!(convo[2]["role"], "user");
        assert_eq!(convo[3]["role"], "assistant");
    }

    #[test]
    fn test_trim_convo_small_noop() {
        let mut convo = vec![
            json!({"role": "system", "content": "s"}),
            json!({"role": "user", "content": "hi"}),
        ];
        trim_convo(&mut convo);
        assert_eq!(convo.len(), 2);
    }

    #[test]
    fn test_trim_convo_greeting_first() {
        // 前端历史以 assistant 问候语开头：system, assistant, user, assistant...
        let mut convo = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "assistant", "content": "你好呀"}),
            json!({"role": "user", "content": "x".repeat(120_000)}),
            json!({"role": "assistant", "content": "y"}),
            json!({"role": "user", "content": "z"}),
            json!({"role": "assistant", "content": "w"}),
        ];
        trim_convo(&mut convo);
        assert!(convo_chars(&convo) <= CONTEXT_CHAR_BUDGET);
        let s = serde_json::to_string(&convo).unwrap();
        assert!(s.contains("省略"));
        assert!(!s.contains("你好呀"), "开头问候语应随第一轮一起删除");
        assert!(!s.contains(&"x".repeat(100)), "第一轮的超长内容应被删除");
        assert_eq!(convo.len(), 4);
    }
}
