<script setup lang="ts">
import { useIslandStore } from "../store/island";

const island = useIslandStore();

function fmt(ms: number) {
  const total = Math.ceil(ms / 1000);
  const mm = String(Math.floor(total / 60)).padStart(2, "0");
  const ss = String(total % 60).padStart(2, "0");
  return `${mm}:${ss}`;
}
</script>

<template>
  <div class="pomo">
    <template v-if="island.pomodoro.phase === 'idle'">
      <p class="pomo-empty">开始一个专注番茄吧，收起岛后胶囊会显示倒计时</p>
      <div class="pomo-actions">
        <button class="primary-btn" @click="island.pomoStart('focus', 25)">
          专注 25 分钟
        </button>
        <button class="toggle-pill" @click="island.pomoStart('break', 5)">
          先小憩 5 分钟
        </button>
      </div>
    </template>

    <template v-else>
      <span
        class="pomo-phase"
        :class="{ break: island.pomodoro.phase === 'break' }"
      >
        {{ island.pomodoro.phase === "focus" ? "专注中" : "休息中" }}
        {{ island.pomodoro.paused ? "（已暂停）" : "" }}
      </span>
      <span class="pomo-time">{{ fmt(island.pomoRemaining) }}</span>
      <div class="pomo-actions">
        <button
          v-if="!island.pomodoro.paused"
          class="toggle-pill"
          @click="island.pomoPause()"
        >
          暂停
        </button>
        <button v-else class="primary-btn resume" @click="island.pomoResume()">
          继续
        </button>
        <button class="toggle-pill" @click="island.pomoSkip()">跳过</button>
        <button class="toggle-pill stop" @click="island.pomoStop()">结束</button>
      </div>
      <p class="pomo-rounds">今天已完成 {{ island.pomodoro.rounds }} 个番茄</p>
    </template>
  </div>
</template>
