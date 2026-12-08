<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { FolderOpen, Pin, PinOff, Shield, Trash2 } from '@lucide/vue'
import type { CommandMenuClose, CommandMenuItem } from '../types'

const props = defineProps<{
  title: string
  items: CommandMenuItem[]
  x: number
  y: number
  busy: boolean
}>()
const emit = defineEmits<{
  close: [mode: CommandMenuClose]
  execute: [item: CommandMenuItem]
}>()
const menu = ref<HTMLElement>()
const selected = ref(0)
const position = ref({ left: 0, top: 0 })
const positioned = ref(false)
const symbols = { 'remove-recent': Trash2, pin: Pin, unpin: PinOff, 'panel-pin': Pin, 'panel-unpin': PinOff, reveal: FolderOpen, 'run-as-admin': Shield }

function focusItem(index: number) {
  if (props.busy) return
  selected.value = index
  const item = menu.value?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')[index]
  item?.focus({ preventScroll: true })
  item?.scrollIntoView({ block: 'nearest' })
}

async function placeMenu() {
  await nextTick()
  if (!menu.value) return
  const bounds = menu.value.getBoundingClientRect()
  position.value = {
    left: Math.max(6, Math.min(props.x, window.innerWidth - bounds.width - 6)),
    top: Math.max(6, Math.min(props.y, window.innerHeight - bounds.height - 6)),
  }
  positioned.value = true
  focusItem(0)
}

function handleKeys(event: KeyboardEvent) {
  event.preventDefault()
  event.stopPropagation()
  if (event.isComposing || event.keyCode === 229) return
  if (event.key === 'Escape') emit('close', 'restore')
  else if (event.key === 'Tab') emit('close', event.shiftKey ? 'tab-backward' : 'tab-forward')
  else if (!props.busy && props.items.length) {
    if (event.key === 'ArrowDown') focusItem((selected.value + 1) % props.items.length)
    else if (event.key === 'ArrowUp') focusItem((selected.value + props.items.length - 1) % props.items.length)
    else if (event.key === 'Home') focusItem(0)
    else if (event.key === 'End') focusItem(props.items.length - 1)
    else if ((event.key === 'Enter' || event.key === ' ') && !event.repeat) emit('execute', props.items[selected.value])
  }
}

watch(() => props.items, placeMenu, { flush: 'post' })
onMounted(() => {
  window.addEventListener('keydown', handleKeys, true)
  placeMenu()
})
onBeforeUnmount(() => window.removeEventListener('keydown', handleKeys, true))
</script>

<template>
  <Teleport to="body">
    <div class="command-menu-layer" @pointerdown.self.prevent @click.self.stop="emit('close', 'restore')" @contextmenu.prevent.stop="emit('close', 'restore')">
      <div
        v-if="items.length"
        ref="menu"
        class="command-context-menu"
        role="menu"
        :aria-label="`${title} 的操作`"
        :aria-busy="busy"
        :style="{ left: `${position.left}px`, top: `${position.top}px`, visibility: positioned ? 'visible' : 'hidden' }"
        @pointerdown.stop
        @click.stop
        @contextmenu.prevent.stop
      >
        <button
          v-for="(item, index) in items"
          :key="item.action"
          class="command-menu-item"
          :class="{ active: selected === index }"
          role="menuitem"
          :data-action="item.action"
          :tabindex="selected === index ? 0 : -1"
          :aria-disabled="busy"
          @mouseenter="focusItem(index)"
          @focus="selected = index"
          @click="!busy && emit('execute', item)"
        ><component :is="symbols[item.action]" :size="16" :stroke-width="1.6" /><span>{{ item.label }}</span></button>
      </div>
    </div>
  </Teleport>
</template>
