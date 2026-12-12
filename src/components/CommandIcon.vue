<script setup lang="ts">
import { AppWindow, Blocks, Calculator, Command, Copy, Download, FileSymlink, Folder, FolderPlus, Globe, Monitor, PictureInPicture2, Settings } from '@lucide/vue'
import { computed } from 'vue'
import { builtinIcons } from '../builtinIcons'

const props = defineProps<{ kind?: string; icon?: string | null; id?: string }>()
const image = computed(() => props.icon || builtinIcons.get(props.id ?? ''))
const symbol = computed(() => {
  if (props.id === 'panel:selection:add') return FolderPlus
  if (props.id?.startsWith('panel:selection:copy-')) return Copy
  if (props.id === 'system:settings:device-manager') return Monitor
  if (props.id?.startsWith('system:settings:')) return Settings
  if (props.id === 'builtin:save-image') return Download
  if (props.id === 'builtin:preview-image') return PictureInPicture2
  if (props.id === 'builtin:open-url') return Globe
  if (props.kind === 'app') return AppWindow
  if (props.kind === 'plugin') return Blocks
  if (props.kind === 'calculator') return Calculator
  if (props.kind === 'file') return FileSymlink
  if (props.kind === 'directory') return Folder
  return Command
})
</script>

<template>
  <span class="command-icon" :class="[image ? 'has-image' : `kind-${kind || 'builtin'}`, { 'image-save-icon': id === 'builtin:save-image', 'image-preview-icon': id === 'builtin:preview-image' }]" aria-hidden="true">
    <img v-if="image" :src="image" alt="" draggable="false" decoding="async" />
    <component :is="symbol" v-else :size="23" :stroke-width="1.7" />
  </span>
</template>
