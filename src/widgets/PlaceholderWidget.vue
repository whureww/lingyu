<script setup lang="ts">
defineProps<{ text?: string }>();
</script>

<template>
  <div class="placeholder">
    <p>{{ text || "开发中" }}</p>
  </div>
</template>
