import { computed, reactive, ref, watch } from "vue";
import { defineStore } from "pinia";
import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";
import { emit as tauriEmit } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";

export type IslandMode = "compact" | "expanded" | "widget";

export interface WidgetSlot {
  id: string;
  name: string;
  status: string;
}

export interface MediaInfo {
  title: string;
  artist: string;
  app: string;
  playing: boolean;
  positionMs: number;
  durationMs: number;
  hasArt: boolean;
  /** 封面 PNG base64，仅在封面更新事件中携带 */
  artBase64: string;
}

export type AiState = "idle" | "listening" | "thinking";

/** 副媒体：主会话之外的另一路媒体，展示在灵动岛旁的圆形挂件里 */
export interface SecondaryMediaInfo {
  title: string;
  artist: string;
  app: string;
  playing: boolean;
  hasArt: boolean;
  artBase64: string;
}

/** AI 形象的心情，由番茄钟 / 气泡 / 投喂状态推导 */
export type MascotMood = "idle" | "urgent" | "yawn" | "celebrate" | "eat" | "curious" | "dance";

/** AI 主动搭话气泡 */
export interface AiBubble {
  kind: "error" | "rest" | "done" | "update";
  text: string;
  /** kind=error 时携带报错原文，点击后交给 AI 分析；kind=update 时携带新版本号 */
  payload?: string;
}

/** 检查更新结果（Rust 端 Gitee 主通道 / GitHub 备用通道） */
export interface UpdateCheck {
  hasUpdate: boolean;
  version: string;
  notes: string;
  url: string;
  source: string;
}

export interface WeatherInfo {
  city: string;
  temp: number;
  feels: number;
  humidity: number;
  wind: number;
  code: number;
  is_day: number;
  t_max: number;
  t_min: number;
}

/** 电量信息（笔记本内置电池 / 蓝牙无线设备） */
export interface BatteryInfo {
  name: string;
  percentage: number;
  charging: boolean;
  isInternal: boolean;
}

/** 剪贴板嗅探出的内容类型 */
export type ClipKind = "text" | "code" | "url" | "ip" | "email" | "color" | "json" | "error";

export interface ClipSniff {
  kind: ClipKind;
  label: string;
  text: string;
}

/** 剪贴板内容类型嗅探 */
export function sniffClip(text: string): ClipSniff {
  const t = text.trim();
  if (/^\d{4,8}$/.test(t)) return { kind: "code", label: "验证码", text: t };
  if (/^https?:\/\/\S+$/i.test(t)) return { kind: "url", label: "链接", text: t };
  if (/^(\d{1,3}\.){3}\d{1,3}$/.test(t)) return { kind: "ip", label: "IP 地址", text: t };
  if (/^[\w.+-]+@[\w-]+\.[\w.]+$/.test(t)) return { kind: "email", label: "邮箱", text: t };
  if (/^#[0-9a-fA-F]{6}$/.test(t)) return { kind: "color", label: "颜色", text: t };
  if (/^[{[]/.test(t) && /[\]}]$/.test(t)) return { kind: "json", label: "JSON", text: t };
  const looksErr =
    /\b(error|exception|panic|failed|traceback|segfault|segmentation fault)\b/i.test(t) ||
    /(?:错误|异常|失败)/.test(t);
  if (looksErr && t.length > 40) return { kind: "error", label: "报错", text: t };
  return { kind: "text", label: "文本", text: t };
}

export interface PhoneNotification {
  app: string;
  title: string;
  text: string;
  time: string;
}

interface LyricLine {
  t: number;
  text: string;
}

const WIDGETS: WidgetSlot[] = [
  { id: "media", name: "媒体", status: "已接入" },
  { id: "record", name: "截图", status: "已接入" },
  { id: "clipboard", name: "剪贴板", status: "已接入" },
  { id: "monitor", name: "监控", status: "已接入" },
  { id: "quick", name: "开关", status: "已接入" },
  { id: "phone", name: "手机", status: "已接入" },
  { id: "ai", name: "AI", status: "已接入" },
  { id: "pomodoro", name: "番茄钟", status: "已接入" },
  { id: "weather", name: "天气", status: "已接入" },
  { id: "settings", name: "设置", status: "已接入" },
];

function parseLrc(lrc: string): LyricLine[] {
  const out: LyricLine[] = [];
  for (const raw of lrc.split(/\r?\n/)) {
    const m = raw.match(/\[(\d+):(\d+)(?:\.(\d+))?\](.*)$/);
    if (!m) continue;
    const t =
      Number(m[1]) * 60000 +
      Number(m[2]) * 1000 +
      (m[3] ? Number(m[3].padEnd(3, "0").slice(0, 3)) : 0);
    const text = m[4]
      .replace(/\[(?:\d+:\d+(?:\.\d+)?)\]/g, "")
      .trim();
    if (text) out.push({ t, text });
  }
  return out.sort((a, b) => a.t - b.t);
}

let hoverTimer: number | undefined;
let toastTimer: number | undefined;

export const useIslandStore = defineStore("island", () => {
  // ---- 岛屿形态 ----
  const mode = ref<IslandMode>("compact");
  const activeWidget = ref<string | null>(null);
  const widgets = WIDGETS;
  const pendingScreenshot = ref(false);

  function applyMode(m: IslandMode) {
    mode.value = m;
    void invoke("set_island_mode", { mode: m });
  }
  function expand() {
    activeWidget.value = null;
    window.clearTimeout(hoverTimer);
    if (mode.value !== "expanded") applyMode("expanded");
  }
  function collapse() {
    activeWidget.value = null;
    window.clearTimeout(hoverTimer);
    if (mode.value !== "compact") applyMode("compact");
  }
  /** 鼠标移开延迟折叠，避免误触发（如拖动滑块时划出边界） */
  function scheduleHoverCollapse() {
    window.clearTimeout(hoverTimer);
    hoverTimer = window.setTimeout(() => collapse(), 600);
  }
  function cancelHoverCollapse() {
    window.clearTimeout(hoverTimer);
  }
  function openWidget(id: string) {
    activeWidget.value = id;
    window.clearTimeout(hoverTimer);
    applyMode("widget");
  }
  function backToGrid() {
    activeWidget.value = null;
    window.clearTimeout(hoverTimer);
    applyMode("expanded");
  }

  // ---- 媒体 ----
  const media = ref<MediaInfo | null>(null);
  /** 副媒体（主会话之外的另一路），null 表示没有第二路 */
  const secondaryMedia = ref<SecondaryMediaInfo | null>(null);

  /** 主副媒体互换：打开副媒体应用窗口，把副媒体钉为主会话（岛里显示），原主会话进入挂件 */
  function swapMedia() {
    void invoke("media_swap");
  }
  // 同步挂件可见性给 Rust 热区线程：挂件在岛体外，可见时需扩展非穿透区域才能点击
  watch(
    () => secondaryMedia.value?.title ?? "",
    (title) => {
      void invoke("set_secondary_visible", { visible: title.length > 0 });
    },
    { immediate: true },
  );
  const artBase64 = ref("");
  const currentLyric = ref("");
  const currentLyricNext = ref("");
  const lyrics = ref<LyricLine[]>([]);
  const lyricIndex = ref(-1);
  const lyricDuration = ref(0);
  const lyricError = ref("");
  const desktopLyricsOn = ref(false);
  const estBase = ref(0);
  const estStartedAt = ref(0);
  const lastSync = ref(Date.now());
  const nowTick = ref(Date.now());

  const progressKnown = computed(() => (media.value?.durationMs ?? 0) > 0);

  /** 当前播放位置（毫秒）：SMTC 有进度用插值，否则用本地播放计时估算 */
  const displayPos = computed(() => {
    const m = media.value;
    if (!m) return 0;
    if (progressKnown.value) {
      const extra = m.playing ? Math.max(0, nowTick.value - lastSync.value) : 0;
      return Math.min(m.positionMs + extra, m.durationMs);
    }
    const elapsed = estStartedAt.value ? nowTick.value - estStartedAt.value : 0;
    return Math.min(estBase.value + elapsed, lyricDuration.value || Number.MAX_SAFE_INTEGER);
  });

  // 播放/暂停切换：维护估算计时
  watch(
    () => media.value?.playing,
    (playing) => {
      if (playing) {
        estStartedAt.value = Date.now();
      } else if (estStartedAt.value) {
        estBase.value += Date.now() - estStartedAt.value;
        estStartedAt.value = 0;
      }
    },
  );

  // 曲目变化：拉歌词 + 时长 + 专辑图兜底，重置估算计时
  let lyricFetchSeq = 0;
  watch(
    () => [media.value?.title, media.value?.artist] as const,
    async ([title, artist]) => {
      const seq = ++lyricFetchSeq;
      lyrics.value = [];
      lyricIndex.value = -1;
      currentLyric.value = "";
      currentLyricNext.value = "";
      lyricError.value = "";
      estBase.value = 0;
      estStartedAt.value = media.value?.playing ? Date.now() : 0;
      if (!title) {
        lyricDuration.value = 0;
        return;
      }
      try {
        const res = await invoke<{ lrc: string; durationMs: number; artBase64: string }>(
          "lyrics_fetch",
          { title, artist: artist ?? "" },
        );
        // 曲目已切换（主副媒体快速互换），丢弃过期歌词
        if (seq !== lyricFetchSeq) return;
        lyrics.value = parseLrc(res.lrc);
        lyricDuration.value = res.durationMs;
        if (res.artBase64) artBase64.value = res.artBase64;
      } catch (e) {
        if (seq !== lyricFetchSeq) return;
        lyrics.value = [];
        lyricDuration.value = 0;
        lyricError.value = String(e);
      }
    },
    { immediate: true },
  );

  /** 收到 Rust 媒体事件：更新状态并重置同步时钟。
   *  同曲目且上报进度明显回跳（暂停恢复时部分播放器会报 0）时沿用本地推算位置，防止进度条从头开始 */
  function onMediaEvent(payload: MediaInfo) {
    const prev = media.value;
    const lastPos = displayPos.value;
    const sameTrack =
      prev && prev.title === payload.title && prev.artist === payload.artist;
    if (
      sameTrack &&
      lastPos > 3000 &&
      payload.positionMs < lastPos - 3000 &&
      (payload.durationMs === prev.durationMs || !payload.durationMs)
    ) {
      payload = { ...payload, positionMs: lastPos };
    }
    media.value = payload;
    if (payload.artBase64) artBase64.value = payload.artBase64;
    lastSync.value = Date.now();
    nowTick.value = Date.now();
  }

  // 常驻心跳：驱动插值进度、歌词行推进、桌面歌词推送与番茄钟到点切换
  window.setInterval(() => {
    nowTick.value = Date.now();
    if (
      pomodoro.phase !== "idle" &&
      !pomodoro.paused &&
      pomodoro.endsAt > 0 &&
      nowTick.value >= pomodoro.endsAt
    ) {
      pomoFinishCurrent();
    }
    if (lyrics.value.length && media.value?.playing) {
      const pos = displayPos.value;
      let idx = -1;
      for (let i = 0; i < lyrics.value.length; i += 1) {
        if (lyrics.value[i].t <= pos) idx = i;
        else break;
      }
      if (idx !== lyricIndex.value) {
        lyricIndex.value = idx;
        currentLyric.value = idx >= 0 ? lyrics.value[idx].text : "";
        currentLyricNext.value = lyrics.value[idx + 1]?.text ?? "";
        void tauriEmit("lyric-line", {
          line: currentLyric.value,
          next: currentLyricNext.value,
        });
      }
    }
  }, 500);

  async function toggleDesktopLyrics() {
    const show = !desktopLyricsOn.value;
    await invoke("toggle_desktop_lyrics", { show });
    desktopLyricsOn.value = show;
  }

  // 主窗口：整点报时
  if (getCurrentWebviewWindow().label === "main") {
    window.setInterval(hourlyChime, 20000);
  }

  // ---- AI ----
  const aiState = ref<AiState>("idle");
  function setAiState(state: AiState) {
    aiState.value = state;
  }

  /** 待自动发送的 AI 提示词（报错分析 / 投喂文件总结等场景） */
  const aiPendingPrompt = ref<string | null>(null);
  /** 待审批的 AI 高危操作 */
  const agentApproval = ref<{ id: string; tool: string; detail: string } | null>(null);
  /** AI 正在执行的工具动作（进度提示） */
  const agentStep = ref("");

  function setAgentApproval(req: { id: string; tool: string; detail: string } | null) {
    agentApproval.value = req;
  }

  /** 设置待发送提示词并打开 AI 卡片 */
  function askAi(prompt: string) {
    completeTask("ai");
    aiPendingPrompt.value = prompt;
    openWidget("ai");
  }

  /** 手机回复上下文：点「AI 回复」时记录来源通知，AI 起草后据此直接回复进会话 */
  const phoneReplyCtx = ref<{ app: string; title: string } | null>(null);

  // ---- AI 主动搭话气泡 ----
  const aiBubble = ref<AiBubble | null>(null);
  let bubbleTimer: number | undefined;
  function showAiBubble(bubble: AiBubble, ttlMs = 15000) {
    aiBubble.value = bubble;
    window.clearTimeout(bubbleTimer);
    bubbleTimer = window.setTimeout(() => {
      aiBubble.value = null;
    }, ttlMs);
  }
  function dismissAiBubble() {
    window.clearTimeout(bubbleTimer);
    aiBubble.value = null;
  }

  // ---- 检查更新（Gitee 主通道 / GitHub 备用） ----
  const updateInfo = ref<UpdateCheck | null>(null);
  const updateChecking = ref(false);
  const updateMsg = ref("");

  /**
   * 检查更新。silent=true 为启动静默检查：发现新版本时由 AI 助手气泡轻提醒；
   * silent=false 为设置页手动检查：结果写进 updateMsg 供界面展示
   */
  async function checkUpdate(silent = false) {
    if (updateChecking.value) return;
    updateChecking.value = true;
    updateMsg.value = "";
    try {
      const current = await getVersion().catch(() => "0.0.0");
      const result = await invoke<UpdateCheck>("check_update", { current });
      updateInfo.value = result.hasUpdate ? result : null;
      if (result.hasUpdate) {
        if (silent) {
          showAiBubble(
            {
              kind: "update",
              text: `灵屿发现新版本 v${result.version} 啦，点我进设置看看~`,
              payload: result.version,
            },
            30000,
          );
        }
      } else if (!silent) {
        updateMsg.value = result.source === "none" ? "检查失败，稍后再试" : "已是最新版本";
      }
    } catch (e) {
      if (!silent) updateMsg.value = `检查失败（${String(e)}）`;
    } finally {
      updateChecking.value = false;
    }
  }

  // 主窗口启动 20 秒后静默检查一次更新
  if (getCurrentWebviewWindow().label === "main") {
    window.setTimeout(() => void checkUpdate(true), 20000);
  }

  // ---- 番茄钟 ----
  const pomodoro = reactive({
    phase: "idle" as "idle" | "focus" | "break",
    endsAt: 0,
    pausedRemaining: 0,
    paused: false,
    rounds: 0,
    celebrate: false,
  });

  const pomoRemaining = computed(() => {
    if (pomodoro.phase === "idle") return 0;
    if (pomodoro.paused) return pomodoro.pausedRemaining;
    return Math.max(0, pomodoro.endsAt - nowTick.value);
  });

  function pomoStart(phase: "focus" | "break", minutes: number) {
    pomodoro.phase = phase;
    pomodoro.paused = false;
    pomodoro.pausedRemaining = 0;
    pomodoro.celebrate = false;
    pomodoro.endsAt = Date.now() + minutes * 60000;
  }

  function pomoPause() {
    if (pomodoro.phase === "idle" || pomodoro.paused) return;
    pomodoro.paused = true;
    pomodoro.pausedRemaining = Math.max(0, pomodoro.endsAt - Date.now());
  }

  function pomoResume() {
    if (!pomodoro.paused) return;
    pomodoro.paused = false;
    pomodoro.endsAt = Date.now() + pomodoro.pausedRemaining;
  }

  function pomoStop() {
    pomodoro.phase = "idle";
    pomodoro.paused = false;
    pomodoro.celebrate = false;
    pomodoro.endsAt = 0;
  }

  /** 手动跳过当前阶段（到点时间戳提前，由心跳触发切换） */
  function pomoSkip() {
    if (pomodoro.phase === "idle") return;
    pomodoro.paused = false;
    pomodoro.endsAt = Date.now() - 1;
  }

  /** 番茄钟自然到点后自动切换阶段 */
  function pomoFinishCurrent() {
    if (pomodoro.phase === "focus") {
      addExp(10);
      completeTask("pomo");
      pomodoro.rounds += 1;
      showAiBubble({ kind: "done", text: `第 ${pomodoro.rounds} 个番茄完成！休息一下吧~` }, 20000);
      pomoStart("break", 5);
    } else {
      showAiBubble({ kind: "rest", text: "休息结束，准备开始下一个番茄啦" }, 20000);
      pomoStart("focus", 25);
    }
    pomodoro.celebrate = true;
    window.setTimeout(() => {
      pomodoro.celebrate = false;
    }, 8000);
  }

  // ---- 天气 ----
  const weather = ref<WeatherInfo | null>(null);

  async function refreshWeather() {
    try {
      weather.value = await invoke<WeatherInfo>("weather_fetch");
    } catch {
      // 网络异常时保留上次结果，不打断使用
    }
  }

  // 主窗口：启动拉一次天气，之后每 30 分钟刷新。
  // 注意必须放在 weather 声明之后，否则 TDZ 报错导致启动永远拉不到天气
  if (getCurrentWebviewWindow().label === "main") {
    void refreshWeather().then(dailyGreeting);
    // 启动阶段数据源可能间歇性不通：天气没拿到就持续重试（15 秒一次，至多 1 小时），
    // 拿到即停；正常情况下启动几秒内就能显示定位天气
    let retries = 0;
    const retryTimer = window.setInterval(() => {
      if (weather.value) {
        window.clearInterval(retryTimer);
        return;
      }
      retries += 1;
      if (retries > 240) {
        window.clearInterval(retryTimer);
        return;
      }
      void refreshWeather();
    }, 15000);
    window.setInterval(() => void refreshWeather(), 30 * 60000);
  }

  // ---- 电量：笔记本电池 + 蓝牙设备，空载时显示在岛体天气两侧 ----
  const batteries = ref<BatteryInfo[]>([]);

  async function refreshBatteries() {
    try {
      batteries.value = await invoke<BatteryInfo[]>("battery_status");
    } catch {
      // WMI/COM 偶发失败时保留上次结果
    }
  }

  if (getCurrentWebviewWindow().label === "main") {
    void refreshBatteries();
    window.setInterval(() => void refreshBatteries(), 30000);
  }

  // ---- 团子养成：经验等级 + 每日签到 + 每日任务 ----
  const LEVEL_CAP = 10;
  const LEVEL_TITLES: Record<number, string> = {
    1: "初来乍到",
    2: "蝴蝶结团子",
    3: "学者团子",
    4: "小黄帽团子",
    5: "星星团子",
    6: "皇冠团子",
    7: "元老团子",
    8: "传说团子",
    9: "圣团子",
    10: "满级团子王",
  };
  const ACCESSORY_NAME: Record<number, string> = {
    2: "蝴蝶结",
    3: "圆框眼镜",
    4: "小黄帽",
    5: "小星星",
    6: "皇冠",
  };
  const TASK_NAME: Record<string, string> = {
    pomo: "完成一个番茄钟",
    feed: "投喂团子一次",
    ai: "和 AI 聊一次天",
  };

  /** 到达某级所需的累计经验：第 n 级升级需要 100 + (n-1)*50（100/150/200/250…） */
  function expForLevel(lv: number): number {
    let acc = 0;
    for (let n = 1; n < lv; n++) acc += 100 + (n - 1) * 50;
    return acc;
  }

  interface GrowthSave {
    exp: number;
    level: number;
    lastSignDate: string;
    signStreak: number;
    taskDate: string;
    tasks: { pomo: boolean; feed: boolean; ai: boolean };
  }

  function loadGrowth(): GrowthSave {
    const fresh: GrowthSave = {
      exp: 0,
      level: 1,
      lastSignDate: "",
      signStreak: 0,
      taskDate: "",
      tasks: { pomo: false, feed: false, ai: false },
    };
    try {
      const raw = localStorage.getItem("island-growth");
      if (raw) {
        const p = JSON.parse(raw) as Record<string, unknown>;
        // 旧版存档（points + level 封顶 4）迁移：points 直接转为累计经验，等级按新曲线重算
        if (typeof p.points === "number" && p.points >= 0) {
          fresh.exp = p.points;
        }
        if (
          typeof p.exp === "number" &&
          p.exp >= 0 &&
          typeof p.taskDate === "string"
        ) {
          fresh.exp = p.exp;
          fresh.lastSignDate = String(p.lastSignDate ?? "");
          fresh.signStreak = typeof p.signStreak === "number" ? p.signStreak : 0;
          fresh.taskDate = p.taskDate;
          const t = (p.tasks ?? {}) as Record<string, boolean>;
          fresh.tasks = { pomo: !!t.pomo, feed: !!t.feed, ai: !!t.ai };
        }
      }
    } catch {
      // 数据损坏则从头养成
    }
    fresh.level = levelFromExp(fresh.exp);
    return fresh;
  }

  /** 由累计经验推导等级 */
  function levelFromExp(exp: number): number {
    let lv = 1;
    while (lv < LEVEL_CAP && exp >= expForLevel(lv + 1)) lv += 1;
    return lv;
  }

  const growth = reactive(loadGrowth());
  /** 升级动画驱动：每次升级 +1，MascotBadge 监听后播 3 秒小动画 */
  const levelUpTick = ref(0);

  /** 当前等级信息：lv / 本级起始累计经验 base / 本级所需 need */
  function levelInfo() {
    const lv = growth.level;
    const base = expForLevel(lv);
    const need = lv >= LEVEL_CAP ? 0 : 100 + (lv - 1) * 50;
    return { lv, base, need };
  }

  /** 经验进度（供设置页进度条）：cur / need / percent / 称号 */
  const growthProgress = computed(() => {
    const { lv, base, need } = levelInfo();
    const cur = lv >= LEVEL_CAP ? 1 : growth.exp - base;
    const pct = lv >= LEVEL_CAP ? 100 : Math.min(100, Math.round((cur / Math.max(1, need)) * 100));
    return {
      lv,
      cur: lv >= LEVEL_CAP ? growth.exp : cur,
      need: lv >= LEVEL_CAP ? growth.exp : need,
      pct,
      title: LEVEL_TITLES[lv] ?? "",
      maxed: lv >= LEVEL_CAP,
    };
  });

  function saveGrowth() {
    localStorage.setItem(
      "island-growth",
      JSON.stringify({
        exp: growth.exp,
        level: growth.level,
        lastSignDate: growth.lastSignDate,
        signStreak: growth.signStreak,
        taskDate: growth.taskDate,
        tasks: growth.tasks,
      }),
    );
  }

  /** 加经验：升级时弹气泡 + 庆祝动画（MascotBadge 监听 levelUpTick 播专属小动画） */
  function addExp(n: number, notify = true) {
    const before = growth.level;
    growth.exp += n;
    growth.level = levelFromExp(growth.exp);
    if (growth.level > before) {
      levelUpTick.value += 1;
      const reward = ACCESSORY_NAME[growth.level];
      if (notify) {
        showAiBubble(
          {
            kind: "done",
            text: `团子升到 Lv.${growth.level}（${LEVEL_TITLES[growth.level] ?? ""}）啦！${reward ? `解锁新配饰：${reward}` : "可喜可贺可口可乐"}`,
          },
          12000,
        );
      }
      pomodoro.celebrate = true;
      window.setTimeout(() => {
        pomodoro.celebrate = false;
      }, 4000);
    }
    saveGrowth();
  }

  /** 每日签到：+20 基础经验，连续签到每天额外 +2（封顶 +40） */
  function signToday() {
    const today = new Date().toISOString().slice(0, 10);
    if (growth.lastSignDate === today) return;
    const yest = new Date(Date.now() - 86400000).toISOString().slice(0, 10);
    growth.signStreak = growth.lastSignDate === yest ? growth.signStreak + 1 : 1;
    growth.lastSignDate = today;
    const xp = 20 + Math.min(growth.signStreak - 1, 10) * 2;
    addExp(xp);
    showAiBubble(
      { kind: "done", text: `签到成功！连续签到 ${growth.signStreak} 天，团子 +${xp} 经验` },
      8000,
    );
  }

  /** 每日任务：按天刷新，完成各 +15 经验 */
  function refreshTasks() {
    const today = new Date().toISOString().slice(0, 10);
    if (growth.taskDate !== today) {
      growth.taskDate = today;
      growth.tasks = { pomo: false, feed: false, ai: false };
      saveGrowth();
    }
  }

  function completeTask(id: keyof GrowthSave["tasks"]) {
    refreshTasks();
    if (growth.tasks[id]) return;
    growth.tasks[id] = true;
    addExp(15);
    showAiBubble({ kind: "done", text: `任务完成「${TASK_NAME[id]}」，团子 +15 经验！` }, 6000);
  }

  // ---- 每日开机欢迎 + 整点小剧场 ----
  const FESTIVALS: Record<string, string> = {
    "12-25": "今天是圣诞节，圣诞快乐呀🎄",
    "1-1": "新年快乐！今年也一起加油呀🎆",
    "10-1": "国庆节快乐！",
  };

  function dailyGreeting() {
    const d = new Date();
    const today = d.toDateString();
    if (localStorage.getItem("island-greet-date") === today) return;
    localStorage.setItem("island-greet-date", today);
    addExp(10, false);
    const h = d.getHours();
    const hello =
      h < 5
        ? "还没睡呀？早点休息哦"
        : h < 11
          ? "早呀，新的一天元气满满！"
          : h < 14
            ? "午安~ 记得吃午饭"
            : h < 18
              ? "下午好，起来活动一下眼睛吧"
              : h < 23
                ? "晚上好，今天辛苦啦"
                : "夜深了，团子陪你再战一会儿";
    let tip = "";
    const w = weather.value;
    if (w) {
      if ((w.code >= 51 && w.code <= 67) || (w.code >= 80 && w.code <= 82)) {
        tip = "今天可能有雨，记得带伞";
      } else if (w.temp < 10) {
        tip = "天气挺冷，多穿点";
      } else if (w.temp > 28) {
        tip = "天气热，注意补水防晒";
      }
    }
    const fest = FESTIVALS[`${d.getMonth() + 1}-${d.getDate()}`];
    const text = [hello, tip, fest].filter(Boolean).join(" ");
    window.setTimeout(() => {
      showAiBubble({ kind: "done", text }, 12000);
      pomodoro.celebrate = true;
      window.setTimeout(() => {
        pomodoro.celebrate = false;
      }, 4000);
    }, 3000);
  }

  const CHIME_TEXT: Record<number, string> = {
    8: "八点整，早八人冲鸭！",
    12: "十二点啦，团子打了个大大的哈欠~",
    15: "下午三点，来杯下午茶吧",
    18: "六点整！收拾书包准备下课~",
    22: "晚上十点，别熬太晚哦",
  };

  function hourlyChime() {
    const d = new Date();
    const key = `${d.toDateString()}-${d.getHours()}`;
    if (d.getMinutes() !== 0 || lastChime === key) return;
    lastChime = key;
    if (pomodoro.phase !== "idle" || aiBubble.value) return;
    const h = d.getHours();
    showAiBubble(
      { kind: "rest", text: CHIME_TEXT[h] ?? `整点报时：现在是 ${h} 点整` },
      12000,
    );
  }

  let lastChime = "";

  // ---- 剪贴板嗅探提示 ----
  const clipToast = ref<ClipSniff | null>(null);
  let clipToastTimer: number | undefined;

  function showClipToast(sniff: ClipSniff) {
    clipToast.value = sniff;
    window.clearTimeout(clipToastTimer);
    const ttl = sniff.kind === "code" ? 60000 : 10000;
    clipToastTimer = window.setTimeout(() => {
      clipToast.value = null;
    }, ttl);
  }

  function dismissClipToast() {
    window.clearTimeout(clipToastTimer);
    clipToast.value = null;
  }

  /** 主窗口收到剪贴板更新：嗅探类型并决定是否弹提示 */
  function onClipboardText(text: string) {
    if (mode.value !== "compact" && mode.value !== "expanded") return;
    const sniff = sniffClip(text);
    if (sniff.kind === "code") {
      showClipToast(sniff);
    } else if (sniff.kind === "error") {
      showClipToast(sniff);
      showAiBubble(
        { kind: "error", text: "好像复制到一段报错，要我看看吗？", payload: sniff.text },
        30000,
      );
    } else if (sniff.kind === "url") {
      showClipToast(sniff);
    }
  }

  /** 点击报错气泡 → 交给 AI 分析 */
  function analyzeClipError() {
    if (!aiBubble.value || aiBubble.value.kind !== "error") return;
    const payload = aiBubble.value.payload ?? "";
    dismissAiBubble();
    askAi(
      `我复制了一段程序报错，请帮我分析原因并给出修复建议（用大白话解释）：\n\n${payload.slice(0, 4000)}`,
    );
  }

  // ---- 拖拽投喂 ----
  const feeding = ref(false);
  const dragging = ref(false);

  async function feedFile(path: string) {
    if (feeding.value) return;
    feeding.value = true;
    try {
      const file = await invoke<{
        name: string;
        size: number;
        is_text: boolean;
        content: string;
      }>("ai_read_file", { path });
      showAiBubble({ kind: "done", text: `咕嘟~ 吞下了「${file.name}」，正在消化…` }, 8000);
      // 消化一会儿再打嗝：肚子鼓鼓的一小段动画时间
      window.setTimeout(() => {
        feeding.value = false;
        addExp(10);
        completeTask("feed");
        showAiBubble({ kind: "done", text: "嗝~ 消化好了！总结这就来：" }, 8000);
        const sizeKb = Math.max(1, Math.round(file.size / 1024));
        const body = file.is_text
          ? `文件开头内容：\n${file.content}`
          : "（二进制文件，无法直接读取内容）";
        askAi(
          `我给你投喂了一个文件「${file.name}」（${sizeKb} KB）。${body}\n\n请总结这个文件是什么、有什么用，用大白话说明。`,
        );
      }, 2600);
    } catch (e) {
      feeding.value = false;
      showAiBubble({ kind: "error", text: `这个文件咽不下去…（${String(e)}）` }, 8000);
    }
  }

  // ---- 形象心情 ----
  const mascotMood = computed<MascotMood>(() => {
    if (feeding.value) return "eat";
    if (pomodoro.phase === "focus" && !pomodoro.paused && pomoRemaining.value < 5 * 60000) {
      return "urgent";
    }
    if (pomodoro.celebrate) return "celebrate";
    if (aiBubble.value?.kind === "error") return "curious";
    if (aiBubble.value?.kind === "rest") return "yawn";
    if (aiBubble.value?.kind === "update") return "curious";
    // 没别的事干但音乐在放：跟着节奏摇摆
    if (media.value?.playing) return "dance";
    return "idle";
  });

  // ---- 久坐提醒（仅主窗口运行） ----
  let activeSince = 0;
  window.setInterval(() => {
    if (getCurrentWebviewWindow().label !== "main") return;
    void invoke<number>("get_idle_ms").then((idleMs) => {
      if (idleMs > 5 * 60000) {
        // 离开超过 5 分钟视为已休息
        activeSince = 0;
        return;
      }
      if (!activeSince) {
        activeSince = Date.now();
        return;
      }
      if (Date.now() - activeSince >= 60 * 60000 && !aiBubble.value) {
        activeSince = Date.now();
        showAiBubble({ kind: "rest", text: "连续用电脑一小时啦，起来伸个懒腰吧~" }, 30000);
      }
    });
  }, 30000);
  // ---- 手机 ----
  const phone = reactive({
    device: null as string | null,
    batteryLevel: null as number | null,
    charging: null as boolean | null,
    history: [] as PhoneNotification[],
    toast: null as PhoneNotification | null,
  });

  function showPhoneToast(notif: PhoneNotification) {
    phone.toast = notif;
    window.clearTimeout(toastTimer);
    toastTimer = window.setTimeout(() => {
      phone.toast = null;
    }, 5000);
  }
  function dismissPhoneToast() {
    window.clearTimeout(toastTimer);
    phone.toast = null;
  }

  return {
    mode,
    activeWidget,
    widgets,
    pendingScreenshot,
    media,
    secondaryMedia,
    swapMedia,
    artBase64,
    currentLyric,
    currentLyricNext,
    lyrics,
    lyricIndex,
    lyricDuration,
    lyricError,
    desktopLyricsOn,
    displayPos,
    progressKnown,
    onMediaEvent,
    toggleDesktopLyrics,
    aiState,
    setAiState,
    aiPendingPrompt,
    askAi,
    agentApproval,
    agentStep,
    setAgentApproval,
    aiBubble,
    showAiBubble,
    dismissAiBubble,
    analyzeClipError,
    updateInfo,
    updateChecking,
    updateMsg,
    checkUpdate,
    pomodoro,
    pomoRemaining,
    pomoStart,
    pomoPause,
    pomoResume,
    pomoStop,
    pomoSkip,
    weather,
    refreshWeather,
    batteries,
    clipToast,
    onClipboardText,
    dismissClipToast,
    feeding,
    dragging,
    feedFile,
    mascotMood,
    growth,
    growthProgress,
    levelUpTick,
    levelCap: LEVEL_CAP,
    levelTitles: LEVEL_TITLES,
    taskNames: TASK_NAME,
    signToday,
    completeTask,
    phone,
    phoneReplyCtx,
    showPhoneToast,
    dismissPhoneToast,
    expand,
    collapse,
    scheduleHoverCollapse,
    cancelHoverCollapse,
    openWidget,
    backToGrid,
  };
});
