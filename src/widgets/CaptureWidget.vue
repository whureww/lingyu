<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useIslandStore } from "../store/island";

const island = useIslandStore();

interface ScreenshotInfo {
  name: string;
  path: string;
  dir: string;
}

const shot = ref<ScreenshotInfo | null>(null);
const taking = ref(false);
const recording = ref(false);
const recSeconds = ref(0);
const gifPath = ref("");
const recError = ref("");
let recTimer: number | undefined;
let unlistenRec: UnlistenFn | undefined;

async function capture() {
  taking.value = true;
  try {
    shot.value = await invoke<ScreenshotInfo>("take_screenshot");
  } finally {
    taking.value = false;
  }
}

// 全局快捷键触发：进卡片后自动截屏一次
if (island.pendingScreenshot) {
  island.pendingScreenshot = false;
  void capture();
}

async function startRec() {
  recError.value = "";
  gifPath.value = "";
  try {
    await invoke("start_recording");
    recording.value = true;
    recSeconds.value = 0;
    recTimer = window.setInterval(() => {
      recSeconds.value += 1;
    }, 1000);
  } catch (e) {
    recError.value = String(e);
  }
}

async function stopRec() {
  await invoke("stop_recording");
}

onMounted(async () => {
  unlistenRec = await listen<{ ok: boolean; path: string; error: string }>(
    "recording-stopped",
    (e) => {
      recording.value = false;
      window.clearInterval(recTimer);
      if (e.payload.ok) {
        gifPath.value = e.payload.path;
      } else {
        recError.value = e.payload.error || "录制失败";
      }
    },
  );
});

onUnmounted(() => {
  unlistenRec?.();
  window.clearInterval(recTimer);
});
</script>

<template>
  <div class="capture">
    <button class="primary-btn" :disabled="taking" @click="capture">
      {{ taking ? "截图中..." : "截取屏幕" }}
    </button>
    <template v-if="shot">
      <img class="shot-thumb" :src="convertFileSrc(shot.path)" alt="截图预览" />
      <div class="shot-meta">
        <span class="shot-name">{{ shot.name }}</span>
        <div class="shot-actions">
          <button class="toolbar-btn" @click="invoke('open_path', { path: shot.path })">
            打开图片
          </button>
          <button class="toolbar-btn" @click="invoke('open_path', { path: shot.dir })">
            打开文件夹
          </button>
        </div>
      </div>
    </template>

    <div class="record-section">
      <div class="record-row">
        <button v-if="!recording" class="toolbar-btn" @click="startRec">开始录屏 (GIF)</button>
        <button v-else class="record-stop" @click="stopRec">
          停止录制 · {{ recSeconds }}s
        </button>
        <span class="record-hint">最长 60 秒，自动停止</span>
      </div>
      <p v-if="recError" class="record-error">{{ recError }}</p>
      <div v-if="gifPath" class="record-result">
        <span class="record-note">GIF 已保存</span>
        <button class="toolbar-btn" @click="invoke('open_path', { path: gifPath })">
          打开文件
        </button>
      </div>
    </div>
  </div>
</template>
