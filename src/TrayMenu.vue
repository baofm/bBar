<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { getVersion } from '@tauri-apps/api/app'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { initializeAppearance } from './appearance'

const ballMenu = getCurrentWebview().label === 'floating-ball-menu'
const items = ballMenu ? [
  { action: 'settings', label: '设置' },
  { action: 'restart', label: '重启' },
  { action: 'hide', label: '隐藏' },
] as const : [
  { action: 'updates', label: '检查更新' },
  { action: 'settings', label: '设置' },
  { action: 'show', label: '显示' },
  { action: 'restart', label: '重启' },
  { action: 'quit', label: '退出' },
] as const
type Action = typeof items[number]['action'] | 'dismiss'
const menu = ref<HTMLElement>()
const selected = ref(-1)
const busy = ref(false)
const version = ref('')
let unlisten: UnlistenFn | undefined

async function prepare() {
  selected.value = -1
  busy.value = false
  await initializeAppearance()
  if (!ballMenu && !version.value) version.value = await getVersion()
  await nextTick()
  await invoke('tray_menu_ready')
  menu.value?.focus({ preventScroll: true })
}

async function act(action: Action) {
  if (busy.value) return
  busy.value = true
  try { await invoke('tray_menu_action', { action }) }
  catch (error) { console.error('菜单操作失败', error) }
  finally { busy.value = false }
}

function onKey(event: KeyboardEvent) {
  if (event.key === 'Escape' || event.key === 'Tab') {
    event.preventDefault()
    void act('dismiss')
  } else if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
    event.preventDefault()
    if (event.key === 'Home') selected.value = 0
    else if (event.key === 'End') selected.value = items.length - 1
    else if (selected.value < 0) selected.value = event.key === 'ArrowDown' ? 0 : items.length - 1
    else selected.value = (selected.value + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length
  } else if ((event.key === 'Enter' || event.key === ' ') && selected.value >= 0) {
    event.preventDefault()
    void act(items[selected.value]!.action)
  }
}

onMounted(async () => {
  unlisten = await listen('tray-menu-opening', () => { void prepare() })
  await prepare()
})
onBeforeUnmount(() => unlisten?.())
</script>

<template>
  <nav ref="menu" class="tray-menu" :class="{ 'ball-menu': ballMenu }" role="menu" :aria-label="ballMenu ? 'bBar 悬浮球菜单' : 'bBar 托盘菜单'" :aria-activedescendant="selected >= 0 ? `tray-${items[selected]!.action}` : undefined" tabindex="-1" @keydown="onKey" @contextmenu.prevent @mouseleave="selected = -1">
    <div v-if="!ballMenu" class="menu-version" role="menuitem" aria-disabled="true" @pointerenter="selected = -1" @mousedown.prevent>版本(V{{ version }})</div>
    <template v-for="(item, index) in items" :key="item.action">
      <div v-if="item.action === 'hide' || !ballMenu && (item.action === 'settings' || item.action === 'restart')" class="menu-divider" role="separator" />
      <button :id="`tray-${item.action}`" type="button" role="menuitem" tabindex="-1" :class="{ selected: selected === index }" :disabled="busy" @pointerenter="selected = index" @mousedown.prevent @click="act(item.action)">{{ item.label }}</button>
    </template>
  </nav>
</template>

<style scoped>
.tray-menu { width: 100%; height: 100%; padding: 8px 0; overflow: hidden; border-radius: 10px; background: var(--surface-raised); box-shadow: inset 0 0 0 1px var(--line); outline: none; }
.tray-menu:not(.ball-menu) { box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--line) 55%, transparent); }
.tray-menu button, .menu-version { display: flex; align-items: center; justify-content: flex-start; width: calc(100% - 10px); height: 28px; margin: 0 5px; padding: 0 15px; border-radius: 6px; text-align: left; font-size: 13px; line-height: 20px; outline: none; }
.menu-version { color: var(--subtle); cursor: default; white-space: nowrap; }
.tray-menu button.selected { background: var(--surface-selected); color: var(--text); box-shadow: inset 0 0 0 1px var(--selection-line); }
.tray-menu button:disabled { opacity: 1; }
.ball-menu { padding: 12px 0; }
.ball-menu button { justify-content: center; height: 28px; padding: 0; }
.menu-divider { height: 1px; margin: 8px 10px; background: var(--line); }
.ball-menu .menu-divider { margin-bottom: 9px; }
:global(:root[data-material='acrylic'] .tray-menu) { background: var(--material-tint); }
:global(:root[data-material='vibrancy'] .tray-menu) { background: var(--material-tint); }
</style>
