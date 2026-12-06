<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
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

// 节日彩蛋：换装 + 装饰
const festival = computed(() => {
  const d = new Date();
  const md = `${d.getMonth() + 1}-${d.getDate()}`;
  if (md === "12-25") return "xmas";
  if (md === "1-1") return "newyear";
  if (md === "10-1") return "national";
  return "";
});

const festivalClass = computed(() => (festival.value ? `fest-${festival.value}` : ""));
const level = computed(() => island.growth.level);

// 升级小动画：levelUpTick 变化后播 3 秒 level-up 弹跳 + 星星爆闪
const levelUp = ref(false);
let levelUpTimer: number | undefined;
watch(
  () => island.levelUpTick,
  () => {
    levelUp.value = true;
    window.clearTimeout(levelUpTimer);
    levelUpTimer = window.setTimeout(() => {
      levelUp.value = false;
    }, 3000);
  },
);
onUnmounted(() => window.clearTimeout(levelUpTimer));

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
    :class="[state, moodClass, festivalClass, { 'level-up': levelUp }]"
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
      <!-- 蝴蝶结（Lv.2） -->
      <g v-if="level >= 2" class="acc-bow">
        <path d="M3.5 8.5 Q1 6.5 1.8 10.2 Q1 13.5 3.5 11.5 Q5 10 3.5 8.5 Z" />
        <path d="M3.5 8.5 Q6.5 5.5 8.2 9.2 Q6.5 13 3.5 11.5 Q2.5 10 3.5 8.5 Z" />
        <circle cx="3.9" cy="10" r="1.4" />
      </g>
      <!-- 脸 -->
      <circle class="head" cx="20" cy="22" r="16.5" />
      <!-- 圆框眼镜（Lv.3） -->
      <g v-if="level >= 3" class="acc-glasses">
        <circle cx="13.5" cy="18" r="4.9" />
        <circle cx="26.5" cy="18" r="4.9" />
        <path d="M18.4 17.2 Q20 15.8 21.6 17.2" />
      </g>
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
      <!-- 小黄帽（Lv.4） -->
      <g v-if="level >= 4" class="acc-hat">
        <path d="M8 11 Q20 0.5 32 11 Q20 6.5 8 11 Z" />
        <path d="M8 11 Q20 6.5 32 11 L31 13.8 Q20 9.8 9 13.8 Z" />
        <circle cx="20" cy="3.5" r="2.2" />
      </g>
      <!-- 小星星（Lv.5）：额头印记 -->
      <g v-if="level >= 5" class="acc-star">
        <path
          d="M20 13.2 L21.1 16.2 L24.2 16.2 L21.7 18.1 L22.7 21.1 L20 19.3 L17.3 21.1 L18.3 18.1 L15.8 16.2 L18.9 16.2 Z"
        />
      </g>
      <!-- 皇冠（Lv.6）：叠加在小黄帽上方 -->
      <g v-if="level >= 6" class="acc-crown">
        <path d="M11 2.2 L14.5 5.5 L17.5 1.5 L20 5 L22.5 1.5 L25.5 5.5 L29 2.2 L28.2 8 L11.8 8 Z" />
        <circle cx="11" cy="2.2" r="1.3" />
        <circle cx="20" cy="1.6" r="1.3" />
        <circle cx="29" cy="2.2" r="1.3" />
      </g>
      <!-- 圣诞帽（12-25） -->
      <g class="santa">
        <path d="M9 11.5 Q20 -2 33 11 Q21 6.5 9 11.5 Z" />
        <rect x="8" y="10.5" width="26" height="4.5" rx="2.2" />
        <circle cx="33" cy="8.5" r="2.5" />
      </g>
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
    <!-- 庆祝彩纸 / 新年常驻 -->
    <span
      v-if="island.mascotMood === 'celebrate' || festival === 'newyear'"
      class="confetti"
    >
      <i /><i /><i /><i /><i /><i />
    </span>
    <!-- 升级星星爆闪 + Lv UP 飘字 -->
    <span v-if="levelUp" class="levelup-burst"><i /><i /><i /><i /><i /><i /></span>
    <span v-if="levelUp" class="levelup-text">LEVEL UP!</span>
    <!-- 圣诞飘雪 -->
    <span v-if="festival === 'xmas'" class="snow">
      <i /><i /><i /><i /><i /><i />
    </span>
  </div>
</template>
