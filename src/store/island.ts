import { computed, reactive, ref, watch } from "vue";
import { defineStore } from "pinia";
import { invoke } from "@tauri-apps/api/core";
import { emit as tauriEmit, listen } from "@tauri-apps/api/event";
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
  /** SMTC 上报为视频：不匹配歌词、不显示歌词行 */
  isVideo: boolean;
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

/** 官网签名的 Windows 标准版更新信息 */
export interface UpdateCheck {
  hasUpdate: boolean;
  version: string;
  notes: string;
  size: number;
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
  /** 未来 6 小时最大降水概率（%，备用源为 0） */
  rain_6h: number;
  /** 未来 6 小时最大降温幅度（℃，备用源为 0） */
  drop_6h: number;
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
  const fullscreen = ref(false);
  // 视觉形态与原生鼠标热区共用同一个状态，避免小圆点周围仍拦截游戏点击。
  const displayMode = computed(() =>
    fullscreen.value && mode.value === "compact" ? "tiny" : mode.value,
  );
  if (getCurrentWebviewWindow().label === "main") {
    watch(displayMode, (mode) => void invoke("set_island_mode", { mode }), { immediate: true });
  }
  const activeWidget = ref<string | null>(null);
  const widgets = WIDGETS;
  const pendingScreenshot = ref(false);

  function expand() {
    activeWidget.value = null;
    window.clearTimeout(hoverTimer);
    mode.value = "expanded";
  }
  function collapse() {
    activeWidget.value = null;
    window.clearTimeout(hoverTimer);
    mode.value = "compact";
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
    mode.value = "widget";
  }
  function backToGrid() {
    activeWidget.value = null;
    window.clearTimeout(hoverTimer);
    mode.value = "expanded";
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

  // 曲目变化：拉歌词 + 时长 + 专辑图兜底，重置估算计时。
  // SMTC 上报为视频（isVideo）时不拉歌词——看视频被当音乐配歌词
  let lyricFetchSeq = 0;
  watch(
    () => [media.value?.title, media.value?.artist, media.value?.isVideo] as const,
    async ([title, artist, isVideo]) => {
      const seq = ++lyricFetchSeq;
      lyrics.value = [];
      lyricIndex.value = -1;
      currentLyric.value = "";
      currentLyricNext.value = "";
      lyricError.value = "";
      estBase.value = 0;
      estStartedAt.value = media.value?.playing ? Date.now() : 0;
      if (!title || isVideo) {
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

  // 主窗口：整点报时 + 晚间应用时长日报
  if (getCurrentWebviewWindow().label === "main") {
    window.setInterval(hourlyChime, 20000);
    window.setInterval(() => void usageReport(), 60000);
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
    if (fullscreen.value) return; // 全屏免打扰：气泡不弹出（值守记录仍会留存）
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

  // ---- 检查更新（官网标准版） ----
  const updateInfo = ref<UpdateCheck | null>(null);
  const updateChecking = ref(false);
  const updateMsg = ref("");
  // 下载状态留在主窗口，收起设置卡片后再打开仍可继续安装。
  const updateStage = ref<"idle" | "downloading" | "ready" | "installing">("idle");
  const updateProgress = ref(0);
  if (getCurrentWebviewWindow().label === "main") {
    void listen<{ percent: number }>("update-download-progress", e => {
      if (updateStage.value === "downloading") updateProgress.value = e.payload.percent;
    });
  }

  async function downloadStandard() {
    const release = updateInfo.value;
    if (!release || updateChecking.value || updateStage.value !== "idle") return;
    updateProgress.value = 0;
    updateMsg.value = "";
    updateStage.value = "downloading";
    try {
      await invoke("download_update", { version: release.version });
      updateProgress.value = 100;
      updateStage.value = "ready";
    } catch (error) {
      updateMsg.value = String(error);
      updateStage.value = "idle";
      updateInfo.value = null;
    }
  }

  async function installStandard() {
    if (updateStage.value !== "ready" || !updateInfo.value) return;
    updateStage.value = "installing";
    updateMsg.value = "";
    try {
      await invoke("install_update", { version: updateInfo.value.version });
      // 若用户关闭安装向导，允许再次手动启动。
      window.setTimeout(() => {
        if (updateStage.value === "installing") updateStage.value = "ready";
      }, 15000);
    } catch (error) {
      updateStage.value = "idle";
      updateInfo.value = null;
      updateMsg.value = String(error);
    }
  }

  /**
   * 检查更新。silent=true 为启动静默检查：发现新版本时由 AI 助手气泡轻提醒；
   * silent=false 为设置页手动检查：结果写进 updateMsg 供界面展示
   */
  async function checkUpdate(silent = false) {
    if (updateChecking.value || updateStage.value !== "idle" || (silent && updateInfo.value)) return;
    updateChecking.value = true;
    updateMsg.value = "";
    try {
      const result = await invoke<UpdateCheck>("check_update");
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
        updateMsg.value = "已是最新版本";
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
      // 天气突变预警：未来 6 小时降雨概率高 / 明显降温（每天每类一次）
      const w = weather.value;
      if (w.rain_6h >= 50 && alertOncePerDay("rain")) {
        showAiBubble(
          { kind: "rest", text: `未来几小时降雨概率 ${w.rain_6h}%，出门记得带伞哦～` },
          15000,
        );
      }
      if (w.drop_6h >= 6 && alertOncePerDay("drop")) {
        showAiBubble(
          { kind: "rest", text: `未来几小时要降温 ${Math.round(w.drop_6h)}℃，注意添衣别着凉啦～` },
          15000,
        );
      }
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

  // ---- 团子主动预警：低电量充电提醒 + 系统异常（磁盘/内存/CPU）----
  // 每类每天最多提醒一次（localStorage 当日去重）
  function alertOncePerDay(key: string): boolean {
    const today = new Date().toISOString().slice(0, 10);
    const storeKey = `island-alert-${key}`;
    if (localStorage.getItem(storeKey) === today) return false;
    localStorage.setItem(storeKey, today);
    return true;
  }

  function checkLowBattery(list: BatteryInfo[]) {
    for (const b of list) {
      if (b.isInternal || b.percentage > 20 || b.percentage === 0) continue;
      if (!alertOncePerDay(`lowbat-${b.name}`)) continue;
      showAiBubble(
        { kind: "rest", text: `${b.name} 只剩 ${b.percentage}% 电啦，记得给它充电哦～` },
        15000,
      );
    }
  }

  let highCpuStreak = 0;
  let highMemStreak = 0;
  async function checkSystemAlerts() {
    try {
      const s = await invoke<{
        cpu: number;
        memUsedGb: number;
        memTotalGb: number;
        diskFreeGb: number;
      }>("get_monitor_stats");
      if (s.diskFreeGb > 0 && s.diskFreeGb < 5 && alertOncePerDay("disk")) {
        showAiBubble(
          { kind: "rest", text: `主人，系统盘只剩 ${s.diskFreeGb}GB 了，快满啦！记得清理一下～` },
          15000,
        );
      }
      const memPct = s.memTotalGb > 0 ? (s.memUsedGb / s.memTotalGb) * 100 : 0;
      highMemStreak = memPct > 90 ? highMemStreak + 1 : 0;
      if (highMemStreak >= 3 && alertOncePerDay("mem")) {
        showAiBubble(
          { kind: "rest", text: `内存用了 ${Math.round(memPct)}%，电脑有点喘不过气啦，是不是开太多东西了？` },
          15000,
        );
      }
      highCpuStreak = s.cpu > 90 ? highCpuStreak + 1 : 0;
      if (highCpuStreak >= 5 && alertOncePerDay("cpu")) {
        showAiBubble(
          { kind: "rest", text: `CPU 连续高负载 ${Math.round(s.cpu)}%，是不是有什么任务在狂跑？` },
          15000,
        );
      }
    } catch {
      // 采集失败静默，下轮再试
    }
  }

  async function refreshBatteries() {
    try {
      batteries.value = await invoke<BatteryInfo[]>("battery_status");
      checkLowBattery(batteries.value);
    } catch {
      // WMI/COM 偶发失败时保留上次结果
    }
  }

  if (getCurrentWebviewWindow().label === "main") {
    void refreshBatteries();
    void checkSystemAlerts();
    window.setInterval(() => {
      void refreshBatteries();
      void checkSystemAlerts();
    }, 30000);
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
    /** 成就：id → 解锁日期 */
    achievements: Record<string, string>;
    /** 与团子 AI 对话次数 */
    chatCount: number;
    /** 好感度（投喂/签到/聊天都会增加） */
    affinity: number;
    /** 第一次启动日期（陪伴天数） */
    firstDate: string;
  }

  /** 成就表：id → (名称, 描述) */
  const ACHIEVEMENTS: Record<string, { name: string; desc: string }> = {
    first_sign: { name: "初次见面", desc: "第一次签到" },
    sign_7: { name: "风雨无阻", desc: "连续签到 7 天" },
    level_5: { name: "长大了", desc: "团子达到 Lv.5" },
    level_cap: { name: "满级团子王", desc: "团子达到满级" },
    first_standby: { name: "第一班岗", desc: "完成第一次值守" },
    first_meeting: { name: "会议助理", desc: "生成第一份会议纪要" },
    first_rule: { name: "小管家", desc: "创建第一条自动化规则" },
    first_skill: { name: "学会了", desc: "保存第一个技能" },
    chat_100: { name: "话痨搭子", desc: "和团子聊满 100 次" },
  };

  function loadGrowth(): GrowthSave {
    const fresh: GrowthSave = {
      exp: 0,
      level: 1,
      lastSignDate: "",
      signStreak: 0,
      taskDate: "",
      tasks: { pomo: false, feed: false, ai: false },
      achievements: {},
      chatCount: 0,
      affinity: 0,
      firstDate: "",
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
        if (p.achievements && typeof p.achievements === "object") {
          fresh.achievements = p.achievements as Record<string, string>;
        }
        fresh.chatCount = typeof p.chatCount === "number" ? p.chatCount : 0;
        fresh.affinity = typeof p.affinity === "number" ? p.affinity : 0;
        fresh.firstDate = typeof p.firstDate === "string" ? p.firstDate : "";
      }
    } catch {
      // 数据损坏则从头养成
    }
    if (!fresh.firstDate) fresh.firstDate = new Date().toISOString().slice(0, 10);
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
        achievements: growth.achievements,
        chatCount: growth.chatCount,
        affinity: growth.affinity,
        firstDate: growth.firstDate,
      }),
    );
  }

  /** 解锁成就：已有则跳过；新解锁弹气泡庆祝 */
  function unlock(id: string) {
    const meta = ACHIEVEMENTS[id];
    if (!meta || growth.achievements[id]) return;
    growth.achievements[id] = new Date().toISOString().slice(0, 10);
    saveGrowth();
    showAiBubble({ kind: "done", text: `解锁成就「${meta.name}」！${meta.desc}` }, 12000);
  }

  /** 陪伴天数（从 firstDate 起算） */
  const companionDays = computed(() => {
    if (!growth.firstDate) return 1;
    const diff = Date.now() - new Date(`${growth.firstDate}T00:00:00`).getTime();
    return Math.max(1, Math.floor(diff / 86400000) + 1);
  });

  /** AI 对话计数 + 好感度（AiWidget 每次发送成功调用） */
  function bumpChat() {
    growth.chatCount += 1;
    growth.affinity += 1;
    if (growth.chatCount >= 100) unlock("chat_100");
    saveGrowth();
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
    // 等级成就
    if (growth.level >= 5) unlock("level_5");
    if (growth.level >= LEVEL_CAP) unlock("level_cap");
    saveGrowth();
  }

  /** 每日签到：+20 基础经验，连续签到每天额外 +2（封顶 +40）；签到也加好感度 */
  function signToday() {
    const today = new Date().toISOString().slice(0, 10);
    if (growth.lastSignDate === today) return;
    const yest = new Date(Date.now() - 86400000).toISOString().slice(0, 10);
    growth.signStreak = growth.lastSignDate === yest ? growth.signStreak + 1 : 1;
    growth.lastSignDate = today;
    growth.affinity += 2;
    const xp = 20 + Math.min(growth.signStreak - 1, 10) * 2;
    addExp(xp);
    unlock("first_sign");
    if (growth.signStreak >= 7) unlock("sign_7");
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
    window.setTimeout(async () => {
      // 晨报扩展：今日提醒 + 最近值守摘要（有内容才拼进去）
      const extras: string[] = [];
      try {
        const rems = await invoke<
          Array<{ text: string; daily: boolean; hour: number; minute: number }>
        >("reminder_list");
        const today = rems
          .slice(0, 3)
          .map(
            (r) =>
              `${r.daily ? "每天" : ""}${String(r.hour).padStart(2, "0")}:${String(r.minute).padStart(2, "0")} ${r.text}`,
          );
        if (today.length) extras.push(`今日提醒：${today.join("、")}`);
      } catch {
        // 忽略
      }
      const lastStandby = [...standbyLog.value]
        .reverse()
        .find((l) => l.text && !/安静|没有新消息|无新消息/.test(l.text));
      if (lastStandby) {
        extras.push(`最近值守：${lastStandby.time} ${lastStandby.text.slice(0, 60)}`);
      }
      const full = [text, ...extras].filter(Boolean).join(" ");
      showAiBubble({ kind: "done", text: full.slice(0, 300) }, 20000);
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

  /** 晚 21:30 后汇总当天应用使用时长，每天只播报一次 */
  async function usageReport() {
    const d = new Date();
    if (d.getHours() < 21 || (d.getHours() === 21 && d.getMinutes() < 30)) return;
    const key = d.toDateString();
    if (localStorage.getItem("island-usage-report") === key) return;
    localStorage.setItem("island-usage-report", key);
    try {
      const day = await invoke<{ date: string; apps: Record<string, number> }>("usage_today");
      const entries = Object.entries(day.apps)
        .filter(([, s]) => s >= 300)
        .sort((a, b) => b[1] - a[1]);
      if (!entries.length) return;
      const fmt = (s: number) =>
        s >= 3600 ? `${(s / 3600).toFixed(1)}小时` : `${Math.round(s / 60)}分钟`;
      const top = entries
        .slice(0, 3)
        .map(([app, s]) => `${app} ${fmt(s)}`)
        .join("、");
      const rest = entries.slice(3).reduce((t, [, s]) => t + s, 0);
      const total = entries.reduce((t, [, s]) => t + s, 0);
      let text = `今日电脑日报：${top}`;
      if (rest >= 300) text += `，其它 ${fmt(rest)}`;
      if (total >= 36000) text += "。今天用得挺久哦，早点休息~";
      showAiBubble({ kind: "rest", text }, 18000);
    } catch {
      // 统计不可用时静默跳过
    }
  }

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
        growth.affinity += 8;
        saveGrowth();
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

  // ---- 宠物自主模式：隔 8~15 分钟团子自己活动一次（看屏幕/逛网页/陪聊） ----
  const petAutonomous = ref(localStorage.getItem("island-pet-auto") === "1");
  let lastAutoAt = 0;
  let autoBusy = false;

  function togglePetAutonomous(): boolean {
    petAutonomous.value = !petAutonomous.value;
    localStorage.setItem("island-pet-auto", petAutonomous.value ? "1" : "0");
    if (petAutonomous.value) {
      lastAutoAt = 0;
      // 打开开关后 ~20 秒触发第一次活动（不等 60s 轮询）
      window.setTimeout(() => void petAutonomousTick(), 20000);
    }
    return petAutonomous.value;
  }

  async function petAutonomousTick() {
    if (!petAutonomous.value || autoBusy) return;
    if (aiState.value !== "idle") {
      petTrace(`自主跳过：aiState=${aiState.value}`);
      return;
    }
    if (aiBubble.value) {
      petTrace("自主跳过：气泡展示中");
      return; // 有气泡正在展示时不打扰
    }
    const now = Date.now();
    const interval = 8 * 60000 + Math.floor(Math.random() * 7 * 60000);
    if (lastAutoAt && now - lastAutoAt < interval) return;
    lastAutoAt = now;
    petTrace("自主活动触发");
    autoBusy = true;
    aiState.value = "thinking";
    try {
      const timeStr = new Date().toLocaleString("zh-CN", { hour12: false });
      const mood = mascotMood.value;
      const prompt =
        `【自主活动】现在是 ${timeStr}，主人暂时没在跟我说话，我的状态：${mood}。\n` +
        "按照系统提示里的活动菜单挑一样感兴趣的，做成一整套（打开→看→互动→点评，通常 2~5 步），" +
        "优先结合记忆里主人的喜好。最后汇报要说出你看到/发现的具体内容，别只说\"我打开了xx\"。最多 5 次工具。";
      const reply = await invoke<{ content: string }>("ai_agent_send", {
        messages: [{ role: "user", content: prompt }],
        mode: "auto",
      });
      const text = reply.content.trim();
      if (text) {
        showAiBubble({ kind: "done", text }, 12000);
        addExp(3);
      }
    } catch (e) {
      const s = String(e);
      if (s.includes("API Key")) {
        petAutonomous.value = false;
        localStorage.setItem("island-pet-auto", "0");
        showAiBubble({ kind: "error", text: "团子想自己活动，但还没配置 AI 接口，先去 AI 设置填好 API Key 吧" }, 10000);
      }
    } finally {
      aiState.value = "idle";
      autoBusy = false;
    }
  }

  if (getCurrentWebviewWindow().label === "main") {
    window.setInterval(() => void petAutonomousTick(), 60000);
  }

  // ---- 持续任务引擎：模型 start_activity 后每 30 秒自动推进，岛收起也照跑 ----
  const petTask = ref<{ desc: string; steps: number } | null>(null);

  // ---- 岛体动画速度：slow/normal/fast/off（设置里可调，localStorage 持久化）----
  const animSpeed = ref(localStorage.getItem("island-anim") || "normal");
  function setAnimSpeed(v: string) {
    animSpeed.value = v;
    localStorage.setItem("island-anim", v);
  }

  // ---- 代主人值守：布防后 3 分钟无操作解锁代回复，检测到主人回来立即停 ----
  // 布防状态持久化：应用重启/页面热重载后不丢
  const petStandby = reactive({
    armed: localStorage.getItem("island-pet-standby") === "1",
    replying: false,
  });
  let petBusy = false;
  let tickCount = 0;
  let taskFailCount = 0;
  let standbyRounds = 0; // 已执行的值守轮数
  const standbySession: string[] = []; // 本次值守每轮汇报，主人回来时汇总播报

  // 值守记录（持久化）：每轮汇报存档，AI 设置面板可回看
  const standbyLog = ref<{ time: string; text: string }[]>(
    (() => {
      try {
        return JSON.parse(localStorage.getItem("island-standby-log") ?? "[]") as {
          time: string;
          text: string;
        }[];
      } catch {
        return [];
      }
    })(),
  );
  function pushStandbyLog(text: string) {
    if (!text.trim()) return;
    standbyLog.value.push({
      time: new Date().toLocaleString("zh-CN", { hour12: false }).slice(5, 16),
      text: text.slice(0, 140),
    });
    if (standbyLog.value.length > 50) {
      standbyLog.value = standbyLog.value.slice(-50);
    }
    localStorage.setItem("island-standby-log", JSON.stringify(standbyLog.value));
  }
  // 调试时间线：持久化到 localStorage + 落盘 pet_debug.log（应用重启后仍可回溯）
  const petLog: string[] = (() => {
    try {
      const raw = localStorage.getItem("island-pet-log");
      return raw ? (JSON.parse(raw) as string[]) : [];
    } catch {
      return [];
    }
  })();
  function petTrace(msg: string) {
    const line = `${new Date().toLocaleTimeString("zh-CN", { hour12: false })} ${msg}`;
    petLog.push(line);
    if (petLog.length > 60) petLog.shift();
    try {
      localStorage.setItem("island-pet-log", JSON.stringify(petLog));
    } catch {
      // 写满忽略
    }
    (window as unknown as { __petLog?: string[] }).__petLog = petLog;
    void invoke("pet_log_write", { line }).catch(() => {});
  }

  /** 手动布防/撤防（设置页开关，不经过模型） */
  function togglePetStandby(): boolean {
    petStandby.armed = !petStandby.armed;
    if (!petStandby.armed) petStandby.replying = false;
    localStorage.setItem("island-pet-standby", petStandby.armed ? "1" : "0");
    petTrace(`布防切换：armed=${petStandby.armed}`);
    showAiBubble(
      {
        kind: petStandby.armed ? "update" : "done",
        text: petStandby.armed
          ? "好，你去忙吧～3 分钟没回我，我就替你盯着微信/QQ 礼貌回复哦"
          : "值守撤啦",
      },
      12000,
    );
    return petStandby.armed;
  }

  function savePetTask(t: { desc: string; steps: number } | null) {
    if (t) localStorage.setItem("island-pet-task", JSON.stringify(t));
    else localStorage.removeItem("island-pet-task");
  }

  function stopPetTask() {
    if (petTask.value) showAiBubble({ kind: "done", text: "持续任务停下来啦" }, 8000);
    petTask.value = null;
    savePetTask(null);
  }

  /** 持续任务推进一步：交给 auto 模式（安全白名单），任务可自行宣布完成 */
  async function petTaskStep(desc: string, steps: number) {
    const reply = await invoke<{ content: string }>("ai_agent_send", {
      messages: [
        {
          role: "user",
          content:
            `【持续任务·第${steps}步】任务：${desc}。检查当前进展并继续推进（look_screen 看状态、滚动/按键/切窗口/开网页等都在安全白名单内）。` +
            "如果任务已自然完成或再继续没有意义，明确回复「任务完成」并调用 stop_activity。" +
            "最多 3 次工具，最后用一句不超过 40 字的话汇报进展。",
        },
      ],
      mode: "auto",
    });
    return reply.content.trim();
  }

  /** 值守一轮：查微信/QQ 未读并代回复（standby 模式解锁输入工具） */
  async function petStandbyRound() {
    // 前置检查：聊天软件没运行就没有消息可回，直接跳过本轮，
    // 也绝不替主人启动 QQ/微信（值守模式 Rust 侧禁 launch_app）
    let chatRunning = true;
    try {
      chatRunning = await invoke<boolean>("chat_apps_running");
    } catch {
      chatRunning = true; // 命令异常时不拦，交给模型按 list_windows 判断
    }
    if (!chatRunning) {
      petTrace("值守跳过：QQ/微信未运行");
      return "聊天软件都没在运行，没有消息要回，安静待机中～";
    }
    const reply = await invoke<{ content: string }>("ai_agent_send", {
      messages: [
        {
          role: "user",
          content:
            "【代主人值守】检查微信/QQ 有没有新消息。上一轮已经激活过 QQ 时直接 activate_window('QQ')，不必再 list_windows。" +
            "若聊天软件没在运行就如实汇报安静，严禁启动它们。" +
            "look_screen 看当前界面：若是消息列表（主面板）而非聊天对话界面，先 mouse_click 点击有未读标记的会话条目打开聊天界面，再 look_screen 确认底部输入框出现；列表里没有未读会话就直接汇报安静，什么都不要动。" +
            "只要发现新消息，一律逐条回复：用团子的口吻写一句简短、自然、有变化的应酬话（措辞别重复，可带表情符号），" +
            "对方追问身份也照样应酬（如「我是他家的小团子呀，他忙完就来」），不要因为内容而沉默。" +
            "发送用 send_text(text)：自动定位输入框、点击、打字、回车，无需坐标；聊天界面没打开时严禁 send_text；报错就按错误提示处理；" +
            "发送后必须 look_screen 核对聊天记录里出现你发的消息，没出现就再 send_text 一次（最多重试 2 次），" +
            "没亲眼看到发出严禁谎报已发送。" +
            "绝不替主人做承诺、谈正事、发文件、转账。最多 6 次工具。" +
            "最后汇报必须包含三件事：这轮替主人回了什么话、对方说了什么、有没有还没回的新消息。没消息就只说安静。",
        },
      ],
      mode: "standby",
    });
    return reply.content.trim();
  }

  async function petEngineTick() {
    if (petBusy) return;
    tickCount += 1;

    // 1) 持续任务推进
    if (petTask.value) {
      const t = petTask.value;
      petBusy = true;
      aiState.value = "thinking";
      try {
        t.steps += 1;
        savePetTask(t);
        const text = await petTaskStep(t.desc, t.steps);
        if (text) showAiBubble({ kind: "done", text }, 10000);
        taskFailCount = 0;
        if (/任务完成|做完了|已完成/.test(text)) {
          petTask.value = null;
          savePetTask(null);
        }
      } catch {
        taskFailCount += 1;
        if (taskFailCount >= 3) {
          petTask.value = null;
          savePetTask(null);
          showAiBubble({ kind: "error", text: "持续任务连续出错，先停下来了，回头再让我继续吧" }, 10000);
        }
      } finally {
        aiState.value = "idle";
        petBusy = false;
      }
    }

    // 2) 代主人值守状态机：3 分钟无操作 → 接管；真实操作（排除团子自己的注入，由 Rust 侧精确记录）→ 停
    // 番茄钟专注或自动化规则「值守静默」期间不接管也不推进，条件解除自动恢复
    const focusSilent =
      (pomodoro.phase === "focus" && !pomodoro.paused) || standbySilent.value;
    try {
      const idle = await invoke<number>("get_idle_ms");
      const lastInject = await invoke<number>("pet_last_inject_at");
      const injectDiffSec = lastInject > 0 ? Math.round((Date.now() - lastInject) / 1000) : 9999;
      if (petStandby.armed && !petStandby.replying && !focusSilent && idle >= 180000) {
        petStandby.replying = true;
        standbyRounds = 0;
        standbySession.length = 0;
        petTrace(`接管：idle=${Math.round(idle / 1000)}s`);
        showAiBubble({ kind: "update", text: "3 分钟没回我，我开始替你盯着消息啦；你一回来我就停" }, 12000);
      }
      const userReallyBack = idle < 30000 && injectDiffSec > 45;
      if (petStandby.replying && userReallyBack) {
        // 只停当前值守，布防保持常开（撤防需手动操作）
        petStandby.replying = false;
        petTrace(`判定主人回来：idle=${Math.round(idle / 1000)}s 距团子上次注入=${injectDiffSec}s（值守结束，布防保持）`);
        const report = standbySession.length
          ? standbySession.slice(-3).join("；").slice(0, 220)
          : "期间没有新消息，一切安静";
        showAiBubble({ kind: "done", text: `回来啦！值守汇报：${report}` }, 30000);
      }
      // 固定冷却节拍：距团子最近一次模拟输入超过 12 秒即可开下一轮（tick 每 30 秒检查）
      if (petStandby.replying && !focusSilent && idle >= 15000 && injectDiffSec > 12) {
        petTrace(`值守轮${standbyRounds + 1}启动：idle=${Math.round(idle / 1000)}s`);
        petBusy = true;
        aiState.value = "thinking";
        try {
          const text = await petStandbyRound();
          standbyRounds += 1;
          petTrace(`值守轮完成：${text.slice(0, 60)}`);
          standbySession.push(text.slice(0, 80));
          pushStandbyLog(text);
          unlock("first_standby");
          if (text && !/安静|没有新消息|无新消息/.test(text)) {
            showAiBubble({ kind: "done", text }, 10000);
          }
        } catch (e) {
          petTrace(`值守轮失败：${String(e).slice(0, 80)}`);
          showAiBubble({ kind: "error", text: `值守这轮出了点问题：${String(e).slice(0, 50)}` }, 8000);
        } finally {
          aiState.value = "idle";
          petBusy = false;
        }
      }
    } catch {
      // get_idle_ms 失败忽略
    }
  }

  async function initPetEngine() {
    // 恢复持久化的持续任务（应用重启/热重载后接着跑）
    try {
      const raw = localStorage.getItem("island-pet-task");
      if (raw) {
        const t = JSON.parse(raw) as { desc: string; steps: number };
        if (t?.desc) petTask.value = t;
      }
    } catch {
      // 数据损坏忽略
    }
    await listen<{ action: string; desc?: string }>("pet-activity", (e) => {
      if (e.payload.action === "start" && e.payload.desc) {
        petTask.value = { desc: e.payload.desc, steps: 0 };
        savePetTask(petTask.value);
        taskFailCount = 0;
        showAiBubble({ kind: "done", text: `好耶！开始【${e.payload.desc}】，不说停我就一直做哦~` }, 10000);
      } else if (e.payload.action === "stop") {
        stopPetTask();
      }
    });
    await listen<{ action: string }>("pet-standby", (e) => {
      petTrace(`模型触发 standby_reply：${e.payload.action}`);
      if (e.payload.action === "arm") {
        if (!petStandby.armed) void togglePetStandby();
      } else if (petStandby.armed) {
        void togglePetStandby();
      }
    });
    // 通知驱动接管：布防期间收到聊天类应用通知 → 2 分钟无操作即接管（有操作则取消本次）
    let toastTimer: number | undefined;
    await listen<{ app: string }>("pet-toast", (e) => {
      if (!petStandby.armed || petStandby.replying) return;
      if ((pomodoro.phase === "focus" && !pomodoro.paused) || standbySilent.value) {
        petTrace(`专注/规则静默：${e.payload.app} 通知暂不接管`);
        return;
      }
      petTrace(`通知到达：${e.payload.app}`);
      showAiBubble({ kind: "update", text: `${e.payload.app} 来新消息啦～ 2 分钟没动静我就去替你回` }, 8000);
      window.clearTimeout(toastTimer);
      const payload = e.payload;
      toastTimer = window.setTimeout(() => void notifyTakeover(payload), 120000);
    });
  }

  /** 通知触发接管：确认 2 分钟内无键鼠操作后，开始值守 */
  async function notifyTakeover(payload: { app: string }) {
    if (!petStandby.armed || petStandby.replying || petBusy) return;
    const idle = await invoke<number>("get_idle_ms").catch(() => 999999);
    if (idle < 115000) {
      petTrace(`通知接管取消：用户有操作 idle=${Math.round(idle / 1000)}s`);
      return;
    }
    petStandby.replying = true;
    standbyRounds = 0;
    standbySession.length = 0;
    petTrace(`通知触发接管：${payload.app} idle=${Math.round(idle / 1000)}s`);
    showAiBubble({ kind: "update", text: `${payload.app} 来消息了你也没动静，我去替你回了哈~` }, 12000);
    petBusy = true;
    aiState.value = "thinking";
    try {
      // 前置检查：通知触发 2 分钟后聊天软件可能已被关掉，没运行就跳过
      let chatRunning = true;
      try {
        chatRunning = await invoke<boolean>("chat_apps_running");
      } catch {
        chatRunning = true;
      }
      if (!chatRunning) {
        petTrace("通知接管跳过：QQ/微信未运行");
        return;
      }
      const reply = await invoke<{ content: string }>("ai_agent_send", {
        messages: [
          {
            role: "user",
            content:
              `【代主人值守·通知触发】${payload.app} 刚刚有新消息弹出，主人 2 分钟没有操作。` +
              "若聊天软件没在运行就如实汇报安静，严禁启动它们。" +
              "activate_window('QQ' 或微信) 激活主面板 → look_screen 看当前界面：若是消息列表而非聊天对话界面，先 mouse_click 点击有未读标记的会话条目打开聊天界面，再 look_screen 确认底部输入框出现；没有未读会话就汇报安静什么都不要动 → " +
              "send_text(回复内容)：自动点击底部输入框、打字、回车，无需坐标；聊天界面没打开时严禁 send_text；报错就按提示重试；" +
              "发送后 look_screen 核对聊天记录里出现你发的消息，没出现就再 send_text 一次（最多重试 2 次），没亲眼看到发出严禁谎报已发送。" +
              "顺带处理其他未读。最多 6 次工具。" +
              "最后汇报包含：回了什么话、对方说了什么、有没有未回的消息。",
          },
        ],
        mode: "standby",
      });
      const text = reply.content.trim();
      standbyRounds += 1;
      standbySession.push(text.slice(0, 80));
      pushStandbyLog(text);
      petTrace(`通知接管轮完成：${text.slice(0, 60)}`);
      if (text) showAiBubble({ kind: "done", text }, 12000);
    } catch (e) {
      petTrace(`通知接管轮失败：${String(e).slice(0, 80)}`);
      showAiBubble({ kind: "error", text: `值守这轮出了点问题：${String(e).slice(0, 50)}` }, 8000);
    } finally {
      aiState.value = "idle";
      petBusy = false;
    }
  }

  if (getCurrentWebviewWindow().label === "main") {
    void initPetEngine();
    // 10 秒一查：值守轮/通知触发的响应更及时
    window.setInterval(() => void petEngineTick(), 10000);
  }

  // ---- 全屏模式 + 锁屏自动值守 ----
  // 全屏事件：Rust 2 秒轮询前台窗口，状态变化才推送
  if (getCurrentWebviewWindow().label === "main") {
    void listen<boolean>("island-fullscreen", (e) => {
      fullscreen.value = e.payload;
      if (e.payload) {
        collapse();
        dismissAiBubble();
      }
    });
    // 锁屏 = 主人离开的准确信号：布防中直接进入值守（无需等 3 分钟空闲）
    // 解锁交给既有"判定主人回来"逻辑自动停手播简报
    void listen("session-lock", () => {
      if (petStandby.armed && !petStandby.replying && !standbySilent.value) {
        petStandby.replying = true;
        petTrace("锁屏：自动进入值守");
      }
    });
    void listen("session-unlock", () => {
      petTrace("解锁：主人回来了");
    });
    // 划词唤起：Ctrl+Alt+Q 抓取选中文本，团子气泡内直接解读
    let clipAsking = false;
    void listen<string>("clip-ask", async (e) => {
      const text = (e.payload ?? "").trim();
      if (clipAsking || !text) return;
      clipAsking = true;
      showAiBubble({ kind: "rest", text: "团子正在看你选中的内容…" }, 4000);
      try {
        const reply = await invoke<{ content: string }>("ai_chat", {
          messages: [
            {
              role: "user",
              content:
                `主人在电脑上选中了这段内容，请用一两句话帮他处理：英文或代码给中文解释，` +
                `中文长文给一句话总结，看着像疑问就直接回答。\n\n${text.slice(0, 1500)}`,
            },
          ],
        });
        const out = reply.content.trim().slice(0, 220) || "（团子没想出怎么解读它…）";
        showAiBubble({ kind: "done", text: out }, 20000);
      } catch {
        showAiBubble({ kind: "error", text: "团子网络不太好，划词解读失败了…" }, 8000);
      } finally {
        clipAsking = false;
      }
    });
    // 自然语言提醒到期：气泡播报
    void listen<string>("reminder-due", (e) => {
      showAiBubble({ kind: "update", text: `⏰ 提醒：${e.payload}` }, 30000);
    });
    // 网页更新盯梢：关注页面内容变化
    void listen<{ url: string; note: string }>("webwatch-update", (e) => {
      const note = e.payload.note || e.payload.url;
      showAiBubble({ kind: "update", text: `叮！你盯的「${note}」有更新啦，快去看看～` }, 20000);
    });
    // 前台应用变化：自动化规则匹配（静音/值守静默）
    void listen<string>("island-foreground", (e) => {
      void applyAutoRules(e.payload ?? "");
    });
    // 会议模式：开始 / 结束 / 纪要
    void listen<string>("meeting-start", (e) => {
      meeting.active = true;
      meeting.app = e.payload;
      showAiBubble(
        { kind: "update", text: `检测到「${e.payload}」会议，已开始记录，结束后给你出纪要～` },
        15000,
      );
    });
    void listen<{ cancelled: boolean }>("meeting-end", (e) => {
      meeting.active = false;
      meeting.app = "";
      if (e.payload.cancelled) {
        showAiBubble({ kind: "rest", text: "会议记录已停止。" }, 3000);
        return;
      }
      showAiBubble({ kind: "rest", text: "会议结束啦，团子正在整理纪要，稍等一下…" }, 12000);
    });
    void listen<{ app: string; summary: string }>("meeting-summary", (e) => {
      showAiBubble({ kind: "done", text: String(e.payload.summary).slice(0, 400) }, 60000);
      pushStandbyLog(`会议纪要（${e.payload.app}）：${String(e.payload.summary).slice(0, 100)}`);
      unlock("first_meeting");
    });
  }

  // ---- 自动化规则：某应用在前台时自动静音 / 值守静默 ----
  const autoRules = ref<
    Array<{ id: string; match_app: string; mute_media: boolean; standby_silent: boolean }>
  >([]);
  /** 规则命中「值守静默」时为 true，值守状态机据此停手 */
  const standbySilent = ref(false);
  let ruleMuted = false;
  let ruleSavedVolume = 40;

  async function loadRules() {
    try {
      autoRules.value = await invoke<
        Array<{ id: string; match_app: string; mute_media: boolean; standby_silent: boolean }>
      >("rule_list");
      if (autoRules.value.length) unlock("first_rule");
    } catch {
      autoRules.value = [];
    }
  }
  async function removeRule(id: string) {
    await invoke("rule_remove", { id });
    await loadRules();
  }

  /** 前台应用变化：命中规则执行动作，切走自动恢复音量 */
  async function applyAutoRules(appName: string) {
    const name = appName.toLowerCase();
    const hit = autoRules.value.find((r) => name.includes(r.match_app.toLowerCase()));
    standbySilent.value = hit?.standby_silent ?? false;
    if (hit?.mute_media && !ruleMuted) {
      const vol = await invoke<{ volume: number; muted: boolean }>("get_volume").catch(
        () => null,
      );
      if (vol && !vol.muted) ruleSavedVolume = vol.volume;
      await invoke("set_volume", { level: 0 }).catch(() => null);
      ruleMuted = true;
      petTrace(`规则生效：「${name}」在前台，已静音`);
    } else if (!hit?.mute_media && ruleMuted) {
      await invoke("set_volume", { level: ruleSavedVolume }).catch(() => null);
      ruleMuted = false;
      petTrace(`规则解除：离开规则应用，恢复音量 ${ruleSavedVolume}`);
    }
  }
  void loadRules();

  // ---- 会议模式：确认入会后自动静音+转写，结束生成纪要 ----
  const meeting = reactive({ enabled: true, active: false, app: "" });
  async function loadMeeting() {
    const st = await invoke<{
      enabled: boolean;
      active: boolean;
      app: string;
      transcript_len: number;
    }>("meeting_status").catch(() => null);
    if (st) {
      meeting.enabled = st.enabled;
      meeting.active = st.active;
      meeting.app = st.app;
    }
  }
  function toggleMeeting() {
    meeting.enabled = !meeting.enabled;
    void invoke("meeting_set_enabled", { enabled: meeting.enabled });
  }
  void loadMeeting();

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

  // ---- 久坐/喝水提醒（仅主窗口运行；间隔在设置里调，0=关闭） ----
  const healthMins = ref(Number(localStorage.getItem("island-health-mins") ?? 60) || 0);
  function setHealthMins(n: number) {
    healthMins.value = n;
    localStorage.setItem("island-health-mins", String(n));
    activeSince = 0;
  }
  let activeSince = 0;
  let healthRound = 0;
  const HEALTH_MSGS = [
    "连续用电脑一阵子啦，起来伸个懒腰，活动活动~",
    "记得喝口水哦，团子帮你看着水杯（其实帮不上）",
    "该起身走两步啦，顺便让眼睛看看远处休息一下",
    "喝口水 + 站起来晃两下，回来团子还在原地等你~",
  ];
  window.setInterval(() => {
    if (getCurrentWebviewWindow().label !== "main") return;
    if (healthMins.value <= 0) return;
    // 番茄钟自带休息节奏，专注期间不叠加提醒
    if (pomodoro.phase !== "idle") return;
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
      if (Date.now() - activeSince >= healthMins.value * 60000 && !aiBubble.value) {
        activeSince = Date.now();
        showAiBubble(
          { kind: "rest", text: HEALTH_MSGS[healthRound++ % HEALTH_MSGS.length] },
          30000,
        );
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
    displayMode,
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
    updateStage,
    updateProgress,
    downloadStandard,
    installStandard,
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
    petAutonomous,
    togglePetAutonomous,
    petTask,
    animSpeed,
    setAnimSpeed,
    fullscreen,
    standbyLog,
    autoRules,
    loadRules,
    removeRule,
    standbySilent,
    meeting,
    toggleMeeting,
    healthMins,
    setHealthMins,
    bumpChat,
    unlockAchievement: unlock,
    achievementList: ACHIEVEMENTS,
    companionDays,
    petStandby,
    stopPetTask,
    togglePetStandby,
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
