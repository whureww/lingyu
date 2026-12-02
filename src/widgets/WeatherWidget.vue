<script setup lang="ts">
import { onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { useIslandStore } from "../store/island";
import SvgIcon from "../components/SvgIcon.vue";
import { wmoKind } from "../components/iconPaths";

const island = useIslandStore();
const city = ref("");
const saving = ref(false);

/** WMO 天气代码 → 中文描述 */
function codeText(code: number): string {
  if (code === 0) return "晴";
  if (code <= 3) return "多云";
  if (code <= 48) return "雾";
  if (code <= 57) return "毛毛雨";
  if (code <= 67) return "雨";
  if (code <= 77) return "雪";
  if (code <= 82) return "阵雨";
  if (code <= 86) return "阵雪";
  return "雷暴";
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

/** 清空城市 = 回到 IP 自动定位模式 */
async function autoLocate() {
  city.value = "";
  await saveCity();
}

onMounted(async () => {
  city.value = await invoke<string>("weather_get_city");
});
</script>

<template>
  <div class="weather">
    <template v-if="island.weather">
      <div class="weather-now">
        <span class="weather-icon">
          <SvgIcon :icon="wmoKind(island.weather.code)" :size="46" />
        </span>
        <div class="weather-main">
          <span class="weather-temp">{{ Math.round(island.weather.temp) }}°C</span>
          <span class="weather-desc">
            {{ codeText(island.weather.code) }} · {{ island.weather.city }}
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
        placeholder="留空自动定位，或填城市/区/县名"
        @keydown.enter="saveCity"
      />
      <button class="toolbar-btn" :disabled="saving" @click="saveCity">保存</button>
      <button class="toolbar-btn" :disabled="saving" @click="island.refreshWeather()">
        刷新
      </button>
    </div>
    <div class="weather-actions">
      <button class="toolbar-btn" :disabled="saving" @click="autoLocate">
        自动定位
      </button>
    </div>
    <p class="weather-note">
      自动定位优先使用系统定位（GPS / Wi-Fi，需系统开启「定位服务」），失败才按网络估算；区县名可直接搜索
    </p>
  </div>
</template>
