<script setup lang="ts" generic="T extends string | number">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Check, ChevronDown } from '@lucide/vue'

const props = defineProps<{
  id: string
  label: string
  modelValue: T
  options: readonly { value: T; label: string }[]
  disabled: boolean
}>()
const emit = defineEmits<{ 'update:modelValue': [value: T] }>()
const trigger = ref<HTMLButtonElement>()
const menu = ref<HTMLElement>()
const open = ref(false)
const positioned = ref(false)
const active = ref(0)
const position = ref({ left: '0px', top: '0px', width: '160px', maxHeight: '240px' })
const selected = computed(() => props.options.findIndex(option => option.value === props.modelValue))
const title = computed(() => props.options[selected.value]?.label ?? '')
const menuId = computed(() => `${props.id}-options`)

function close() { open.value = false }

function revealActive() {
  menu.value?.children[active.value]?.scrollIntoView({ block: 'nearest' })
}

async function show(index = Math.max(0, selected.value)) {
  if (props.disabled || open.value) return
  active.value = index
  positioned.value = false
  open.value = true
  await nextTick()
  if (!trigger.value || !menu.value || !open.value) return
  const bounds = trigger.value.getBoundingClientRect()
  const below = window.innerHeight - bounds.bottom - 14
  const above = bounds.top - 14
  const preferredHeight = menu.value.scrollHeight + menu.value.offsetHeight - menu.value.clientHeight
  const upward = below < preferredHeight && above > below
  const height = Math.min(preferredHeight, upward ? above : below)
  const width = Math.min(bounds.width, window.innerWidth - 16)
  position.value = {
    left: `${Math.max(8, Math.min(bounds.left, window.innerWidth - width - 8))}px`,
    top: `${upward ? bounds.top - height - 6 : bounds.bottom + 6}px`,
    width: `${width}px`,
    maxHeight: `${height}px`,
  }
  positioned.value = true
  await nextTick()
  revealActive()
}

function choose(index: number) {
  if (props.disabled) return
  const option = props.options[index]
  close()
  if (option && option.value !== props.modelValue) emit('update:modelValue', option.value)
}

function keydown(event: KeyboardEvent) {
  if (open.value) event.stopPropagation()
  if (event.isComposing) return
  if (event.key === 'Escape' && open.value) {
    event.preventDefault()
    close()
  } else if (event.key === 'Tab') {
    close()
  } else if (['ArrowDown', 'ArrowUp', 'Home', 'End', 'Enter', ' '].includes(event.key)) {
    event.preventDefault()
    event.stopPropagation()
    if (!open.value) {
      void show(event.key === 'Home' ? 0 : event.key === 'End' ? props.options.length - 1 : undefined)
      return
    }
    if (event.key === 'Enter' || event.key === ' ') {
      if (!event.repeat) choose(active.value)
      return
    }
    if (event.key === 'Home') active.value = 0
    else if (event.key === 'End') active.value = props.options.length - 1
    else active.value = Math.max(0, Math.min(props.options.length - 1, active.value + (event.key === 'ArrowDown' ? 1 : -1)))
    void nextTick(revealActive)
  }
}

function outside(event: PointerEvent) {
  const target = event.target as Node
  if (!trigger.value?.contains(target) && !menu.value?.contains(target)) close()
}

function scroll(event: Event) {
  if (event.target !== menu.value) close()
}

watch(() => props.disabled, disabled => { if (disabled) close() })
onMounted(() => {
  document.addEventListener('pointerdown', outside)
  document.addEventListener('scroll', scroll, true)
  window.addEventListener('resize', close)
  window.addEventListener('blur', close)
})
onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', outside)
  document.removeEventListener('scroll', scroll, true)
  window.removeEventListener('resize', close)
  window.removeEventListener('blur', close)
})
</script>

<template>
  <button :id="id" ref="trigger" type="button" class="setting-select" :class="{ open }"
    role="combobox" aria-haspopup="listbox" :aria-label="label" :aria-expanded="open"
    :aria-controls="open ? menuId : undefined" :aria-activedescendant="open ? `${id}-option-${active}` : undefined"
    :disabled="disabled" @click="open ? close() : show()" @keydown="keydown" @blur="close">
    <span>{{ title }}</span><ChevronDown :size="14" :stroke-width="1.7" aria-hidden="true" />
  </button>
  <Teleport to="body">
    <Transition name="setting-select-menu">
      <ul v-if="open" :id="menuId" ref="menu" class="setting-select-menu" role="listbox" :aria-label="label"
        :style="{ ...position, visibility: positioned ? 'visible' : 'hidden' }" @pointerdown.prevent>
        <li v-for="(option, index) in options" :id="`${id}-option-${index}`" :key="option.value"
          class="setting-select-option" :class="{ active: active === index, selected: modelValue === option.value }"
          role="option" :aria-selected="modelValue === option.value" :data-value="option.value"
          @pointermove="active = index" @click.stop="choose(index)">
          <span>{{ option.label }}</span><Check v-if="modelValue === option.value" :size="14" :stroke-width="1.8" aria-hidden="true" />
        </li>
      </ul>
    </Transition>
  </Teleport>
</template>

<style scoped>
.setting-select { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex: 0 0 160px; height: 36px; padding: 0 11px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface-inset); color: var(--text); text-align: left; transition: background var(--motion-fast), border-color var(--motion-fast); }
.setting-select:hover:not(:disabled) { background: var(--surface-hover); }
.setting-select.open { border-color: var(--accent); background: var(--surface-card); }
.setting-select > svg { color: var(--muted); transition: transform var(--motion-fast); }
.setting-select.open > svg { transform: rotate(180deg); color: var(--accent); }
.setting-select-menu { position: fixed; z-index: 40; margin: 0; padding: 5px; overflow-y: auto; overscroll-behavior: contain; list-style: none; border: 1px solid var(--line); border-radius: 10px; background: var(--surface-raised); color: var(--text); box-shadow: var(--shadow), inset 0 1px 0 var(--highlight); }
.setting-select-option { display: flex; align-items: center; justify-content: space-between; gap: 12px; min-height: 34px; padding: 7px 9px; border-radius: 6px; white-space: nowrap; cursor: pointer; }
.setting-select-option.selected { background: var(--accent-soft); }
.setting-select-option.active { background: var(--surface-selected); }
.setting-select-option > svg { color: var(--accent); }
.setting-select-menu-enter-active, .setting-select-menu-leave-active { transition: opacity 100ms ease, transform 100ms ease; }
.setting-select-menu-enter-from, .setting-select-menu-leave-to { opacity: 0; transform: translateY(-3px); }
.setting-select-menu-leave-active { pointer-events: none; }
@media (prefers-reduced-motion: reduce) { .setting-select, .setting-select > svg, .setting-select-menu-enter-active, .setting-select-menu-leave-active { transition: none; } }
</style>
