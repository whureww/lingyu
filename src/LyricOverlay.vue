<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import MarqueeText from "./components/MarqueeText.vue";

const line = ref("");
const next = ref("");
let unlisten: UnlistenFn | undefined;

onMounted(async () => {
  unlisten = await listen<{ line: string; next: string }>("lyric-line", (e) => {
    line.value = e.payload.line;
    next.value = e.payload.next;
  });
});

onUnmounted(() => unlisten?.());

async function startDrag() {
  await getCurrentWebviewWindow().startDragging();
}

function hide() {
  void invoke("toggle_desktop_lyrics", { show: false });
}
</script>

<template>
  <div class="lyric-strip" @mousedown="startDrag">
    <span class="lyric-text">
      <MarqueeText :text="line || '等待歌词 · 按住拖动 · 点 × 关闭'" />
    </span>
    <span v-if="line && next" class="lyric-next">▷ {{ next }}</span>
    <button class="lyric-close" title="关闭桌面歌词" @mousedown.stop @click="hide">
      ×
    </button>
  </div>
</template>
