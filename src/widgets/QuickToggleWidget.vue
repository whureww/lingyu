<script setup lang="ts">
import { onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";

const darkMode = ref(false);
const volume = ref(50);
const muted = ref(false);

async function refreshVolume() {
  const state = await invoke<{ volume: number; muted: boolean }>("get_volume");
  volume.value = state.volume;
  muted.value = state.muted;
}

async function onVolumeChange() {
  muted.value = false;
  await invoke("set_volume", { level: volume.value / 100 });
}

async function onToggleMute() {
  muted.value = await invoke<boolean>("toggle_mute");
}

async function onToggleDark() {
  darkMode.value = await invoke<boolean>("toggle_dark_mode");
}

onMounted(async () => {
  darkMode.value = await invoke<boolean>("get_dark_mode");
  await refreshVolume();
});
</script>

<template>
  <div class="quick">
    <div class="quick-row">
      <span class="quick-label">深色模式</span>
      <button
        class="toggle-pill"
        :class="{ on: darkMode }"
        @click="onToggleDark"
      >
        {{ darkMode ? "开" : "关" }}
      </button>
    </div>
    <div class="quick-row">
      <span class="quick-label">音量</span>
      <input
        class="volume-slider"
        type="range"
        min="0"
        max="100"
        :value="volume"
        @change="onVolumeChange"
      />
      <span class="quick-value">{{ volume }}</span>
    </div>
    <div class="quick-row">
      <span class="quick-label">静音</span>
      <button class="toggle-pill" :class="{ on: muted }" @click="onToggleMute">
        {{ muted ? "已静音" : "未静音" }}
      </button>
    </div>
  </div>
</template>
