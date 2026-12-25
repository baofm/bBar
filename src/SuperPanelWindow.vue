<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { ArrowDown, ArrowUp, ArrowUpRight, Ban, ChevronDown, FileText, Image, Info, LoaderCircle, Monitor, PinOff, Plus, Settings2 } from '@lucide/vue'
import BrandMark from './components/BrandMark.vue'
import CommandIcon from './components/CommandIcon.vue'
import { applyTheme, applyThemeColor } from './appearance'
import type { CommandItem, ExecuteResult } from './types'
import type { PanelAction, PanelPinMove, PanelView } from './superPanelTypes'

const page = ref<PanelView>()
const shell = ref<HTMLElement>()
const menuElement = ref<HTMLElement>()
const error = ref('')
const busy = ref(false)
const pendingId = ref('')
const selected = ref(0)
const windowOpen = ref(false)
const windowToggle = ref<HTMLButtonElement>()
let normalSelection = 0
const menu = ref<{ id: string; index: number; x: number; y: number; placed: boolean }>()
const menuSelected = ref(0)
const systemTheme = window.matchMedia('(prefers-color-scheme: dark)')
const unlisteners: UnlistenFn[] = []
let observer: ResizeObserver | undefined
let request = 0
let disposed = false
let lastHeight = 0
let lastHeightRevision: number | undefined

const hasContext = computed(() => !!page.value && page.value.context.kind !== 'none')
const heading = computed(() => {
  const context = page.value?.context
  if (context?.kind === 'text') return `选中的文本 ${Array.from(context.text).length}`
  if (context?.kind === 'files') return '选中的文件'
  if (context?.kind === 'image') return '选中的图片'
  return '超级面板'
})
const contextPreview = computed(() => {
  const context = page.value?.context
  return context?.preview || (context?.kind === 'text' ? context.text.replace(/\s+/g, ' ').trim() : context?.label || '')
})
const entries = computed<(CommandItem | null)[]>(() => {
  if (!page.value) return []
  if (windowOpen.value) return page.value.windowMatches
  return hasContext.value ? page.value.matches : [...page.value.pinned, null, ...page.value.matches]
})
const menuItems = computed(() => {
  const index = page.value?.pinned.findIndex(item => item.id === menu.value?.id) ?? -1
  return [
    { action: 'unpin' as const, label: '取消固定', icon: PinOff, disabled: index < 0 },
    { action: 'up' as const, label: '向前移动', icon: ArrowUp, disabled: index <= 0 },
    { action: 'down' as const, label: '向后移动', icon: ArrowDown, disabled: index < 0 || index >= (page.value?.pinned.length ?? 0) - 1 },
  ]
})

function errorText(reason: unknown) { return reason instanceof Error ? reason.message : String(reason) }
function theme() {
  if (page.value) {
    applyTheme(page.value.theme)
    applyThemeColor(page.value.themeColor)
  }
}

async function startDrag(event: MouseEvent) {
  if (event.button !== 0 || (event.target as Element).closest('button')) return
  event.preventDefault()
  menu.value = undefined
  try { await getCurrentWindow().startDragging() }
  catch (reason) { error.value = errorText(reason) }
}

function reportHeight() {
  if (disposed || !shell.value || !page.value) return
  const height = Math.max(256, Math.min(560, Math.ceil(shell.value.getBoundingClientRect().height)))
  const revision = page.value.revision
  if (height === lastHeight && revision === lastHeightRevision) return
  lastHeight = height
  lastHeightRevision = revision
  void invoke('super_panel_ready', { height, revision }).catch(reason => { if (!disposed) error.value = errorText(reason) })
}

async function refresh() {
  const current = ++request
  try {
    const state = await invoke<PanelView>('get_super_panel')
    if (disposed || current !== request) return
    const changed = page.value?.revision !== state.revision
    page.value = state
    theme()
    if (changed) {
      windowOpen.value = false
      selected.value = 0
      menu.value = undefined
      error.value = ''
    } else {
      if (!state.windowMatches.length) windowOpen.value = false
      selected.value = Math.min(selected.value, Math.max(0, entries.value.length - 1))
    }
    await nextTick()
    if (changed) shell.value?.focus({ preventScroll: true })
    reportHeight()
  } catch (reason) {
    if (!disposed && current === request) {
      error.value = errorText(reason)
      await nextTick()
      reportHeight()
    }
  }
}

async function act(action: PanelAction) {
  if (busy.value && action !== 'close') return
  menu.value = undefined
  if (action !== 'close') busy.value = true
  error.value = ''
  try { await invoke('super_panel_action', { action }) }
  catch (reason) { if (!disposed) error.value = errorText(reason) }
  finally { if (!disposed) busy.value = false }
}

async function execute(command: CommandItem) {
  if (busy.value || !page.value) return
  busy.value = true
  pendingId.value = command.id
  error.value = ''
  try { await invoke<ExecuteResult>('execute_super_panel_item', { revision: page.value.revision, id: command.id }) }
  catch (reason) { if (!disposed) error.value = errorText(reason) }
  finally { if (!disposed) { busy.value = false; pendingId.value = '' } }
}

function focusEntry(index: number) {
  selected.value = Math.max(0, Math.min(entries.value.length - 1, index))
  const button = shell.value?.querySelector<HTMLButtonElement>(`${windowOpen.value ? '.panel-window-sheet' : '.panel-content'} [data-panel-index="${selected.value}"]`)
  button?.focus({ preventScroll: true })
  button?.scrollIntoView({ block: 'nearest' })
}

function closeMenu(restore = true) {
  const index = menu.value?.index
  menu.value = undefined
  if (restore && index !== undefined) focusEntry(index)
}

async function toggleWindowMatches() {
  if (busy.value) return
  menu.value = undefined
  if (windowOpen.value) {
    windowOpen.value = false
    selected.value = normalSelection
    await nextTick()
    windowToggle.value?.focus({ preventScroll: true })
  } else if (page.value?.windowMatches.length) {
    normalSelection = selected.value
    selected.value = 0
    windowOpen.value = true
    await nextTick()
    focusEntry(0)
  }
  reportHeight()
}

function focusMenu(index: number) {
  menuSelected.value = index
  menuElement.value?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')[index]?.focus({ preventScroll: true })
}

async function openMenu(command: CommandItem, index: number, x: number, y: number) {
  if (busy.value) return
  selected.value = index
  menu.value = { id: command.id, index, x, y, placed: false }
  menuSelected.value = 0
  await nextTick()
  const bounds = menuElement.value?.getBoundingClientRect()
  if (!bounds || !menu.value) return
  menu.value.x = Math.max(6, Math.min(x, window.innerWidth - bounds.width - 6))
  menu.value.y = Math.max(6, Math.min(y, window.innerHeight - bounds.height - 6))
  menu.value.placed = true
  focusMenu(0)
}

async function pinAction(action: 'unpin' | PanelPinMove) {
  if (busy.value || !menu.value) return
  const { id, index } = menu.value
  busy.value = true
  error.value = ''
  try {
    await invoke('set_super_panel_pin', { id, pinned: action !== 'unpin', ...(action !== 'unpin' ? { move: action } : {}) })
    closeMenu(false)
    await refresh()
    busy.value = false
    await nextTick()
    focusEntry(action === 'up' ? index - 1 : action === 'down' ? index + 1 : index)
  } catch (reason) { if (!disposed) error.value = errorText(reason) }
  finally { if (!disposed) busy.value = false }
}

function handleMenuKey(event: KeyboardEvent) {
  event.stopPropagation()
  if (['Escape', 'Tab'].includes(event.key)) {
    event.preventDefault()
    closeMenu()
    return
  }
  if (busy.value) return
  const enabled = menuItems.value.flatMap((item, index) => item.disabled ? [] : [index])
  const current = enabled.indexOf(menuSelected.value)
  if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
    event.preventDefault()
    const index = event.key === 'Home' ? enabled[0] : event.key === 'End' ? enabled.at(-1)
      : enabled[(current + (event.key === 'ArrowDown' ? 1 : -1) + enabled.length) % enabled.length]
    if (index !== undefined) focusMenu(index)
  } else if (['Enter', ' '].includes(event.key)) {
    event.preventDefault()
    const item = menuItems.value[menuSelected.value]
    if (!event.repeat && !item.disabled) void pinAction(item.action)
  }
}

function handleKey(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return
  if (menu.value) { handleMenuKey(event); return }
  if (event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    if (windowOpen.value) void toggleWindowMatches()
    else void act('close')
    return
  }
  if (windowOpen.value && event.key === 'Tab') {
    event.preventDefault()
    const buttons = [...(shell.value?.querySelectorAll<HTMLButtonElement>('.panel-window-sheet button:not(:disabled)') ?? [])]
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement)
    buttons[(index + (event.shiftKey ? -1 : 1) + buttons.length) % buttons.length]?.focus()
    return
  }
  if (busy.value || event.altKey || event.ctrlKey || event.metaKey || !entries.value.length) return
  if (event.target instanceof Element && event.target.closest('.panel-chrome-action')) return
  const pinCount = page.value?.pinned.length ?? 0
  if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
    const command = page.value?.pinned[selected.value]
    const button = shell.value?.querySelector<HTMLElement>(`[data-panel-index="${selected.value}"]`)
    if (!windowOpen.value && !hasContext.value && command && button) {
      event.preventDefault()
      const bounds = button.getBoundingClientRect()
      void openMenu(command, selected.value, bounds.left + 8, bounds.bottom - 8)
    }
    return
  }
  if (['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) {
    event.preventDefault()
    const inGrid = !windowOpen.value && !hasContext.value && selected.value <= pinCount
    const step = inGrid && ['ArrowDown', 'ArrowUp'].includes(event.key) ? 3 : 1
    let index = selected.value + (['ArrowUp', 'ArrowLeft'].includes(event.key) ? -step : step)
    if (event.key === 'Home') index = 0
    else if (event.key === 'End') index = entries.value.length - 1
    else if (inGrid && event.key === 'ArrowDown' && index > pinCount) index = pinCount + (page.value?.matches.length ? 1 : 0)
    focusEntry(index)
  } else if (['Enter', ' '].includes(event.key)) {
    event.preventDefault()
    if (event.repeat) return
    const entry = entries.value[selected.value]
    if (entry) void execute(entry)
    else void act('manage')
  }
}

onMounted(async () => {
  systemTheme.addEventListener('change', theme)
  observer = new ResizeObserver(reportHeight)
  if (shell.value) observer.observe(shell.value)
  try {
    const listeners = await Promise.all([
      listen('super-panel-changed', () => { void refresh() }),
      listen<string>('theme-color-changed', event => applyThemeColor(event.payload)),
    ])
    if (disposed) { listeners.forEach(unlisten => unlisten()); return }
    unlisteners.push(...listeners)
  } catch (reason) { error.value = errorText(reason) }
  if (!disposed) await refresh()
})

onBeforeUnmount(() => {
  disposed = true
  request += 1
  observer?.disconnect()
  systemTheme.removeEventListener('change', theme)
  unlisteners.forEach(unlisten => unlisten())
})
</script>

<template>
  <section ref="shell" class="app-shell super-panel-window" :style="windowOpen ? { minHeight: `${Math.max(256, Math.min(520, 150 + (page?.windowMatches.length ?? 0) * 38))}px` } : undefined" aria-label="超级面板" tabindex="-1" @keydown="handleKey" @contextmenu.prevent>
    <header class="panel-header" :inert="windowOpen || undefined" @mousedown="startDrag">
      <BrandMark />
      <h1>{{ heading }}</h1>
      <button class="icon-button panel-chrome-action" aria-label="打开主搜索" title="打开主搜索" :disabled="busy" @click="act('search')"><ArrowUpRight :size="17" /></button>
    </header>

    <div v-if="hasContext" class="panel-context" :title="contextPreview">
      <img v-if="page?.context.thumbnail" :src="page.context.thumbnail" alt="选中图片的预览" />
      <Image v-else-if="page?.context.kind === 'image'" :size="14" />
      <FileText v-else-if="page?.context.kind === 'files'" :size="14" />
      <span>{{ contextPreview || '已读取选中内容' }}</span>
    </div>

    <main class="panel-content" :inert="windowOpen || undefined">
      <p v-if="error || page?.notice" class="panel-notice" :class="{ failure: error }" role="status"><Info :size="13" /><span>{{ error || page?.notice }}</span></p>
      <div v-if="!page && !error" class="panel-loading"><LoaderCircle class="spin" :size="20" /><span>正在准备…</span></div>
      <template v-if="page">
        <div v-if="!hasContext" class="panel-grid" aria-label="固定功能">
          <button v-for="(command, index) in page.pinned" :key="command.id" class="panel-pin" :class="{ selected: selected === index }" :data-panel-index="index" :tabindex="selected === index ? 0 : -1" :title="command.title" :disabled="busy" @mouseenter="selected = index" @focus="selected = index" @click="execute(command)" @contextmenu.prevent.stop="openMenu(command, index, $event.clientX, $event.clientY)">
            <CommandIcon :id="command.id" :kind="command.kind" :icon="command.icon" />
            <span>{{ command.title }}</span>
            <LoaderCircle v-if="pendingId === command.id" class="panel-pending spin" :size="12" />
          </button>
          <button class="panel-pin panel-add" :class="{ selected: selected === page.pinned.length }" :data-panel-index="page.pinned.length" :tabindex="selected === page.pinned.length ? 0 : -1" :disabled="busy" aria-label="添加固定功能" @mouseenter="selected = page.pinned.length" @focus="selected = page.pinned.length" @click="act('manage')"><span class="panel-add-symbol"><Plus :size="24" :stroke-width="1.4" /></span><span>添加功能</span></button>
        </div>

        <div v-if="page.matches.length" class="panel-matches" :class="{ 'with-pins': !hasContext }" aria-label="匹配功能">
          <p v-if="!hasContext" class="panel-section-label">当前应用可用</p>
          <button v-for="(command, index) in page.matches" :key="command.id" class="panel-match" :class="{ selected: selected === (hasContext ? index : page.pinned.length + 1 + index) }" :data-panel-index="hasContext ? index : page.pinned.length + 1 + index" :tabindex="selected === (hasContext ? index : page.pinned.length + 1 + index) ? 0 : -1" :title="command.subtitle || command.title" :disabled="busy" @mouseenter="selected = hasContext ? index : page.pinned.length + 1 + index" @focus="selected = hasContext ? index : page.pinned.length + 1 + index" @click="execute(command)">
            <CommandIcon :id="command.id" :kind="command.kind" :icon="command.icon" />
            <span>{{ command.title }}</span>
            <LoaderCircle v-if="pendingId === command.id" class="spin" :size="13" />
          </button>
        </div>
        <div v-else-if="hasContext" class="panel-empty"><span>没有匹配的功能</span><p>安装支持此内容的插件后，即可在这里使用。</p></div>
      </template>
    </main>

    <footer class="panel-footer">
      <button v-if="page?.windowMatches.length" ref="windowToggle" class="panel-footer-action panel-chrome-action panel-window-toggle" :class="{ active: windowOpen }" :disabled="busy" :aria-expanded="windowOpen" aria-controls="panel-window-matches" aria-label="显示窗口匹配功能" :title="windowOpen ? '收起窗口匹配功能' : '显示窗口匹配功能'" @click="toggleWindowMatches"><Monitor :size="15" /></button>
      <button class="panel-footer-action panel-chrome-action" :inert="windowOpen || undefined" :disabled="busy" title="超级面板设置" @click="act('settings')"><Settings2 :size="13" /><span>设置</span></button>
      <button v-if="page?.mouseGestures" class="panel-footer-action panel-chrome-action" :inert="windowOpen || undefined" :disabled="busy || !page.context.sourceApp" :title="page?.context.sourceApp ? `在 ${page.context.sourceApp} 中屏蔽鼠标唤起` : '当前没有来源应用'" @click="act('block')"><Ban :size="13" /><span>屏蔽此应用</span></button>
    </footer>

    <div v-if="windowOpen && page" class="panel-window-layer" @click.self="toggleWindowMatches">
      <section id="panel-window-matches" class="panel-window-sheet" role="dialog" aria-modal="true" aria-labelledby="panel-window-title">
        <header class="panel-window-heading">
          <CommandIcon kind="app" :icon="page.window?.icon" />
          <span id="panel-window-title" :title="page.window?.directory || page.window?.title">{{ page.window?.title || '来源窗口' }}</span>
          <button class="panel-footer-action panel-chrome-action" aria-label="返回普通面板" title="返回普通面板" @click="toggleWindowMatches"><ChevronDown :size="16" /></button>
        </header>
        <div class="panel-window-list">
          <button v-for="(command, index) in page.windowMatches" :key="command.id" class="panel-match" :class="{ selected: selected === index }" :data-panel-index="index" :tabindex="selected === index ? 0 : -1" :title="command.subtitle || command.title" :disabled="busy" @focus="selected = index" @click="execute(command)">
            <CommandIcon :id="command.id" :kind="command.kind" :icon="command.icon" />
            <span>{{ command.title }}</span>
            <LoaderCircle v-if="pendingId === command.id" class="spin" :size="13" />
          </button>
        </div>
      </section>
    </div>

    <div v-if="menu" class="panel-menu-layer" @pointerdown.self.prevent @click.self="closeMenu()" @contextmenu.prevent.stop="closeMenu()">
      <div ref="menuElement" class="panel-menu" role="menu" aria-label="固定功能操作" :aria-busy="busy" :style="{ left: `${menu.x}px`, top: `${menu.y}px`, visibility: menu.placed ? 'visible' : 'hidden' }" @contextmenu.prevent.stop>
        <button v-for="(item, index) in menuItems" :key="item.action" role="menuitem" :disabled="item.disabled || busy" :tabindex="menuSelected === index ? 0 : -1" :class="{ active: menuSelected === index }" @mouseenter="!item.disabled && focusMenu(index)" @focus="menuSelected = index" @click="pinAction(item.action)"><component :is="item.icon" :size="14" /><span>{{ item.label }}</span></button>
      </div>
    </div>
  </section>
</template>

<style scoped>
.super-panel-window { position: relative; display: flex; flex-direction: column; width: 100%; height: auto; min-height: 256px; max-height: 560px; overflow: hidden; outline: none; --disabled-opacity: 1; }
.panel-header { display: flex; flex-shrink: 0; align-items: center; gap: 9px; height: 44px; padding: 0 10px 0 13px; background: var(--surface-bar); border-bottom: 1px solid var(--line-soft); box-shadow: inset 0 1px 0 var(--highlight); }
.panel-header :deep(.brand-mark) { width: 23px; height: 23px; }
.panel-header h1 { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); font-size: 12px; font-weight: 500; }
.panel-header > button { width: 25px; height: 25px; border-radius: 50%; }
.panel-context { display: flex; flex-shrink: 0; align-items: center; gap: 7px; min-height: 27px; padding: 5px 13px; border-bottom: 1px solid var(--line-soft); background: var(--surface-inset); color: var(--subtle); font-size: 11px; line-height: 17px; }
.panel-context > span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.panel-context img { width: 22px; height: 22px; border-radius: 3px; object-fit: contain; flex-shrink: 0; }
.panel-content { flex: 1; min-height: 0; overflow: auto; overscroll-behavior: contain; scrollbar-gutter: stable; padding: 7px 5px 7px 11px; }
.panel-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 3px; }
.panel-pin { position: relative; display: flex; flex-direction: column; align-items: center; gap: 7px; min-width: 0; height: 76px; padding: 9px 4px 3px; border-radius: 8px; }
.panel-pin.selected { background: var(--surface-selected); box-shadow: inset 0 0 0 1px var(--selection-line); }
.panel-match.selected { background: var(--surface-selected); box-shadow: inset 2.5px 0 0 var(--accent), inset 0 0 0 1px var(--selection-line); }
.panel-pin > span:last-of-type { display: -webkit-box; max-width: 100%; overflow: hidden; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow-wrap: anywhere; font-size: 10px; line-height: 14px; }
.panel-pin :deep(.command-icon) { width: 29px; height: 29px; border-radius: 7px; }
.panel-pin :deep(.command-icon svg) { width: 21px; height: 21px; }
.panel-add { color: var(--subtle); }
.panel-add-symbol { display: grid; place-items: center; width: 29px; height: 29px; }
.panel-pending { position: absolute; top: 6px; right: 6px; color: var(--accent); }
.panel-matches { display: grid; gap: 2px; }
.panel-matches.with-pins { margin-top: 7px; padding-top: 7px; border-top: 1px solid var(--line-soft); }
.panel-section-label { padding: 2px 5px 5px; color: var(--subtle); font-size: 10px; }
.panel-match { display: flex; align-items: center; gap: 9px; width: 100%; min-width: 0; min-height: 36px; padding: 6px 7px; border-radius: 6px; text-align: left; }
.panel-match :deep(.command-icon) { width: 24px; height: 24px; border-radius: 5px; }
.panel-match :deep(.command-icon svg) { width: 18px; height: 18px; }
.panel-match > span:last-of-type { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; line-height: 18px; }
.panel-match > svg { color: var(--accent); }
.panel-footer { display: flex; flex-shrink: 0; align-items: center; justify-content: space-between; gap: 8px; min-height: 31px; padding: 3px 9px; border-top: 1px solid var(--line-soft); }
.panel-footer-action { display: inline-flex; align-items: center; gap: 5px; height: 24px; padding: 0 4px; border-radius: 5px; color: var(--subtle); font-size: 10px; }
.panel-footer-action:hover:not(:disabled) { background: var(--surface-hover); color: var(--text); }
.panel-footer-action:disabled { color: color-mix(in srgb, var(--subtle) 55%, transparent); }
.panel-notice { display: flex; align-items: flex-start; gap: 6px; padding: 6px 5px 8px; color: var(--muted); font-size: 10px; line-height: 16px; overflow-wrap: anywhere; }
.panel-notice > svg { flex-shrink: 0; margin-top: 1px; }
.panel-notice.failure { color: var(--danger); }
.panel-loading, .panel-empty { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 9px; min-height: 88px; padding: 13px 11px; color: var(--subtle); font-size: 11px; text-align: center; }
.panel-empty p { color: var(--subtle); font-size: 10px; line-height: 17px; }
.panel-menu-layer { position: fixed; z-index: 50; inset: 0; }
.panel-menu { position: fixed; min-width: 148px; max-width: calc(100vw - 12px); max-height: calc(100vh - 12px); overflow: auto; padding: 4px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface-raised); box-shadow: var(--shadow); }
.panel-menu > button { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 30px; padding: 6px 8px; border-radius: 5px; font-size: 11px; text-align: left; }
.panel-menu > button.active:not(:disabled) { background: var(--surface-selected); }
.panel-menu > button:disabled { color: var(--subtle); }
.panel-menu > button:focus-visible { outline-offset: -2px; }
.panel-window-toggle { justify-content: center; width: 26px; }
.panel-window-toggle.active { color: var(--accent); background: var(--surface-selected); }
.panel-window-layer { position: absolute; z-index: 20; inset: 44px 0 31px; display: flex; align-items: flex-end; padding-top: 24px; background: color-mix(in srgb, var(--surface) 55%, transparent); }
.panel-window-sheet { display: flex; flex-direction: column; width: 100%; max-height: 100%; min-height: 0; padding: 4px 7px 8px; background: var(--surface-raised); border-top: 1px solid var(--line); box-shadow: 0 -6px 18px #00000012; animation: window-matches-in 120ms ease-out; }
.panel-window-heading { display: flex; flex-shrink: 0; align-items: center; gap: 8px; min-height: 37px; padding: 2px 4px 6px; }
.panel-window-heading :deep(.command-icon) { width: 22px; height: 22px; }
.panel-window-heading > #panel-window-title { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; }
.panel-window-list { overflow: auto; min-height: 0; overscroll-behavior: contain; }
.panel-window-list .panel-match:hover:not(:disabled, .selected) { background: var(--surface-hover); }
@keyframes window-matches-in { from { opacity: 0; transform: translateY(5px); } to { opacity: 1; transform: translateY(0); } }
@media (prefers-reduced-motion: reduce) { .panel-window-sheet { animation: none; } }
</style>
