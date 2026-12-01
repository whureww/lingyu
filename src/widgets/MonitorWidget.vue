<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";

interface MonitorStats {
  cpu: number;
  mem_used_gb: number;
  mem_total_gb: number;
  rx_kbps: number;
  tx_kbps: number;
}

const stats = ref<MonitorStats | null>(null);
let timer: number | undefined;

const memPct = computed(() => {
  if (!stats.value || stats.value.mem_total_gb <= 0) return 0;
  return Math.round((stats.value.mem_used_gb / stats.value.mem_total_gb) * 100);
});

onMounted(() => {
  const tick = async () => {
    stats.value = await invoke<MonitorStats>("get_monitor_stats");
  };
  void tick();
  timer = window.setInterval(tick, 1000);
});

onUnmounted(() => window.clearInterval(timer));
</script>

<template>
  <div class="monitor">
    <div class="stat-row">
      <span class="stat-label">CPU</span>
      <div class="stat-bar">
        <div class="stat-fill" :style="{ width: (stats?.cpu ?? 0) + '%' }"></div>
      </div>
      <span class="stat-value">{{ (stats?.cpu ?? 0).toFixed(0) }}%</span>
    </div>
    <div class="stat-row">
      <span class="stat-label">内存</span>
      <div class="stat-bar">
        <div class="stat-fill" :style="{ width: memPct + '%' }"></div>
      </div>
      <span class="stat-value">
        {{ stats ? stats.mem_used_gb.toFixed(1) + " / " + stats.mem_total_gb.toFixed(1) + " G" : "-" }}
      </span>
    </div>
    <div class="net-row">
      <span>下载 {{ (stats?.rx_kbps ?? 0).toFixed(1) }} KB/s</span>
      <span>上传 {{ (stats?.tx_kbps ?? 0).toFixed(1) }} KB/s</span>
    </div>
  </div>
</template>
