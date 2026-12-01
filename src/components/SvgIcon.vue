<script setup lang="ts">
import { computed } from "vue";
import { ICON_PATHS } from "./iconPaths";

const props = defineProps<{ icon: string; size?: number }>();

const markup = computed(() => ICON_PATHS[props.icon] ?? "");
const px = computed(() => props.size ?? 16);
</script>

<template>
  <!-- eslint-disable-next-line vue/no-v-html：图标内容为本地静态路径，无注入风险 -->
  <svg
    :width="px"
    :height="px"
    viewBox="0 0 24 24"
    class="svg-icon"
    aria-hidden="true"
    v-html="markup"
  />
</template>
