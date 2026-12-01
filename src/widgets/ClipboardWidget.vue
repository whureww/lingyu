<script setup lang="ts">
import { onMounted, onUnmounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { sniffClip, type ClipKind } from "../store/island";

interface ClipItem {
  text: string;
  time: string;
}

const KIND_ICON: Record<ClipKind, string> = {
  text: "📋",
  code: "🔢",
  url: "🔗",
  ip: "🌐",
  email: "✉️",
  color: "🎨",
  json: "{ }",
  error: "⚠️",
};

const items = ref<ClipItem[]>([]);
const copiedIndex = ref<number | null>(null);
let unlisten: UnlistenFn | undefined;

async function refresh() {
  items.value = await invoke<ClipItem[]>("get_clipboard_history");
}

async function copy(index: number, text: string) {
  await invoke("copy_clipboard_text", { text });
  copiedIndex.value = index;
  window.setTimeout(() => (copiedIndex.value = null), 1200);
}

/** 链接条目额外提供一键打开 */
function openLink(text: string) {
  void invoke("open_url", { url: text.trim() });
}

onMounted(async () => {
  await refresh();
  unlisten = await listen("clipboard-changed", refresh);
});

onUnmounted(() => unlisten?.());
</script>

<template>
  <div class="clipboard-list">
    <p v-if="items.length === 0" class="empty-hint">暂无剪贴板记录，复制些内容试试</p>
    <div
      v-for="(item, index) in items"
      :key="item.time + index"
      class="clip-item"
      @click="copy(index, item.text)"
    >
      <span class="clip-kind" :title="sniffClip(item.text).label">
        {{ KIND_ICON[sniffClip(item.text).kind] }}
      </span>
      <span class="clip-text">{{ item.text }}</span>
      <span
        v-if="sniffClip(item.text).kind === 'url'"
        class="clip-action"
        title="打开链接"
        @click.stop="openLink(item.text)"
      >
        打开
      </span>
      <span class="clip-meta">
        {{ copiedIndex === index ? "已复制" : item.time }}
      </span>
    </div>
  </div>
</template>
