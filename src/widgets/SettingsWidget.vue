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
