<script setup lang="ts">
import { computed } from 'vue'

const props = defineProps<{ title: string; ranges?: [number, number][] }>()
const segments = computed(() => {
  const parts: { text: string; matched: boolean }[] = []
  let offset = 0
  for (const [start, end] of props.ranges || []) {
    if (start > offset) parts.push({ text: props.title.slice(offset, start), matched: false })
    parts.push({ text: props.title.slice(start, end), matched: true })
    offset = end
  }
  if (offset < props.title.length) parts.push({ text: props.title.slice(offset), matched: false })
  return parts
})
</script>

<template>
  <template v-for="(segment, index) in segments" :key="index"><mark v-if="segment.matched" class="title-match">{{ segment.text }}</mark><template v-else>{{ segment.text }}</template></template>
</template>
