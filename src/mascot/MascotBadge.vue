<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from "vue";
import { useIslandStore } from "../store/island";

const island = useIslandStore();
const root = ref<HTMLElement | null>(null);

const state = computed(() => {
  if (island.aiState === "thinking") return "thinking";
  if (island.mode === "widget" && island.activeWidget === "ai") return "listening";
  return "idle";
});

// 心情：AI 对话状态优先，其次由番茄钟/气泡/投喂推导
const moodClass = computed(() => `mood-${island.mascotMood}`);

// 眼珠跟随鼠标：光标去哪，AI 看哪
const pupilDx = ref(0);
const pupilDy = ref(0);

function onMouseMove(e: MouseEvent) {
  const el = root.value;
  if (!el) return;
  const r = el.getBoundingClientRect();
  const cx = r.left + r.width / 2;
  const cy = r.top + r.height / 2;
  const dx = e.clientX - cx;
  const dy = e.clientY - cy;
  const dist = Math.hypot(dx, dy) || 1;
  const k = Math.min(1, dist / 140);
  pupilDx.value = (dx / dist) * 2.2 * k;
  pupilDy.value = (dy / dist) * 1.6 * k;
}

onMounted(() => window.addEventListener("mousemove", onMouseMove));
onUnmounted(() => window.removeEventListener("mousemove", onMouseMove));
</script>

<template>
  <div
    ref="root"
    class="mascot"
    :class="[state, moodClass]"
    title="AI 助手（点击对话，拖文件投喂）"
    @click.stop="island.openWidget('ai')"
  >
    <svg class="face" viewBox="0 0 40 40">
      <defs>
        <radialGradient id="mascot-body" cx="32%" cy="28%" r="85%">
          <stop offset="0%" stop-color="#ffe1ec" />
          <stop offset="55%" stop-color="#ffb3d0" />
          <stop offset="100%" stop-color="#ff8fbe" />
        </radialGradient>
      </defs>
      <!-- 猫耳 -->
      <path class="ear" d="M8.8 14.5 Q4.5 3 15.5 6.8 Q11.5 9.5 8.8 14.5 Z" />
      <path class="ear" d="M31.2 14.5 Q35.5 3 24.5 6.8 Q28.5 9.5 31.2 14.5 Z" />
      <!-- 脸 -->
      <circle class="head" cx="20" cy="22" r="16.5" />
      <!-- 腮红 -->
      <ellipse class="blush" cx="9" cy="24.5" rx="2.6" ry="1.8" />
      <ellipse class="blush" cx="31" cy="24.5" rx="2.6" ry="1.8" />
      <!-- 睁眼（默认） -->
      <g class="eyes" :style="{ transform: `translate(${pupilDx}px, ${pupilDy}px)` }">
        <g class="eye">
          <ellipse cx="13.5" cy="18" rx="3.1" ry="4" />
          <circle class="shine" cx="14.6" cy="16.3" r="1.3" />
          <circle class="shine small" cx="12.3" cy="20.1" r="0.7" />
        </g>
        <g class="eye">
          <ellipse cx="26.5" cy="18" rx="3.1" ry="4" />
          <circle class="shine" cx="27.6" cy="16.3" r="1.3" />
          <circle class="shine small" cx="25.3" cy="20.1" r="0.7" />
        </g>
      </g>
      <!-- 眯眯眼（哈欠/庆祝/干饭） -->
      <g class="eyes-happy">
        <path d="M10.5 17.5 Q13.5 14.8 16.5 17.5" />
        <path d="M23.5 17.5 Q26.5 14.8 29.5 17.5" />
      </g>
      <!-- 汗滴（着急） -->
      <path
        class="sweat"
        d="M32.5 11.5 Q34 9 35.5 11.5 Q36.6 13.4 34 13.9 Q31.6 13.6 32.5 11.5 Z"
      />
      <!-- 好奇问号 -->
      <text class="qmark" x="31" y="9">?</text>
      <!-- 待机：ω 猫嘴微笑 -->
      <path class="mouth mouth-idle" d="M14.8 25.6 Q17.4 28.2 20 26.1 Q22.6 28.2 25.2 25.6" />
      <!-- 聆听：张嘴说话 -->
      <ellipse class="mouth mouth-listen" cx="20" cy="26.8" rx="2.8" ry="3.1" />
      <!-- 思考：抿嘴小波浪 -->
      <path class="mouth mouth-think" d="M14.8 26.6 Q17.2 24.7 19.6 26.6 Q22 28.5 24.4 26.6" />
      <!-- 着急：小 o 嘴 -->
      <circle class="mouth mouth-urgent" cx="20" cy="27" r="2.2" />
      <!-- 哈欠：大张嘴 -->
      <ellipse class="mouth mouth-yawn" cx="20" cy="27.5" rx="3.6" ry="4.2" />
      <!-- 庆祝：咧嘴笑 -->
      <path class="mouth mouth-happy" d="M13.8 25 Q20 31.5 26.2 25 Q20 28.4 13.8 25 Z" />
      <!-- 干饭：咀嚼嘴 -->
      <ellipse class="mouth mouth-eat" cx="20" cy="26.8" rx="3.2" ry="2.6" />
    </svg>
    <!-- 庆祝彩纸 -->
    <span v-if="island.mascotMood === 'celebrate'" class="confetti">
      <i /><i /><i /><i /><i /><i />
    </span>
  </div>
</template>
