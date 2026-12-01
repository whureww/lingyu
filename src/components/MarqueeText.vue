<script setup lang="ts">
import { nextTick, onMounted, ref, watch } from "vue";

const props = defineProps<{ text: string }>();

const outer = ref<HTMLElement | null>(null);
const track = ref<HTMLElement | null>(null);
const overflow = ref(false);
const duration = ref(12);

function check() {
  if (!outer.value || !track.value) return;
  overflow.value = track.value.scrollWidth > outer.value.clientWidth + 2;
  duration.value = Math.max(8, Math.min(30, props.text.length * 0.6));
}

watch(
  () => props.text,
  () => {
    overflow.value = false;
    void nextTick(check);
  },
);

onMounted(check);
</script>

<template>
  <span ref="outer" class="marquee">
    <span
      ref="track"
      class="marquee-track"
      :class="{ scroll: overflow }"
      :style="{ animationDuration: duration + 's' }"
    >
      <span class="marquee-item">{{ text }}</span>
      <span v-if="overflow" class="marquee-item">{{ text }}</span>
    </span>
  </span>
</template>

<style scoped>
.marquee {
  display: block;
  overflow: hidden;
  white-space: nowrap;
  min-width: 0;
}

.marquee-track {
  display: inline-block;
  white-space: nowrap;
}

.marquee-track.scroll {
  animation: marquee-move linear infinite;
}

.marquee-item {
  padding-right: 3em;
}

@keyframes marquee-move {
  from {
    transform: translateX(0);
  }
  to {
    transform: translateX(-50%);
  }
}
</style>
