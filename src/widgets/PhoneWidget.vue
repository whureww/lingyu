<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import type { PhoneNotification } from "../store/island";
import { useIslandStore } from "../store/island";

const island = useIslandStore();

interface ServerInfo {
  ip: string;
  port: number;
  code: string;
}

const tab = ref<"msg" | "cast" | "files">("msg");

// ---- 消息（App 配对） ----
const info = ref<ServerInfo>({ ip: "127.0.0.1", port: 8787, code: "------" });
const history = ref<PhoneNotification[]>([]);
let unlisteners: Array<UnlistenFn | undefined> = [];

async function refreshCode() {
  info.value.code = await invoke<string>("phone_refresh_code");
}

// ---- 投屏（ADB + scrcpy） ----
interface ToolStatus {
  adb: boolean;
  scrcpy: boolean;
  adbVersion: string;
  toolsDir: string;
}
interface DeviceInfo {
  serial: string;
  model: string;
  state: string;
}

const ADB_URL =
  "https://dl.google.com/android/repository/platform-tools-latest-windows.zip";
const SCRCPY_URL = "https://github.com/Genymobile/scrcpy/releases/latest";

const tools = ref<ToolStatus>({
  adb: false,
  scrcpy: false,
  adbVersion: "",
  toolsDir: "",
});
const devices = ref<DeviceInfo[]>([]);
const wirelessAddr = ref("");
const castError = ref("");
const mirroring = ref(false);
const connecting = ref(false);
const installing = ref(false);
const installDone = ref(false);

const activeSerial = computed(
  () =>
    devices.value.find((d) => d.state === "device")?.serial ??
    devices.value[0]?.serial ??
    "",
);

async function refreshTools() {
  tools.value = await invoke<ToolStatus>("phone_tools_status");
}

async function installTools() {
  castError.value = "";
  installDone.value = false;
  try {
    await invoke("phone_install_tools");
    installing.value = true;
  } catch (e) {
    castError.value = String(e);
  }
}

async function refreshDevices() {
  devices.value = await invoke<DeviceInfo[]>("phone_devices");
}

async function startMirror(serial: string) {
  castError.value = "";
  try {
    await invoke("phone_start_mirror", { serial });
    mirroring.value = true;
  } catch (e) {
    castError.value = String(e);
  }
}

async function startCamera(serial: string, facing: string) {
  castError.value = "";
  try {
    await invoke("phone_start_camera", { serial, facing });
    mirroring.value = true;
  } catch (e) {
    castError.value = String(e);
  }
}

async function stopMirror() {
  await invoke("phone_stop_mirror");
  mirroring.value = false;
}

async function enableWireless(serial: string) {
  castError.value = "";
  try {
    await invoke("phone_wireless_enable", { serial });
    castError.value = "已切换无线模式，可拔掉数据线后连接 IP";
  } catch (e) {
    castError.value = String(e);
  }
}

async function connectWireless() {
  const addr = wirelessAddr.value.trim();
  if (!addr) return;
  castError.value = "";
  connecting.value = true;
  try {
    const result = await invoke<string>("phone_wireless_connect", { addr });
    castError.value = result.trim();
    await refreshDevices();
  } catch (e) {
    castError.value = String(e);
  } finally {
    connecting.value = false;
  }
}

// ---- 文件管理 ----
interface FsEntry {
  name: string;
  is_dir: boolean;
}

const filePath = ref("/sdcard");
const fileEntries = ref<FsEntry[]>([]);
const loadingFiles = ref(false);
const fileError = ref("");

function joinPath(dir: string, name: string): string {
  return dir.endsWith("/") ? dir + name : dir + "/" + name;
}

function parentPath(p: string): string {
  const trimmed = p.replace(/\/+$/, "");
  const idx = trimmed.lastIndexOf("/");
  return idx <= 1 ? "/sdcard" : trimmed.slice(0, idx);
}

async function openDir(path: string) {
  const serial = activeSerial.value;
  if (!serial) {
    fileError.value = "没有已连接的设备";
    return;
  }
  loadingFiles.value = true;
  fileError.value = "";
  try {
    fileEntries.value = await invoke("phone_list_dir", { serial, path });
    filePath.value = path;
  } catch (e) {
    fileError.value = String(e);
  } finally {
    loadingFiles.value = false;
  }
}

async function openFile(name: string) {
  fileError.value = "";
  try {
    const remote = joinPath(filePath.value, name);
    const local = await invoke<string>("phone_pull_file", {
      serial: activeSerial.value,
      remote,
    });
    await invoke("open_path", { path: local });
  } catch (e) {
    fileError.value = String(e);
  }
}

async function deleteFile(name: string) {
  fileError.value = "";
  try {
    await invoke("phone_delete_remote", {
      serial: activeSerial.value,
      remote: joinPath(filePath.value, name),
    });
    await openDir(filePath.value);
  } catch (e) {
    fileError.value = String(e);
  }
}

/** PC → 手机：弹文件选择框，把选中的文件推送到当前手机目录 */
const uploading = ref(false);
async function uploadFile() {
  const serial = activeSerial.value;
  if (!serial) {
    fileError.value = "没有已连接的设备";
    return;
  }
  const picked = await openFileDialog({ multiple: false }).catch(() => null);
  if (!picked) return;
  uploading.value = true;
  fileError.value = "";
  try {
    await invoke("phone_push_file", {
      serial,
      local: picked,
      remoteDir: filePath.value,
    });
    await openDir(filePath.value);
  } catch (e) {
    fileError.value = String(e);
  } finally {
    uploading.value = false;
  }
}

// ---- 生命周期 ----
/** 让 AI 起草该通知的回复：记录来源通知上下文，AI 卡片点「发到手机」后会直接回复进会话 */
function aiReply(n: { app: string; title: string; text: string }) {
  island.phoneReplyCtx = { app: n.app, title: n.title };
  island.askAi(
    `手机收到一条来自「${n.app}」的通知，标题：${n.title || "（无）"}，内容：${n.text || "（无）"}。` +
      "请帮我起草一条合适的回复，直接输出回复正文即可，不要解释。语言风格随和自然。",
  );
}
onMounted(async () => {
  info.value = await invoke<ServerInfo>("phone_server_info");
  history.value = await invoke<PhoneNotification[]>("phone_history");
  unlisteners = [
    await listen("phone-status", () =>
      invoke("phone_status").then((s) => Object.assign(island.phone, s)),
    ),
    await listen<PhoneNotification>("phone-notification", (e) => {
      history.value.unshift(e.payload);
      if (history.value.length > 30) history.value.pop();
    }),
    await listen<{ ok: boolean; error: string }>("tools-installed", (e) => {
      installing.value = false;
      if (e.payload.ok) {
        installDone.value = true;
      } else {
        castError.value = `自动安装失败：${e.payload.error}，可手动下载后放入工具目录`;
      }
      void refreshTools();
    }),
    // 国产 ROM 把模拟点击锁在「USB 调试（安全设置）」里，被拒时给中文引导
    await listen("mirror-inject-denied", () => {
      mirroring.value = true;
      castError.value =
        "手机拒绝了模拟点击：画面能看，但鼠标点击/滑动无效。请在手机「开发者选项 → USB 调试（安全设置）」中允许「模拟点击」，然后停止并重新投屏。";
    }),
  ];
  void refreshTools();
  void refreshDevices();
});

onUnmounted(() => unlisteners.forEach((f) => f?.()));
</script>

<template>
  <div class="phone-tabs">
    <div class="tab-bar">
      <button
        class="tab-btn"
        :class="{ active: tab === 'msg' }"
        @click="tab = 'msg'"
      >
        消息
      </button>
      <button
        class="tab-btn"
        :class="{ active: tab === 'cast' }"
        @click="tab = 'cast'"
      >
        投屏
      </button>
      <button
        class="tab-btn"
        :class="{ active: tab === 'files' }"
        @click="tab = 'files'"
      >
        文件
      </button>
    </div>

    <!-- 消息：App 配对 + 通知 -->
    <div v-if="tab === 'msg'" class="tab-body">
      <div v-if="!island.phone.device" class="phone-section">
        <p class="phone-steps">
          1. 手机安装 IslandLink App<br />
          2. 手机与电脑连接同一局域网<br />
          3. 在 App 中填入下方地址和配对码
        </p>
        <div class="pair-row">
          <span class="pair-label">地址</span>
          <span class="pair-value">{{ info.ip }}:{{ info.port }}</span>
        </div>
        <div class="pair-row">
          <span class="pair-label">配对码</span>
          <span class="pair-value">{{ info.code }}</span>
          <button class="toolbar-btn" @click="refreshCode">刷新</button>
        </div>
      </div>

      <div v-else class="phone-section">
        <div class="phone-status-row">
          <span class="phone-device">{{ island.phone.device }}</span>
          <span v-if="island.phone.batteryLevel !== null" class="phone-battery">
            {{ island.phone.batteryLevel }}%{{ island.phone.charging ? " · 充电中" : "" }}
          </span>
        </div>
        <button class="toolbar-btn" @click="invoke('phone_unpair')">解除配对</button>
      </div>

      <div class="phone-history-header">
        <span class="section-title">最近通知</span>
        <button v-if="history.length" class="toolbar-btn" @click="invoke('phone_clear_history'); history = []">
          清空
        </button>
      </div>
      <div class="phone-list">
        <p v-if="!history.length" class="empty-hint">暂无通知</p>
        <div v-for="(n, i) in history" :key="i" class="phone-item">
          <div class="phone-item-head">
            <span class="phone-app">{{ n.app }}</span>
            <span
              class="ai-reply-btn"
              title="让 AI 起草回复（发送后自动复制到手机剪贴板）"
              @click="aiReply(n)"
            >
              AI 回复
            </span>
            <span class="phone-time">{{ n.time }}</span>
          </div>
          <span v-if="n.title" class="phone-title">{{ n.title }}</span>
          <span v-if="n.text" class="phone-text">{{ n.text }}</span>
        </div>
      </div>
    </div>

    <!-- 投屏：ADB + scrcpy -->
    <div v-else-if="tab === 'cast'" class="tab-body">
      <div class="tools-status">
        <div class="tool-line">
          <span>ADB 工具</span>
          <span :class="tools.adb ? 'state-ok' : 'state-bad'">
            {{ tools.adb ? "已就绪" : "未找到" }}
          </span>
          <button class="toolbar-btn" @click="invoke('open_url', { url: ADB_URL })">下载</button>
        </div>
        <div class="tool-line">
          <span>scrcpy 投屏</span>
          <span :class="tools.scrcpy ? 'state-ok' : 'state-bad'">
            {{ tools.scrcpy ? "已就绪" : "未找到" }}
          </span>
          <button class="toolbar-btn" @click="invoke('open_url', { url: SCRCPY_URL })">下载</button>
        </div>
        <button
          class="install-btn"
          :disabled="installing || (tools.adb && tools.scrcpy)"
          @click="installTools"
        >
          {{ installing ? "自动安装中，约 1~3 分钟..." : installDone ? "已安装完成，再次安装" : "一键自动安装（ADB + scrcpy）" }}
        </button>
        <p class="tools-note">
          一键安装自动从官方/加速源下载并配置到位。也可手动下载后把 adb.exe、scrcpy.exe 放进工具目录。
          手机需开启开发者选项中的 USB 调试，首次用数据线连接。
        </p>
        <p class="tools-dir">工具目录：{{ tools.toolsDir }}</p>
      </div>

      <div class="device-head">
        <span class="section-title">设备</span>
        <div class="head-actions">
          <button class="toolbar-btn" @click="refreshTools">刷新检测</button>
          <button class="toolbar-btn" @click="refreshDevices">刷新设备</button>
        </div>
      </div>
      <div class="device-list">
        <p v-if="!devices.length" class="empty-hint">未发现设备，请用数据线连接并授权 USB 调试</p>
        <div v-for="d in devices" :key="d.serial" class="device-row">
          <div class="device-info">
            <span class="device-name">{{ d.model || d.serial }}</span>
            <span class="device-serial">{{ d.serial }} · {{ d.state }}</span>
          </div>
          <div v-if="d.state === 'device'" class="dev-actions">
            <button class="toolbar-btn" @click="startMirror(d.serial)">投屏</button>
            <button class="toolbar-btn" @click="startCamera(d.serial, 'front')">前摄</button>
            <button class="toolbar-btn" @click="startCamera(d.serial, 'back')">后摄</button>
            <button class="toolbar-btn" @click="enableWireless(d.serial)">无线</button>
          </div>
        </div>
      </div>

      <div class="wireless-row">
        <input v-model="wirelessAddr" placeholder="无线连接 手机IP:5555" />
        <button class="toolbar-btn" :disabled="connecting" @click="connectWireless">连接</button>
      </div>

      <div class="cast-footer">
        <button v-if="mirroring" class="record-stop" @click="stopMirror">停止投屏</button>
        <p v-if="castError" class="record-error">{{ castError }}</p>
        <p class="tools-note">投屏支持鼠标操控与声音转发（声音需 scrcpy 2.x + Android 11+）</p>
      </div>
    </div>

    <!-- 文件管理 -->
    <div v-else class="tab-body">
      <div class="file-nav">
        <button class="toolbar-btn" @click="openDir(parentPath(filePath))">上级</button>
        <span class="file-path">{{ filePath }}</span>
        <button class="toolbar-btn" :disabled="uploading" @click="uploadFile">
          {{ uploading ? "上传中..." : "上传到手机" }}
        </button>
        <button class="toolbar-btn" @click="openDir(filePath)">刷新</button>
      </div>
      <p v-if="fileError" class="record-error">{{ fileError }}</p>
      <div class="phone-list file-list">
        <p v-if="loadingFiles" class="empty-hint">加载中...</p>
        <p v-else-if="!fileEntries.length" class="empty-hint">
          {{ activeSerial ? "目录为空" : "请先在投屏标签连接设备" }}
        </p>
        <div v-for="e in fileEntries" :key="e.name" class="file-row" @click="e.is_dir && openDir(joinPath(filePath, e.name))">
          <svg v-if="e.is_dir" class="file-icon" viewBox="0 0 24 24" width="16" height="16" fill="currentColor">
            <path d="M10 4l2 2h8a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1z" />
          </svg>
          <svg v-else class="file-icon" viewBox="0 0 24 24" width="16" height="16" fill="currentColor">
            <path d="M6 2h8l6 6v13a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1z" />
          </svg>
          <span class="file-name">{{ e.name }}</span>
          <div class="file-actions" v-if="!e.is_dir">
            <button class="toolbar-btn" @click.stop="openFile(e.name)">打开</button>
            <button class="toolbar-btn" @click.stop="deleteFile(e.name)">删除</button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
