<script setup lang="ts">
import CommandIcon from './CommandIcon.vue'
import TitleHighlight from './TitleHighlight.vue'
import type { CommandItem } from '../types'

defineProps<{
  command: CommandItem
  index: number
  selected: boolean
  busy?: boolean
  pending?: boolean
  detailed?: boolean
}>()

defineEmits<{
  execute: [command: CommandItem]
  menu: [event: MouseEvent]
}>()
</script>

<template>
  <div class="command-tile" :class="{ selected, 'has-description': command.subtitle && command.subtitle !== command.source }" @contextmenu.prevent.stop="$emit('menu', $event)">
    <button
      :id="`command-${index}`"
      class="command-activate"
      :data-command-index="index"
      :title="command.subtitle && command.subtitle !== command.title ? `${command.title}\n${command.subtitle}` : command.title"
      :tabindex="selected ? 0 : -1"
      :aria-label="`${command.title}，${command.subtitle}`"
      :aria-current="selected ? 'true' : undefined"
      :disabled="busy"
      :aria-disabled="busy || pending"
      @mousedown.prevent
      @click="!pending && $emit('execute', command)"
    >
      <CommandIcon :kind="command.kind" :icon="command.icon" :id="command.id" />
      <span class="command-title"><TitleHighlight :title="command.title" :ranges="command.matchedRanges" /></span>
      <span v-if="detailed && command.subtitle !== command.source" class="command-description">{{ command.subtitle }}</span>
      <span v-if="detailed && command.source" class="command-source" :title="command.source">{{ command.source }}</span>
      <span v-if="command.kind === 'calculator'" class="command-hint">复制结果</span>
    </button>
  </div>
</template>
