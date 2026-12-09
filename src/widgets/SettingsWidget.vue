<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useIslandStore } from "../store/island";

interface MemoryEntry {
  time: string;
  kind: string;
  content: string;
}
const KIND_LABEL: Record<string, string> = {
  fact: "事实",
  preference: "偏好",
  habit: "习惯",
  event: "事件",
};

const island = useIslandStore();
const autostart = ref(false);
const version = ref("");

/** 今天是否已签到 */
const signedToday = computed(() => {
  const today = new Date().toISOString().slice(0, 10);
  return island.growth.lastSignDate === today;
});

// ---- 应用内更新：下载 → 安装（静默 + 自动重启新版） ----
const dlState = ref<"idle" | "downloading" | "ready" | "error">("idle");
const dlProgress = ref(0);
const dlPath = ref("");
const dlError = ref("");
const dlInstalling = ref(false);
let unlistenProgress: UnlistenFn | null = null;

async function startDownload() {
  if (!island.updateInfo) return;
  dlState.value = "downloading";
  dlProgress.value = 0;
  try {
    dlPath.value = await invoke<string>("download_update", {
      version: island.updateInfo.version,
    });
    dlState.value = "ready";
  } catch (e) {
    dlError.value = String(e);
    dlState.value = "error";
  }
}

function startInstall() {
  dlInstalling.value = true;
  void invoke("install_update", { path: dlPath.value }).catch((e) => {
    dlError.value = String(e);
    dlInstalling.value = false;
  });
}

onMounted(async () => {
  unlistenProgress = await listen<{ percent: number }>(
    "update-download-progress",
    (e) => {
      dlProgress.value = e.payload.percent;
    },
  );
  autostart.value = await invoke<boolean>("autostart_status");
  version.value = await getVersion().catch(() => "0.1.0");
  await loadMemories();
  await loadNotifyStatus();
  unlistenMemory = await listen<number>("pet-memory-updated", async () => {
    await loadMemories();
  });
});

onUnmounted(() => {
  unlistenProgress?.();
  unlistenMemory?.();
});

async function toggleAutostart() {
  autostart.value = await invoke<boolean>("autostart_toggle");
}

// ---- 宠物模式：自主活动开关 + 记忆管理 ----
const memories = ref<MemoryEntry[]>([]);
const showMem = ref(false);
const notifyStatus = ref("");

async function loadNotifyStatus() {
  try {
    notifyStatus.value = await invoke<string>("pet_notify_status");
  } catch {
    notifyStatus.value = "error";
  }
}

async function loadMemories() {
  try {
    memories.value = await invoke<MemoryEntry[]>("pet_memory_list");
  } catch {
    memories.value = [];
  }
}

async function clearMemories() {
  if (!confirm("确定清空团子的全部记忆吗？它需要重新认识你。")) return;
  await invoke("pet_memory_clear").catch(() => {});
  await loadMemories();
}

let unlistenMemory: UnlistenFn | null = null;
</script>

<template>
  <div class="settings">
    <div class="quick-row">
      <span class="quick-label">开机自启</span>
      <button class="toggle-pill" :class="{ on: autostart }" @click="toggleAutostart">
        {{ autostart ? "开" : "关" }}
      </button>
    </div>

    <div class="quick-row">
      <span class="quick-label">检查更新</span>
      <span class="update-value">
        <template v-if="island.updateInfo">
          <template v-if="dlState === 'ready'">
            <template v-if="dlInstalling">
              <span class="dl-pct">正在安装，完成后将自动重启…</span>
            </template>
            <template v-else>
              <button class="update-btn install" @click="startInstall">安装更新并重启</button>
              <span v-if="dlError" class="update-hint dl-error">{{ dlError }}</span>
            </template>
          </template>
          <template v-else-if="dlState === 'downloading'">
            <span class="dl-progress">
              <span class="dl-bar"><span class="dl-bar-fill" :style="{ width: dlProgress + '%' }" /></span>
              <span class="dl-pct">下载中 {{ dlProgress }}%</span>
            </span>
          </template>
          <template v-else>
            <button class="update-btn install" @click="startDownload">
              {{ dlState === "error" ? "重新下载" : `下载更新 v${island.updateInfo.version}` }}
            </button>
            <span v-if="dlState === 'error'" class="update-hint dl-error">{{ dlError }}</span>
          </template>
        </template>
        <template v-else>
          <button class="update-btn" :disabled="island.updateChecking" @click="island.checkUpdate(false)">
            {{ island.updateChecking ? "检查中…" : "检查更新" }}
          </button>
          <span v-if="island.updateMsg" class="update-hint">{{ island.updateMsg }}</span>
        </template>
      </span>
    </div>

    <div class="settings-section">
      <span class="section-title">宠物模式</span>
      <div class="quick-row">
        <span class="quick-label">自主活动</span>
        <button
          class="toggle-pill"
          :class="{ on: island.petAutonomous }"
          @click="island.togglePetAutonomous()"
        >
          {{ island.petAutonomous ? "开" : "关" }}
        </button>
      </div>
      <div class="growth-exp-hint">
        开启后团子每隔几分钟会自己活动一次：看看屏幕、逛逛网页、软萌陪聊（仅限安全操作，不会打字点击）
      </div>
      <div class="quick-row pet-status">
        <span class="quick-label">持续任务</span>
        <span v-if="island.petTask" class="pet-task-info">
          {{ island.petTask.desc }} · 第 {{ island.petTask.steps }} 步
          <button class="update-btn stop" @click="island.stopPetTask()">停止</button>
        </span>
        <span v-else class="pet-task-info muted">无（对团子说「一直帮我刷视频」即可启动）</span>
      </div>
      <div class="quick-row pet-status">
        <span class="quick-label">代主值守</span>
        <span class="pet-task-info">
          <button
            class="toggle-pill"
            :class="{ on: island.petStandby.armed }"
            @click="island.togglePetStandby()"
          >
            {{ island.petStandby.armed ? "已布防" : "布防" }}
          </button>
          {{ island.petStandby.replying ? "值守中：正在替你盯消息" : island.petStandby.armed ? "3 分钟无操作接管" : "" }}
        </span>
      </div>
      <div class="growth-exp-hint">布防后你说去忙，团子 3 分钟没等到回复就会替你盯微信/QQ 并礼貌应酬；你一回来自动停</div>
      <div class="quick-row pet-status">
        <span class="quick-label">消息通知</span>
        <span class="pet-task-info" :class="{ muted: notifyStatus !== 'allowed' }">
          <template v-if="notifyStatus === 'allowed'">已授权：来消息 2 分钟无操作即接管</template>
          <template v-else-if="notifyStatus === 'denied'">
            未授权：去 Windows 设置 → 系统 → 通知，允许应用访问通知
          </template>
          <template v-else>{{ notifyStatus === "unspecified" ? "未授权（点击右侧检测重新获取）" : "通知监听不可用" }}</template>
          <button class="update-btn" @click="loadNotifyStatus">检测</button>
        </span>
      </div>
      <div class="growth-exp-hint">布防期间收到 QQ/微信 通知：2 分钟无操作 → 团子接管代回复；期间有任何操作则取消本次</div>
      <div class="growth-head memory-head" @click="showMem = !showMem">
        <span class="growth-title">团子的记忆（{{ memories.length }}）</span>
        <span class="growth-exp">{{ showMem ? "收起" : "展开" }}</span>
      </div>
      <template v-if="showMem">
        <div v-if="memories.length" class="memory-list">
          <div v-for="m in [...memories].reverse().slice(0, 12)" :key="m.time + m.content" class="memory-item">
            <span class="memory-kind">{{ KIND_LABEL[m.kind] ?? m.kind }}</span>
            <span class="memory-content">{{ m.content }}</span>
            <span class="memory-time">{{ m.time.slice(5, 10) }}</span>
          </div>
        </div>
        <div v-else class="growth-exp-hint">还没有记忆——多跟团子聊聊，它会记住你的偏好和习惯</div>
        <button v-if="memories.length" class="update-btn memory-clear" @click="clearMemories">清空记忆</button>
      </template>
    </div>

    <div class="settings-section">
      <span class="section-title">团子养成</span>
      <div class="growth-panel">
        <div class="growth-head">
          <span class="growth-title">
            Lv.{{ island.growth.level }} {{ island.growthProgress.title }}
          </span>
          <span class="growth-exp">
            {{
              island.growthProgress.maxed
                ? `总经验 ${island.growthProgress.cur}（已满级）`
                : `${island.growthProgress.cur} / ${island.growthProgress.need} 经验`
            }}
          </span>
        </div>
        <div class="growth-bar">
          <div class="growth-bar-fill" :style="{ width: island.growthProgress.pct + '%' }" />
        </div>
        <div class="growth-exp-hint">经验来源：开机问候 / 番茄钟 / 投喂文件 / 每日签到 / 每日任务</div>

        <button
          class="sign-btn"
          :class="{ signed: signedToday }"
          :disabled="signedToday"
          @click="island.signToday()"
        >
          {{
            signedToday
              ? `今日已签到 · 连续 ${island.growth.signStreak} 天`
              : island.growth.signStreak > 0
                ? `签到（连续 ${island.growth.signStreak} 天，+${20 + Math.min(island.growth.signStreak, 10) * 2} 经验）`
                : "每日签到 +20 经验"
          }}
        </button>

        <div class="task-list">
          <div
            v-for="(name, id) in island.taskNames"
            :key="id"
            class="task-row"
            :class="{ done: island.growth.tasks[id as keyof typeof island.growth.tasks] }"
          >
            <span class="task-check">{{ island.growth.tasks[id as keyof typeof island.growth.tasks] ? "✔" : "○" }}</span>
            <span class="task-name">{{ name }}</span>
            <span class="task-xp">+15</span>
          </div>
        </div>
        <div class="growth-exp-hint">任务每天 0 点刷新；拖文件到团子上即可投喂</div>
      </div>
    </div>

    <div class="settings-section">
      <span class="section-title">全局快捷键</span>
      <div class="shortcut-row">
        <span>截屏</span>
        <span class="shortcut-key">Ctrl + Alt + S</span>
      </div>
      <div class="shortcut-row">
        <span>显示 / 隐藏岛</span>
        <span class="shortcut-key">Ctrl + Alt + I</span>
      </div>
      <div class="shortcut-row">
        <span>剪贴板历史</span>
        <span class="shortcut-key">Ctrl + Alt + V</span>
      </div>
    </div>

    <div class="settings-about">
      <span>灵屿 LingYu v{{ version }}</span>
    </div>
  </div>
</template>

<style scoped>
.update-value {
  display: flex;
  align-items: center;
  gap: 8px;
}
.update-btn {
  appearance: none;
  border: 1px solid rgba(255, 255, 255, 0.14);
  background: rgba(255, 255, 255, 0.08);
  color: #e8e8ee;
  font-size: 12px;
  padding: 4px 12px;
  border-radius: 999px;
  cursor: pointer;
  transition: background 0.15s;
}
.update-btn:hover:not(:disabled) {
  background: rgba(255, 255, 255, 0.16);
}
.update-btn.install {
  background: linear-gradient(135deg, #ff8fbe, #ff6b9d);
  border-color: transparent;
  color: #fff;
  font-weight: 600;
}
.update-btn.install:hover:not(:disabled) {
  filter: brightness(1.1);
}
.dl-progress {
  display: flex;
  align-items: center;
  gap: 8px;
}
.dl-bar {
  width: 120px;
  height: 7px;
  border-radius: 4px;
  background: rgba(255, 255, 255, 0.1);
  overflow: hidden;
  display: inline-block;
}
.dl-bar-fill {
  display: block;
  height: 100%;
  border-radius: 4px;
  background: linear-gradient(90deg, #ff8fbe, #ffd43b);
  transition: width 0.25s;
}
.dl-pct {
  font-size: 11px;
  color: rgba(232, 232, 238, 0.8);
  min-width: 60px;
}
.dl-error {
  color: #ff8787;
}
.update-btn:disabled {
  opacity: 0.5;
  cursor: default;
}
.update-new {
  color: #8ce99a;
  font-size: 12px;
}
.update-hint {
  color: rgba(232, 232, 238, 0.55);
  font-size: 11px;
}

/* ---- 宠物模式 ---- */
.pet-status {
  margin-top: 6px;
}
.pet-task-info {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: rgba(232, 232, 238, 0.85);
  text-align: right;
}
.pet-task-info.muted {
  color: rgba(232, 232, 238, 0.45);
}
.update-btn.stop {
  color: #ff8787;
  padding: 2px 10px;
}
.memory-head {
  margin-top: 10px;
  cursor: pointer;
  user-select: none;
}
.memory-head:hover .growth-exp {
  color: #ffd6e2;
}
.memory-list {
  margin-top: 6px;
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 150px;
  overflow-y: auto;
}
.memory-item {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  padding: 4px 8px;
  border-radius: 8px;
  background: rgba(255, 255, 255, 0.05);
  color: rgba(232, 232, 238, 0.85);
}
.memory-kind {
  flex-shrink: 0;
  font-size: 10px;
  padding: 1px 6px;
  border-radius: 999px;
  background: rgba(255, 143, 190, 0.18);
  color: #ffd6e2;
}
.memory-content {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.memory-time {
  flex-shrink: 0;
  font-size: 10px;
  color: rgba(232, 232, 238, 0.4);
}
.memory-clear {
  margin-top: 8px;
  color: #ff8787;
}

/* ---- 团子养成面板 ---- */
.growth-panel {
  margin-top: 8px;
}
.growth-head {
  display: flex;
  justify-content: space-between;
  align-items: baseline;
  gap: 8px;
}
.growth-title {
  font-size: 13px;
  color: #ffd6e2;
  font-weight: 600;
}
.growth-exp {
  font-size: 11px;
  color: rgba(232, 232, 238, 0.7);
}
.growth-bar {
  margin-top: 6px;
  height: 7px;
  border-radius: 4px;
  background: rgba(255, 255, 255, 0.1);
  overflow: hidden;
}
.growth-bar-fill {
  height: 100%;
  border-radius: 4px;
  background: linear-gradient(90deg, #ff8fbe, #ffd43b);
  transition: width 0.5s cubic-bezier(0.32, 0.72, 0.35, 1);
}
.growth-exp-hint {
  margin-top: 5px;
  font-size: 10.5px;
  color: rgba(232, 232, 238, 0.42);
}
.sign-btn {
  margin-top: 10px;
  width: 100%;
  appearance: none;
  border: 1px solid rgba(255, 143, 190, 0.35);
  background: rgba(255, 143, 190, 0.14);
  color: #ffd6e2;
  font-size: 12px;
  padding: 7px 0;
  border-radius: 10px;
  cursor: pointer;
  transition:
    background 0.15s,
    transform 0.1s;
}
.sign-btn:hover:not(:disabled) {
  background: rgba(255, 143, 190, 0.26);
}
.sign-btn:active:not(:disabled) {
  transform: scale(0.98);
}
.sign-btn:disabled {
  cursor: default;
  opacity: 0.55;
}
.task-list {
  margin-top: 8px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.task-row {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 12px;
  padding: 5px 9px;
  border-radius: 8px;
  background: rgba(255, 255, 255, 0.05);
  color: rgba(232, 232, 238, 0.85);
  transition:
    background 0.2s,
    opacity 0.2s;
}
.task-row.done {
  opacity: 0.55;
  background: rgba(92, 245, 168, 0.08);
}
.task-row.done .task-name {
  text-decoration: line-through;
}
.task-check {
  width: 14px;
  text-align: center;
  color: #5cf5a8;
}
.task-xp {
  margin-left: auto;
  font-size: 11px;
  color: #ffd43b;
}
</style>
