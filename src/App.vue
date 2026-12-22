<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import type { Component } from "vue";
import { useIslandStore } from "./store/island";
import MarqueeText from "./components/MarqueeText.vue";
import SvgIcon from "./components/SvgIcon.vue";
import { wmoKind } from "./components/iconPaths";
import MascotBadge from "./mascot/MascotBadge.vue";
import ClipboardWidget from "./widgets/ClipboardWidget.vue";
import MonitorWidget from "./widgets/MonitorWidget.vue";
import CaptureWidget from "./widgets/CaptureWidget.vue";
import QuickToggleWidget from "./widgets/QuickToggleWidget.vue";
import MediaWidget from "./widgets/MediaWidget.vue";
import AiWidget from "./widgets/AiWidget.vue";
import PhoneWidget from "./widgets/PhoneWidget.vue";
import SettingsWidget from "./widgets/SettingsWidget.vue";
import PomodoroWidget from "./widgets/PomodoroWidget.vue";
import WeatherWidget from "./widgets/WeatherWidget.vue";
import PlaceholderWidget from "./widgets/PlaceholderWidget.vue";
import LyricOverlay from "./LyricOverlay.vue";
import { getCurrentWebviewWindow as currentWin } from "@tauri-apps/api/webviewWindow";

const island = useIslandStore();
const shell = ref<HTMLElement>();
let morph: Animation | undefined;
let morphId = 0;

// 收起时宽度为 auto，先测量新旧布局，快速反向时从当前帧接续。
watch(() => island.displayMode, async (to, from) => {
  const el = shell.value;
  if (!el) return;
  const id = ++morphId;
  const before = el.getBoundingClientRect();
  const radius = getComputedStyle(el).borderTopLeftRadius;
  morph?.cancel();
  await nextTick();
  if (id !== morphId || !el.isConnected || island.animSpeed === "off" ||
      matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  const after = el.getBoundingClientRect();
  const duration = island.animSpeed === "fast" ? 230 : island.animSpeed === "slow" ? 700 : 460;
  const box = (width: number, height: number, r: string) => ({
    width: width + "px", height: height + "px", minWidth: "0px", borderRadius: r,
  });
  const frames: Keyframe[] = [box(before.width, before.height, radius)];
  if (to === "tiny" && before.width > 100) {
    frames.push({ ...box(66, 42, "21px"), offset: 0.78 });
  } else if (from === "tiny" && before.width < 66 && to === "expanded") {
    frames.push({ ...box(192, 66, "32px"), offset: 0.23 });
  }
  frames.push(box(after.width, after.height, getComputedStyle(el).borderTopLeftRadius));
  morph = el.animate(frames, { duration, easing: to === "tiny"
    ? "cubic-bezier(.36,0,.17,1)" : "cubic-bezier(.2,.76,.2,1)" });
}, { flush: "pre" });
onUnmounted(() => { morphId++; morph?.cancel(); });

// 桌面歌词窗口：只渲染歌词条
const isLyricsWindow = currentWin().label === "lyrics";

const REAL_WIDGETS: Record<string, Component> = {
  clipboard: ClipboardWidget,
  monitor: MonitorWidget,
  record: CaptureWidget,
  quick: QuickToggleWidget,
  media: MediaWidget,
  ai: AiWidget,
  phone: PhoneWidget,
  pomodoro: PomodoroWidget,
  weather: WeatherWidget,
  settings: SettingsWidget,
};

const PLACEHOLDER_TEXT: Record<string, string> = {};

const activeComp = computed<Component | null>(() => {
  if (!island.activeWidget) return null;
  return REAL_WIDGETS[island.activeWidget] ?? PlaceholderWidget;
});

const activePlaceholder = computed(
  () => PLACEHOLDER_TEXT[island.activeWidget ?? ""] ?? "开发中",
);

const activeTitle = computed(
  () => island.widgets.find((w) => w.id === island.activeWidget)?.name ?? "",
);

// 收起态的封面缩略图
const compactArtUrl = computed(() => {
  if (!island.media?.hasArt || !island.artBase64) return "";
  return `data:image/png;base64,${island.artBase64}`;
});

// 收起态文字：音乐（能匹配到歌词）显示实时歌词，视频/无歌词显示名称。
// 媒体暂停时不占用收起态（双媒体都暂停时回落到天气/默认标题）
const compactMediaText = computed(() => {
  const m = island.media;
  if (!m || !m.title || !m.playing) return "";
  if (island.currentLyric) return island.currentLyric;
  return `${m.title} · ${m.artist || m.app}`;
});

// 收起态文字优先级：番茄钟 > 天气 > 媒体 > 默认标题
const compactPomoText = computed(() => {
  const p = island.pomodoro;
  if (p.phase === "idle") return "";
  const total = Math.ceil(island.pomoRemaining / 1000);
  const mm = String(Math.floor(total / 60)).padStart(2, "0");
  const ss = String(total % 60).padStart(2, "0");
  return `${mm}:${ss}${p.phase === "break" ? " 休息" : ""}${p.paused ? " 已暂停" : ""}`;
});

const pomoIcon = computed(() => {
  const p = island.pomodoro;
  if (p.paused) return "pause";
  return p.phase === "focus" ? "timer" : "coffee";
});

const weatherIcon = computed(() => wmoKind(island.weather?.code ?? 3));

const compactWeatherText = computed(() => {
  const w = island.weather;
  if (!w || compactMediaText.value) return "";
  return `${Math.round(w.temp)}° ${w.city}`;
});

// ---- 电量显示（空载时并排在天气左侧；后端已稳定排序，位置固定不轮播）----
// 圆环电量：图标居圆内，圆环进度=电量，具体读数在圆下方
const RING_CIRC = 2 * Math.PI * 12.5;
const laptopBattery = computed(() => island.batteries.find((b) => b.isInternal) ?? null);
const btBatteries = computed(() => island.batteries.filter((b) => !b.isInternal));
/** 收起态电量 chips：笔记本优先 + 最多 4 个蓝牙设备，位置固定 */
const batteryChips = computed(() => {
  const list: { name: string; percentage: number; icon: string }[] = [];
  const lb = laptopBattery.value;
  if (lb) {
    list.push({
      name: lb.name,
      percentage: lb.percentage,
      icon: lb.charging ? "battery-charging" : "battery",
    });
  }
  for (const b of btBatteries.value.slice(0, 4)) {
    list.push({ name: b.name, percentage: b.percentage, icon: deviceIcon(b) });
  }
  return list;
});
/** 按设备名推断图标 */
function deviceIcon(b: { name: string }): string {
  const n = b.name.toLowerCase();
  if (/mouse|鼠标/.test(n)) return "mouse";
  if (/keyboard|键盘/.test(n)) return "keyboard";
  if (/headset|headphone|耳麦|耳机/.test(n)) return "headset";
  return "bluetooth";
}

/** 点击剪贴板提示条：链接直接打开，其余仅关闭 */
function onClipToastClick() {
  const toast = island.clipToast;
  island.dismissClipToast();
  if (!toast) return;
  if (toast.kind === "url") {
    void invoke("open_url", { url: toast.text });
    return;
  }
  // 其余类型点击即交给团子加工（代码解释/报错分析/内容总结）
  const promptByKind: Record<string, string> = {
    code: "帮主人解释这段内容的用途（是验证码就说明它大概是什么）：",
    error: "帮主人分析这个报错的原因和解决方法：",
    json: "帮主人解释这个 JSON 的结构和用途：",
  };
  const prompt = `${promptByKind[toast.kind] ?? "帮主人一句话总结这段内容："}\n\n${toast.text.slice(0, 1500)}`;
  island.showAiBubble({ kind: "rest", text: "团子正在处理剪贴板内容…" }, 4000);
  void invoke<{ content: string }>("ai_chat", { messages: [{ role: "user", content: prompt }] })
    .then((reply) => {
      island.showAiBubble(
        { kind: "done", text: reply.content.trim().slice(0, 220) || "（没总结出什么…）" },
        20000,
      );
    })
    .catch(() => {
      island.showAiBubble({ kind: "error", text: "团子网络不太好，处理失败了…" }, 8000);
    });
}

// ---- 岛体右键自定义菜单（拦截 WebView2 原生网页菜单）----
const ctxMenu = ref<{ x: number; y: number } | null>(null);
const ctxAutostart = ref(false);

function onContextMenu(e: MouseEvent) {
  e.preventDefault();
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
  const x = Math.min(e.clientX, rect.width - 160);
  const y = Math.min(e.clientY, rect.height - 150);
  ctxMenu.value = { x, y };
  invoke<boolean>("autostart_status")
    .then((v) => (ctxAutostart.value = v))
    .catch(() => {});
}
function closeCtxMenu() {
  ctxMenu.value = null;
}
function ctxSettings() {
  closeCtxMenu();
  island.openWidget("settings");
}
function ctxToggleIsland() {
  closeCtxMenu();
  void invoke("toggle_island_visible");
}
async function ctxToggleAutostart() {
  try {
    ctxAutostart.value = await invoke<boolean>("autostart_toggle");
  } catch {
    /* 忽略切换失败 */
  }
}
function ctxQuit() {
  void invoke("quit_app");
}
function ctxEscClose(e: KeyboardEvent) {
  if (e.key === "Escape") closeCtxMenu();
}
function ctxOutsideClose(e: MouseEvent) {
  const t = e.target as HTMLElement | null;
  if (t?.closest(".ctx-menu")) return;
  closeCtxMenu();
}

/** 点击 AI 气泡：报错则交给 AI 分析，其余仅关闭 */
function onAiBubbleClick() {
  if (island.aiBubble?.kind === "error") {
    island.analyzeClipError();
  } else if (island.aiBubble?.kind === "update") {
    // 更新提醒：点击进设置页查看并下载
    island.dismissAiBubble();
    island.openWidget("settings");
  } else {
    island.dismissAiBubble();
  }
}

function onKeydown(e: KeyboardEvent) {
  if (e.key === "Escape") island.collapse();
}

// ---- 展开态图标网格 ----
interface IconDef {
  id: string;
  name: string;
  path: string;
  grad: string;
}

const BUILTIN_ICONS: IconDef[] = [
  { id: "media", name: "媒体", grad: "linear-gradient(135deg,#ff8787,#ff9f43)", path: "M9 18.5a3 3 0 1 1-2-2.83V6l11-2v10.5a3 3 0 1 1-2-2.83V7.4L9 9.05z" },
  { id: "record", name: "截图", grad: "linear-gradient(135deg,#38d9a9,#20c997)", path: "M9 4l1.5-2h3L15 4h4a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM12 9a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm0 2a2 2 0 1 1 0 4 2 2 0 0 1 0-4z" },
  { id: "clipboard", name: "剪贴板", grad: "linear-gradient(135deg,#4dabf7,#5c7cfa)", path: "M9 3h6a1 1 0 0 1 1 1v1h3v15H5V5h3V4a1 1 0 0 1 1-1zm0 2v2h6V5H9zm-2 6h10v2H7zm0 4h10v2H7z" },
  { id: "monitor", name: "监控", grad: "linear-gradient(135deg,#a9e34b,#51cf66)", path: "M4 19v-9h3v9zM10.5 19V4h3v15zM17 19v-7h3v7z" },
  { id: "quick", name: "开关", grad: "linear-gradient(135deg,#ffd43b,#fab005)", path: "M11 2h2v8h-2zM8.6 5.6a1 1 0 0 1 .4 1.4A5 5 0 1 0 15 7a1 1 0 0 1 1.4-1.4 7 7 0 1 1-9.2 0 1 1 0 0 1 1.4 0z" },
  { id: "phone", name: "手机", grad: "linear-gradient(135deg,#66d9e8,#15aabf)", path: "M8 2h8a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zm1 2a1 1 0 0 0-1 1v14a1 1 0 0 0 1 1h6a1 1 0 0 0 1-1V5a1 1 0 0 0-1-1h-2v1h-2V4h-1z" },
  { id: "ai", name: "AI", grad: "linear-gradient(135deg,#845ef7,#5f3dc4)", path: "M12 2l1.8 5.2L19 9l-5.2 1.8L12 16l-1.8-5.2L5 9l5.2-1.8zM18.5 14l1 2.5 2.5 1-2.5 1-1 2.5-1-2.5-2.5-1 2.5-1z" },
  { id: "pomodoro", name: "番茄钟", grad: "linear-gradient(135deg,#ff6b6b,#ff922b)", path: "M9.5 2h5v2h-5zM12 21a8 8 0 1 1 0-16 8 8 0 0 1 0 16zm0-2.5a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11zm-.8-10.5h1.6v4.6l3 1.9-.85 1.35L11.2 14.1z" },
  { id: "weather", name: "天气", grad: "linear-gradient(135deg,#74c0fc,#22b8cf)", path: "M11 2h2v3h-2zM2 11h3v2H2zm17 0h3v2h-3zM4.2 4.9l1.4-1.4 2.1 2.1-1.4 1.4zm12.1 12.1l1.4-1.4 2.1 2.1-1.4 1.4zM19.1 4.9l-1.4-1.4-2.1 2.1 1.4 1.4zM4.2 19.1l1.4 1.4 2.1-2.1-1.4-1.4zM12 16.5A4.5 4.5 0 1 1 12 7.5a4.5 4.5 0 0 1 0 9z" },
  { id: "settings", name: "设置", grad: "linear-gradient(135deg,#f783ac,#e64980)", path: "M10.3 3h3.4l.5 2.2 2 .8 2-1.2 2.4 2.4-1.2 2 .8 2 2.2.5v3.4l-2.2.5-.8 2 1.2 2-2.4 2.4-2-1.2-2 .8-.5 2.2h-3.4l-.5-2.2-2-.8-2 1.2-2.4-2.4 1.2-2-.8-2L3 13.7v-3.4l2.2-.5.8-2-1.2-2L7.2 3.4l2 1.2 2-.8zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z" },
];

// 自定义应用：按名称哈希挑选柔和渐变
const QUICK_GRADS = [
  "linear-gradient(135deg,#ff8787,#ff6b6b)",
  "linear-gradient(135deg,#74c0fc,#4dabf7)",
  "linear-gradient(135deg,#b197fc,#845ef7)",
  "linear-gradient(135deg,#63e6be,#20c997)",
  "linear-gradient(135deg,#ffe066,#fab005)",
  "linear-gradient(135deg,#ffa8a8,#e599f7)",
];

function appGrad(name: string): string {
  let h = 0;
  for (const ch of name) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  return QUICK_GRADS[h % QUICK_GRADS.length];
}

// ---- 自定义一键启动应用 ----
interface QuickApp {
  id: string;
  name: string;
  path: string;
}

const quickApps = ref<QuickApp[]>([]);

async function loadQuickApps() {
  quickApps.value = await invoke<QuickApp[]>("get_quick_apps");
}

async function addApp() {
  const file = await openFileDialog({
    multiple: false,
    filters: [{ name: "应用程序", extensions: ["exe", "lnk", "bat", "cmd"] }],
  });
  if (typeof file !== "string") return;
  const name =
    file.split(/[\\/]/).pop()?.replace(/\.[^.]+$/, "") || "应用";
  await invoke("add_quick_app", { name, path: file });
  await loadQuickApps();
}

async function launchApp(app: QuickApp) {
  await invoke("launch_quick_app", { id: app.id });
}

async function removeApp(id: string) {
  await invoke("remove_quick_app", { id });
  await loadQuickApps();
}

// 拖动滑块等按住操作期间，鼠标划出岛体不触发折叠
const pressing = ref(false);
function onMouseDown() {
  pressing.value = true;
  island.cancelHoverCollapse();
}
function onMouseUp() {
  pressing.value = false;
}

// 收起态：点击岛体展开（AI 形象/通知条等有自己的点击行为，已阻止冒泡）
function onInnerClick() {
  if (island.mode === "compact") island.expand();
}

let unlistenDrop: UnlistenFn | undefined;
let unlistenPhoneStatus: UnlistenFn | undefined;
let unlistenPhoneNotif: UnlistenFn | undefined;
let unlistenReplyResult: UnlistenFn | undefined;
let unlistenShortcutShot: UnlistenFn | undefined;
let unlistenShortcutClip: UnlistenFn | undefined;
let unlistenMedia: UnlistenFn | undefined;
let unlistenClipSniff: UnlistenFn | undefined;
let unlistenApproval: UnlistenFn | undefined;
let unlistenSecondary: UnlistenFn | undefined;
let unlistenWarmed: UnlistenFn | undefined;
const lyricsWindow = isLyricsWindow;

const secArtUrl = computed(() => {
  const m = island.secondaryMedia;
  return m && m.hasArt && m.artBase64 ? `data:image/png;base64,${m.artBase64}` : "";
});

/** 判断拖拽位置是否落在 AI 形象上（物理坐标 → 逻辑坐标后命中检测） */
async function isOverMascot(pos: { x: number; y: number }) {
  const win = getCurrentWebviewWindow();
  const scale = await win.scaleFactor();
  const x = pos.x / scale;
  const y = pos.y / scale;
  const el = document.elementFromPoint(x, y);
  return Boolean(el?.closest(".mascot"));
}

onMounted(async () => {
  if (lyricsWindow) return; // 桌面歌词窗口不需要岛的逻辑
  window.addEventListener("keydown", onKeydown);
  void loadQuickApps();
  window.addEventListener("mouseup", onMouseUp);
  // 手机状态与通知推送
  unlistenPhoneStatus = await listen("phone-status", () => {
    void invoke("phone_status").then((s) => Object.assign(island.phone, s));
  });
  unlistenPhoneNotif = await listen("phone-notification", (e) => {
    island.showPhoneToast(e.payload as never);
  });
  // 手机回执：AI 回复是否直接发送成功（失败附原因，已自动降级剪贴板）
  unlistenReplyResult = await listen<{ ok: boolean; reason: string }>(
    "phone-reply-result",
    (e) => {
      island.showAiBubble(
        e.payload.ok
          ? { kind: "done", text: "手机端已直接回复进会话" }
          : {
              kind: "error",
              text: `手机端未能直接回复（${e.payload.reason}），已复制到手机剪贴板`,
            },
        10000,
      );
    },
  );
  // 全局快捷键
  unlistenShortcutShot = await listen("shortcut-screenshot", () => {
    island.pendingScreenshot = true;
    island.openWidget("record");
  });
  unlistenShortcutClip = await listen("shortcut-clipboard", () => {
    island.openWidget("clipboard");
  });
  // 媒体信息全局监听：收起态曲目预览不依赖卡片是否打开过
  unlistenMedia = await listen("media-updated", (e) => {
    island.onMediaEvent(e.payload as never);
  });
  // 剪贴板嗅探：验证码/链接弹提示，报错触发 AI 搭话
  unlistenClipSniff = await listen<string>("clipboard-changed", (e) => {
    if (typeof e.payload === "string") island.onClipboardText(e.payload);
  });
  // AI 高危操作审批：自动打开 AI 卡片展示批准/拒绝
  unlistenApproval = await listen<{ id: string; tool: string; detail: string }>(
    "agent-approval",
    (e) => {
      island.setAgentApproval(e.payload);
      island.openWidget("ai");
    },
  );
  // 定位预热完成：后台已把精确坐标写入缓存，刷新天气立即可用
  unlistenWarmed = await listen("location-warmed", () => {
    void island.refreshWeather();
  });
  // 右键菜单：点击菜单外任意处 / 失焦时关闭
  window.addEventListener("mousedown", ctxOutsideClose, true);
  window.addEventListener("blur", closeCtxMenu);
  window.addEventListener("keydown", ctxEscClose);
  // 副媒体：灵动岛旁圆形挂件的封面/状态
  unlistenSecondary = await listen("secondary-media", (e) => {
    island.secondaryMedia = e.payload as never;
  });
  // 拖文件：落在 AI 形象上 = 投喂（吞下后交给 AI 总结）；否则用系统默认程序打开
  unlistenDrop = await getCurrentWebviewWindow().onDragDropEvent((event) => {
    const payload = event.payload;
    if (payload.type === "drop") {
      void isOverMascot(payload.position).then((over) => {
        if (over) {
          void island.feedFile(payload.paths[0]);
        } else if (island.mode !== "compact") {
          for (const path of payload.paths) {
            void invoke("open_path", { path });
          }
        }
      });
    }
  });
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeydown);
  window.removeEventListener("mouseup", onMouseUp);
  window.removeEventListener("mousedown", ctxOutsideClose, true);
  window.removeEventListener("blur", closeCtxMenu);
  window.removeEventListener("keydown", ctxEscClose);
  unlistenDrop?.();
  unlistenPhoneStatus?.();
  unlistenPhoneNotif?.();
  unlistenReplyResult?.();
  unlistenShortcutShot?.();
  unlistenShortcutClip?.();
  unlistenMedia?.();
  unlistenClipSniff?.();
  unlistenApproval?.();
  unlistenWarmed?.();
  unlistenSecondary?.();
});
</script>

<template>
  <LyricOverlay v-if="isLyricsWindow" />
  <div v-else class="island-root" @contextmenu="onContextMenu">
    <!-- 右键自定义菜单（替代 WebView2 原生网页菜单） -->
    <div
      v-if="ctxMenu"
      class="ctx-menu"
      :style="{ left: ctxMenu.x + 'px', top: ctxMenu.y + 'px' }"
      @contextmenu.prevent
      @click.stop
      @mousedown.stop
    >
      <button class="ctx-item" @click="ctxSettings">打开设置</button>
      <button class="ctx-item" @click="ctxToggleIsland">显示 / 隐藏灵屿</button>
      <button class="ctx-item" @click="ctxToggleAutostart">
        开机自启：{{ ctxAutostart ? "开" : "关" }}
      </button>
      <button class="ctx-item danger" @click="ctxQuit">退出程序</button>
    </div>
    <div
      ref="shell"
      class="island"
      :class="[island.displayMode, `anim-${island.animSpeed}`]"
    >
    <div class="island-inner" @mousedown="onMouseDown" @click="onInnerClick">
      <button v-if="island.displayMode === 'tiny'" class="game-orb" aria-label="展开灵屿" @click.stop="island.expand()">
        <MascotBadge orb />
      </button>
      <template v-else-if="island.displayMode === 'compact'">
        <MascotBadge />
        <!-- 提示条与主内容切换：先淡出旧内容再淡入新内容，避免瞬间跳变 -->
        <Transition name="slot" mode="out-in">
        <div
          v-if="island.phone.toast"
          class="zone-compact compact-toast"
          @click.stop="island.dismissPhoneToast(); island.openWidget('phone')"
        >
          <span class="toast-app">{{ island.phone.toast.app }}</span>
          <span class="toast-text">
            {{ island.phone.toast.title || island.phone.toast.text }}
          </span>
        </div>
        <div
          v-else-if="island.clipToast"
          class="zone-compact compact-toast"
          @click.stop="onClipToastClick"
        >
          <span class="toast-app">
            <SvgIcon :icon="island.clipToast.kind" :size="13" />
            {{ island.clipToast.label }}
          </span>
          <span class="toast-text">{{ island.clipToast.text }}</span>
        </div>
        <div v-else class="zone-compact">
          <!-- 四种收起态内容（番茄钟/媒体/电量+天气/标题）按 key 切换，配合 slot 过渡淡入淡出 -->
          <Transition name="slot" mode="out-in">
          <span v-if="compactPomoText" key="pomo" class="compact-pomo">
            <SvgIcon :icon="pomoIcon" :size="14" />
            {{ compactPomoText }}
          </span>
          <!-- 播放中的媒体：跳动条 + 封面 + 文字/歌词 -->
          <span v-else-if="compactMediaText" key="media" class="compact-media-row">
            <span class="eq"><i /><i /><i /><i /></span>
            <img
              v-if="compactArtUrl"
              :key="compactArtUrl"
              class="compact-art"
              :src="compactArtUrl"
              alt=""
            />
            <span class="compact-media">
              <MarqueeText :text="compactMediaText" />
            </span>
          </span>
          <!-- 空载：圆环电量 chips（图标居内、圆环=电量、读数在圆下）+ 天气。
               设备接入/断开用弹性缩放动画进出，剩余 chips 平滑滑位补缺 -->
          <span
            v-else-if="batteryChips.length || compactWeatherText"
            key="info"
            class="compact-info-row"
          >
            <TransitionGroup name="bat" tag="span" class="battery-chips">
              <span
                v-for="b in batteryChips"
                :key="b.name"
                class="compact-battery"
                :title="b.name"
              >
                <span class="battery-ring-wrap">
                  <svg
                    class="battery-ring"
                    viewBox="0 0 30 30"
                    width="24"
                    height="24"
                    aria-hidden="true"
                  >
                    <circle class="ring-bg" cx="15" cy="15" r="12.5" />
                    <circle
                      class="ring-val"
                      :class="{ low: b.percentage <= 20 }"
                      cx="15"
                      cy="15"
                      r="12.5"
                      :stroke-dasharray="RING_CIRC"
                      :stroke-dashoffset="RING_CIRC * (1 - b.percentage / 100)"
                    />
                  </svg>
                  <!-- 图标变化（如插入充电）时带 key 重建，轻微弹出 -->
                  <SvgIcon
                    :key="b.icon"
                    :icon="b.icon"
                    :size="11"
                    class="battery-ring-icon ring-icon-swap"
                  />
                </span>
                <span class="battery-pct">{{ b.percentage }}</span>
              </span>
            </TransitionGroup>
            <span v-if="compactWeatherText" class="compact-weather">
              <SvgIcon :icon="weatherIcon" :size="16" />
              {{ compactWeatherText }}
            </span>
          </span>
          <span v-else key="title" class="island-title">灵屿</span>
          </Transition>
        </div>
        </Transition>
      </template>

      <template v-else-if="island.mode === 'expanded'">
        <div class="expanded-header">
          <MascotBadge />
          <span class="island-title">灵屿</span>
          <button class="collapse-btn" @click.stop="island.collapse()">收起</button>
        </div>
        <div class="icon-grid">
          <button
            v-for="(icon, i) in BUILTIN_ICONS"
            :key="icon.id"
            class="icon-slot"
            :style="{ '--i': i }"
            :title="icon.name"
            @click="island.openWidget(icon.id)"
          >
            <span class="icon-glyph" :style="{ background: icon.id === 'ai' ? 'transparent' : icon.grad }">
              <img v-if="icon.id === 'ai'" src="../src-tauri/icons/128x128.png" class="ai-grid-logo" alt="" />
              <svg v-else viewBox="0 0 24 24" width="20" height="20" fill="#ffffff">
                <path :d="icon.path" />
              </svg>
            </span>
            <span class="icon-label">{{ icon.name }}</span>
          </button>

          <button
            v-for="(app, j) in quickApps"
            :key="app.id"
            class="icon-slot"
            :style="{ '--i': BUILTIN_ICONS.length + j }"
            :title="`${app.name}（${app.path}）`"
            @click="launchApp(app)"
          >
            <span class="icon-glyph app-glyph" :style="{ background: appGrad(app.name) }">
              {{ app.name.slice(0, 1).toUpperCase() }}
            </span>
            <span class="icon-label">{{ app.name }}</span>
            <span class="icon-remove" title="移除" @click.stop="removeApp(app.id)">×</span>
          </button>

          <button
            class="icon-slot add-slot"
            :style="{ '--i': BUILTIN_ICONS.length + quickApps.length }"
            title="添加一键启动应用"
            @click="addApp"
          >
            <span class="icon-glyph add-glyph">+</span>
            <span class="icon-label">添加应用</span>
          </button>
        </div>
      </template>

      <template v-else-if="island.mode === 'widget'">
        <div class="widget-view">
          <div class="widget-toolbar">
            <button class="toolbar-btn" @click.stop="island.backToGrid()">返回</button>
            <span class="widget-view-title">{{ activeTitle }}</span>
            <button class="toolbar-btn" @click.stop="island.collapse()">收起</button>
          </div>
          <div class="widget-body">
            <component :is="activeComp" v-if="activeComp" :text="activePlaceholder" />
          </div>
        </div>
      </template>
    </div>
    </div>

    <!-- 副媒体圆形挂件：后台媒体封面（与岛体分离/融合的水滴过渡） -->
    <transition name="sec-liquid">
      <button
        v-if="island.displayMode === 'compact' && island.secondaryMedia && island.secondaryMedia.title"
        :key="`${island.secondaryMedia.app}|${island.secondaryMedia.title}`"
        class="sec-media"
        :class="{ 'is-paused': !island.secondaryMedia.playing }"
        :title="`${island.secondaryMedia.title}${island.secondaryMedia.artist ? ' · ' + island.secondaryMedia.artist : ''}（点击打开应用并互换主副媒体）`"
        @click.stop="island.swapMedia()"
      >
        <img v-if="secArtUrl" :src="secArtUrl" alt="" />
        <span v-else class="sec-fallback">{{ (island.secondaryMedia.app || "L").slice(0, 1).toUpperCase() }}</span>
        <span v-if="!island.secondaryMedia.playing" class="sec-paused">
          <SvgIcon icon="pause" :size="10" />
        </span>
      </button>
    </transition>

    <!-- AI 主动搭话气泡（悬浮在岛体下方，窗口透明区域） -->
    <transition name="bubble">
      <div
        v-if="island.aiBubble"
        class="ai-speech"
        :class="island.aiBubble.kind"
        @click.stop="onAiBubbleClick"
      >
        <span class="ai-speech-text">{{ island.aiBubble.text }}</span>
        <span v-if="island.aiBubble.kind === 'error'" class="ai-speech-action">
          让 AI 看看 →
        </span>
      </div>
    </transition>
  </div>
</template>
