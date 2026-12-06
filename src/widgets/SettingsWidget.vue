<script setup lang="ts">
import { onMounted, ref } from "vue";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { useIslandStore } from "../store/island";

const island = useIslandStore();
const autostart = ref(false);
const version = ref("");

async function toggleAutostart() {
  autostart.value = await invoke<boolean>("autostart_toggle");
}

/** 打开最新版发布页下载 */
function openReleasePage() {
  if (island.updateInfo?.url) {
    void invoke("open_url", { url: island.updateInfo.url });
  }
}

onMounted(async () => {
  autostart.value = await invoke<boolean>("autostart_status");
  version.value = await getVersion().catch(() => "0.1.0");
});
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
          <span class="update-new">新版本 v{{ island.updateInfo.version }}</span>
          <button class="update-btn" @click="openReleasePage">前往下载</button>
        </template>
        <template v-else>
          <button class="update-btn" :disabled="island.updateChecking" @click="island.checkUpdate(false)">
            {{ island.updateChecking ? "检查中…" : "检查更新" }}
          </button>
          <span v-if="island.updateMsg" class="update-hint">{{ island.updateMsg }}</span>
        </template>
      </span>
    </div>

    <div class="quick-row">
      <span class="quick-label">团子成长</span>
      <span class="growth-value">
        Lv.{{ island.growth.level }} · {{ island.growth.points }} 点
        <span class="growth-hint">（开机/番茄/投喂攒点升级换装）</span>
      </span>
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
</style>
