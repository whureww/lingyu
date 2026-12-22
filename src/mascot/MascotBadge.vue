<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import "../styles/mascot.css";
import { useIslandStore } from "../store/island";

const props = defineProps<{ orb?: boolean }>();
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
  if (props.orb) return "";
  const d = new Date();
  const md = `${d.getMonth() + 1}-${d.getDate()}`;
  if (md === "12-25") return "xmas";
  if (md === "1-1") return "newyear";
  if (md === "10-1") return "national";
  return "";
});

const festivalClass = computed(() => (festival.value ? `fest-${festival.value}` : ""));
const level = computed(() => props.orb ? 1 : island.growth.level);

// 升级小动画：levelUpTick 变化后播 3 秒 level-up 弹跳 + 星星爆闪
const levelUp = ref(false);
let levelUpTimer: number | undefined;
watch(
  () => island.levelUpTick,
  () => {
    if (props.orb) return;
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

const tricks = ["wave", "wink", "tilt", "nap", "pat", "peek"] as const;
const action = ref<typeof tricks[number] | "">("");
let nextTrick = 0;
let timer: number | undefined;
let rest: number | undefined;
function act(trick: typeof tricks[number]) {
  if (props.orb || matchMedia("(prefers-reduced-motion: reduce)").matches || island.animSpeed === "off" || state.value !== "idle" ||
      !["idle", "dance"].includes(island.mascotMood) || levelUp.value) return;
  window.clearTimeout(rest);
  action.value = trick;
  rest = window.setTimeout(() => action.value = "", trick === "nap" ? 3000 : 1600);
}
function cycle() {
  if (!props.orb && !document.hidden && island.mascotMood === "idle" && !action.value) {
    act(tricks[nextTrick++ % tricks.length]!);
  }
  timer = window.setTimeout(cycle, 8500 + Math.random() * 7500);
}
function resetEyes() { pupilDx.value = 0; pupilDy.value = 0; }
watch([state, () => island.mascotMood], () => { action.value = ""; });
onMounted(() => {
  if (props.orb) return;
  window.addEventListener("mousemove", onMouseMove);
  document.addEventListener("mouseleave", resetEyes);
  timer = window.setTimeout(cycle, 5400);
});
onUnmounted(() => {
  window.clearTimeout(timer);
  window.clearTimeout(rest);
  window.removeEventListener("mousemove", onMouseMove);
  document.removeEventListener("mouseleave", resetEyes);
});
</script>

<template>
  <span
    ref="root"
    class="mascot"
    :class="orb ? ['orb-cat'] : [state, moodClass, festivalClass, 'act-' + action, { 'level-up': levelUp }]"
    :title="orb ? undefined : 'AI 助手（点击对话，拖文件投喂）'"
    :role="orb ? undefined : 'button'"
    :tabindex="orb ? undefined : 0"
    @mouseenter="act('wave')"
    @keydown.enter.stop="!orb && island.openWidget('ai')"
    @keydown.space.prevent.stop="!orb && island.openWidget('ai')"
    @click="!orb && ($event.stopPropagation(), island.openWidget('ai'))"
  >
    <svg class="face" viewBox="0 0 100 100" aria-hidden="true">
      <defs>
        <radialGradient id="dumpling-pink" cx=".33" cy=".22" r=".84">
          <stop stop-color="#ffe6ea"/><stop offset=".62" stop-color="#ffb6d0"/><stop offset=".92" stop-color="#ee87a9"/><stop offset="1" stop-color="#bd647f"/>
        </radialGradient>
        <linearGradient id="dumpling-cream" x2=".65" y2="1">
          <stop stop-color="#fff"/><stop offset=".5" stop-color="#ffede4"/><stop offset="1" stop-color="#bba0ac"/>
        </linearGradient>
        <radialGradient id="dumpling-blue" cx=".25" cy=".18" r=".87">
          <stop stop-color="#bcd3ff"/><stop offset=".67" stop-color="#8fa9fa"/><stop offset="1" stop-color="#6376cd"/>
        </radialGradient>
        <linearGradient id="dumpling-eye" x2=".22" y2="1">
          <stop stop-color="#85432e"/><stop offset=".4" stop-color="#311521"/><stop offset="1" stop-color="#753431"/>
        </linearGradient>
      </defs>
      <g class="d-head">
        <path d="M11 49C10 -7 90 -7 89 49" fill="none" stroke="url(#dumpling-cream)" stroke-width="9"/>
        <g v-for="side in [0,1]" :key="side" :transform="side ? 'translate(100 0) scale(-1 1)' : ''">
          <g class="d-ear" :class="side ? 'right' : 'left'">
            <path fill="url(#dumpling-pink)" d="M21 40Q24 1 38 18L47 29Z"/>
            <path fill="#ff7897" d="M26 31Q29 13 35 22L39 26Z"/>
          </g>
        </g>
        <path d="M15 59C15 34 30 22 50 22S85 34 85 59Q85 84 50 84T15 59Z" fill="url(#dumpling-pink)"/>
        <g v-for="i in [0,1]" :key="'cup'+i" :transform="i ? 'translate(100 0) scale(-1 1)' : ''">
          <rect x="9" y="29" width="14" height="39" rx="7" fill="url(#dumpling-cream)"/>
          <ellipse cx="10.5" cy="49" rx="8" ry="16" fill="url(#dumpling-blue)"/>
          <path d="M9 39Q5 49 9 59" fill="none" stroke="#d4ecff" stroke-width="1.5" stroke-linecap="round" class="d-led"/>
        </g>
        <g v-for="(cx,i) of [35,65]" :key="cx">
          <ellipse :cx="i ? 70 : 30" cy="55" rx="6" ry="4.3" fill="#ff8e92"/>
          <path :transform="'translate('+(i ? 68 : 28)+' 55)'" d="M-1 1L1 -1M2 1L4 -1" stroke="#f56375" stroke-width="1.6" stroke-linecap="round"/>
          <g :transform="'translate('+cx+' 45)'">
            <g class="d-open" :class="i ? 'right' : 'left'">
              <g :transform="'translate('+pupilDx+' '+pupilDy+')'">
                <circle r="6.7" fill="url(#dumpling-eye)"/>
                <circle cx="2" cy="-2.8" r="2.25" fill="white"/>
                <ellipse cx="-3" cy="-2.4" rx="1.1" ry="2.1" fill="#ffd49f" transform="rotate(28)"/>
              </g>
            </g>
            <path class="d-closed" :class="i ? 'right' : 'left'" d="M-5 1Q0 -6 5 1"/>
          </g>
        </g>
        <path class="d-smile" d="M44.5 48Q47 52.5 50 48Q53 52.5 55.5 48"/>
        <ellipse class="d-talk" cx="50" cy="51" rx="3.8" ry="4.3" fill="#843039" stroke="#551d1d" stroke-width="1.4"/>
        <path class="d-sweat" fill="#58c9ff" stroke="white" d="M76 18Q66 32 76 32Q86 32 76 18"/>
        <g v-if="level >= 3" class="acc-glasses" stroke-width="2"><circle cx="35" cy="45" r="9"/><circle cx="65" cy="45" r="9"/><path d="M44 45Q50 41 56 45"/></g>
        <g v-if="level >= 2" class="acc-bow" transform="translate(16 2) scale(2.25)"><path d="M4 10Q-1 5 0 10Q-1 15 4 10Q9 15 8 10Q9 5 4 10"/><circle cx="4" cy="10" r="1.5"/></g>
        <g v-if="level >= 4 && level < 6" class="acc-hat"><path d="M37 22Q50 1 63 22ZM34 22Q50 16 66 22L65 26Q50 21 35 26Z"/><circle cx="50" cy="12" r="2"/></g>
        <g v-if="level >= 5" class="acc-star"><path d="M50 24L52 29L58 30L53 33L54 38L50 35L46 38L47 33L42 30L48 29Z"/></g>
        <g v-if="level >= 6" class="acc-crown"><path d="M34 6L44 12L50 3L56 12L66 6L62 21H38Z"/></g>
        <g v-if="festival==='xmas'" class="santa"><path d="M32 20Q58 -8 71 15Q53 9 62 21Z"/><rect x="30" y="18" width="35" height="6" rx="3"/><circle cx="70" cy="14" r="5"/></g>
        <text v-if="!orb && island.mascotMood==='curious'" x="75" y="24" class="d-question">?</text>
        <text v-if="action==='nap'" x="70" y="21" class="d-question">z</text>
      </g>
      <rect x="18" y="78" width="64" height="20" rx="10" fill="#151323" stroke="#534660" stroke-width="1.1"/>
      <rect v-for="(c,i) of ['#53ebff','#65bbff','#bfb1ff','#dc96ff','#aa74ff']" :key="c"
        class="d-meter" :x="39 + i*4.7" :y="83+Math.abs(2-i)*1.4" width="3.3" :height="10-Math.abs(2-i)*2.8" rx="1.65"
        :fill="c" :style="{animationDelay: (-i*.13)+'s'}"/>
      <g v-for="(x,i) in [37,63]" :key="'paw'+x" :transform="'translate('+x+' 73)'">
        <g class="d-paw" :class="i ? 'right' : 'left'">
          <ellipse rx="10" ry="8.7" fill="url(#dumpling-pink)"/>
          <path d="M-4 3V6M0 3V6M4 3V6" stroke="#eb708b" stroke-linecap="round" stroke-width="1.7"/>
        </g>
      </g>
    </svg>
    <!-- 庆祝彩纸 / 新年常驻 -->
    <span
      v-if="!orb && (island.mascotMood === 'celebrate' || festival === 'newyear')"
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
  </span>
</template>
