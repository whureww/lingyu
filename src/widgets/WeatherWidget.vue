<script setup lang="ts">
import { onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { useIslandStore } from "../store/island";

const island = useIslandStore();
const city = ref("");
const saving = ref(false);

/** WMO 天气代码 → 图标与中文描述 */
function codeInfo(code: number): { icon: string; text: string } {
  if (code === 0) return { icon: "☀️", text: "晴" };
  if (code <= 3) return { icon: "⛅", text: "多云" };
  if (code <= 48) return { icon: "🌫️", text: "雾" };
  if (code <= 57) return { icon: "🌦️", text: "毛毛雨" };
  if (code <= 67) return { icon: "🌧️", text: "雨" };
  if (code <= 77) return { icon: "🌨️", text: "雪" };
  if (code <= 82) return { icon: "🌧️", text: "阵雨" };
  if (code <= 86) return { icon: "🌨️", text: "阵雪" };
  return { icon: "⛈️", text: "雷暴" };
}

async function saveCity() {
  saving.value = true;
  try {
    await invoke("weather_save_city", { city: city.value.trim() });
    await island.refreshWeather();
  } finally {
    saving.value = false;
  }
}

onMounted(async () => {
  city.value = await invoke<string>("weather_get_city");
});
</script>

<template>
  <div class="weather">
    <template v-if="island.weather">
      <div class="weather-now">
        <span class="weather-icon">{{
          codeInfo(island.weather.code).icon
        }}</span>
        <div class="weather-main">
          <span class="weather-temp">{{ Math.round(island.weather.temp) }}°C</span>
          <span class="weather-desc">
            {{ codeInfo(island.weather.code).text }} · {{ island.weather.city }}
          </span>
        </div>
      </div>
      <div class="weather-detail">
        <div class="weather-cell">
          <span class="cell-label">体感</span>
          <span class="cell-value">{{ Math.round(island.weather.feels) }}°</span>
        </div>
        <div class="weather-cell">
          <span class="cell-label">今日</span>
          <span class="cell-value">
            {{ Math.round(island.weather.t_min) }}° ~ {{ Math.round(island.weather.t_max) }}°
          </span>
        </div>
        <div class="weather-cell">
          <span class="cell-label">湿度</span>
          <span class="cell-value">{{ Math.round(island.weather.humidity) }}%</span>
        </div>
        <div class="weather-cell">
          <span class="cell-label">风速</span>
          <span class="cell-value">{{ island.weather.wind.toFixed(1) }} km/h</span>
        </div>
      </div>
    </template>
    <p v-else class="empty-hint">天气获取中或失败，可切换城市后重试</p>

    <div class="weather-city">
      <input
        v-model="city"
        placeholder="输入城市名，如：昆明"
        @keydown.enter="saveCity"
      />
      <button class="toolbar-btn" :disabled="saving" @click="saveCity">保存</button>
      <button class="toolbar-btn" :disabled="saving" @click="island.refreshWeather()">
        刷新
      </button>
    </div>
    <p class="weather-note">收起岛后，无媒体播放时胶囊会显示天气速览</p>
  </div>
</template>
