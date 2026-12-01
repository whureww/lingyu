<script setup lang="ts">
import { computed, onMounted, onUnmounted } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useIslandStore } from "../store/island";
import MarqueeText from "../components/MarqueeText.vue";

const island = useIslandStore();

const media = computed(() => island.media);

const artUrl = computed(() =>
  island.artBase64 ? `data:image/png;base64,${island.artBase64}` : "",
);

const progressPct = computed(() => {
  if (island.lyricDuration <= 0 && !island.progressKnown) return 0;
  const dur = island.progressKnown
    ? (media.value?.durationMs ?? 0)
    : island.lyricDuration;
  if (dur <= 0) return 0;
  return Math.min(100, (island.displayPos / dur) * 100);
});

function fmt(ms: number): string {
  if (ms <= 0) return "--:--";
  const total = Math.floor(ms / 1000);
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

let unlisten: UnlistenFn | undefined;

async function onMountedHook() {
  unlisten = await listen("media-updated", (e) => island.onMediaEvent(e.payload as never));
}

onMounted(onMountedHook);

onUnmounted(() => unlisten?.());
</script>

<template>
  <div class="media">
    <template v-if="media && media.title">
      <div class="media-main">
        <img v-if="artUrl" class="media-art" :src="artUrl" alt="封面" />
        <div v-else class="media-art media-art-empty">
          <svg viewBox="0 0 24 24" width="20" height="20" fill="currentColor">
            <path d="M9 18.5a3 3 0 1 1-2-2.83V6l11-2v10.5a3 3 0 1 1-2-2.83V7.4L9 9.05z" />
          </svg>
        </div>
        <div class="media-info">
          <span class="media-title" :title="media.title">{{ media.title }}</span>
          <span class="media-artist" :title="media.artist">
            {{ media.artist || media.app }}
          </span>
        </div>
        <button class="toolbar-btn" :class="{ 'lyric-on': island.desktopLyricsOn }" @click="island.toggleDesktopLyrics()">
          桌面歌词
        </button>
      </div>

      <!-- 歌词区（状态常驻，打开即显示当前进度与歌词） -->
      <div v-if="island.lyrics.length" class="lyric-box">
        <span class="lyric-current">
          <MarqueeText
            :text="island.lyricIndex >= 0 ? island.lyrics[island.lyricIndex].text : '等待播放...'"
          />
        </span>
        <span v-if="island.lyricIndex + 1 < island.lyrics.length" class="lyric-next-line">
          {{ island.lyrics[island.lyricIndex + 1].text }}
        </span>
      </div>
      <p v-else class="lyric-miss">
        {{ island.lyricError || "未匹配到歌词" }}
      </p>

      <!-- 进度 -->
      <template v-if="island.progressKnown || island.lyricDuration > 0">
        <div class="media-progress">
          <div class="media-bar">
            <div class="media-bar-fill" :style="{ width: progressPct + '%' }"></div>
          </div>
          <div class="media-times">
            <span>{{ fmt(island.displayPos) }}</span>
            <span>{{ fmt(island.progressKnown ? (media?.durationMs ?? 0) : island.lyricDuration) }}</span>
          </div>
        </div>
        <span v-if="!island.progressKnown" class="media-note">进度为估算值（播放器未上报进度），seek 或暂停可能产生偏差</span>
      </template>

      <div class="media-controls">
        <button class="ctrl-btn" title="上一首" @click="invoke('media_prev')">
          <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor">
            <path d="M7 6h2v12H7zM20 6l-10 6 10 6z" />
          </svg>
        </button>
        <button class="ctrl-btn play" :title="media.playing ? '暂停' : '播放'" @click="invoke('media_toggle_play')">
          <svg v-if="media.playing" viewBox="0 0 24 24" width="20" height="20" fill="currentColor">
            <path d="M7 5h4v14H7zM13 5h4v14h-4z" />
          </svg>
          <svg v-else viewBox="0 0 24 24" width="20" height="20" fill="currentColor">
            <path d="M8 5l12 7-12 7z" />
          </svg>
        </button>
        <button class="ctrl-btn" title="下一首" @click="invoke('media_next')">
          <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor">
            <path d="M15 6h2v12h-2zM4 6l10 6-10 6z" />
          </svg>
        </button>
      </div>
      <span v-if="media.app" class="media-app">来自 {{ media.app }}</span>
    </template>
    <p v-else class="empty-hint">当前没有正在播放的媒体，打开音乐或视频试试</p>
  </div>
</template>
