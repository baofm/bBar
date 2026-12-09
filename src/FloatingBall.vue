<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { Files } from '@lucide/vue'
import BrandMark from './components/BrandMark.vue'
import { applyTheme, applyThemeColor, initializeAppearance } from './appearance'

const hoveringFiles = ref(false)
const holding = ref(false)
const busy = ref(false)
const errorText = ref('')
const systemTheme = window.matchMedia('(prefers-color-scheme: dark)')
const holdDurationMs = 600
let theme = 'dark'
let doubleClickMs = 500
let press: { x: number; y: number; id: number; target: HTMLElement; startedAt: number; doubleClick: boolean } | undefined
let lastClick: { x: number; y: number; startedAt: number } | undefined
let holdTimer: ReturnType<typeof setTimeout> | undefined
let actionQueue = Promise.resolve()
const unlisteners: UnlistenFn[] = []

function resetPress() {
  clearTimeout(holdTimer)
  holdTimer = undefined
  holding.value = false
  if (press?.target.hasPointerCapture(press.id)) press.target.releasePointerCapture(press.id)
  press = undefined
}

function reset() {
  resetPress()
  lastClick = undefined
}

function action(action: 'show' | 'reset' | 'screenshot' | 'menu') {
  if (busy.value) return
  const blocking = action === 'screenshot' || action === 'menu'
  if (blocking) { reset(); busy.value = true }
  errorText.value = ''
  // Keep the second click even if the first click's native window operation is still running.
  actionQueue = actionQueue.then(async () => {
    try { await invoke('floating_ball_action', { action }) }
    catch (error) { errorText.value = String(error) }
    finally { if (blocking) busy.value = false }
  })
  return actionQueue
}

function down(event: PointerEvent) {
  if (event.button !== 0 || !event.isPrimary || busy.value || hoveringFiles.value) return
  event.preventDefault()
  const doubleClick = !!lastClick && event.timeStamp - lastClick.startedAt <= doubleClickMs
    && Math.hypot(event.screenX - lastClick.x, event.screenY - lastClick.y) < 6
  reset()
  const target = event.currentTarget as HTMLElement
  target.setPointerCapture(event.pointerId)
  press = { x: event.screenX, y: event.screenY, id: event.pointerId, target, startedAt: event.timeStamp, doubleClick }
  holding.value = true
  holdTimer = setTimeout(captureFromHold, holdDurationMs)
}

function captureFromHold() {
  void action('screenshot')
}

function move(event: PointerEvent) {
  if (event.pointerId !== press?.id || Math.hypot(event.screenX - press.x, event.screenY - press.y) < 6) return
  if (event.timeStamp - press.startedAt >= holdDurationMs) {
    captureFromHold()
    return
  }
  reset()
  void getCurrentWindow().startDragging().catch(error => { errorText.value = String(error) })
}

function up(event: PointerEvent) {
  if (event.button !== 0 || event.pointerId !== press?.id) return
  const current = press
  const duration = event.timeStamp - current.startedAt
  resetPress()
  if (duration >= holdDurationMs) { void action('screenshot'); return }
  if (current.doubleClick) { void action('reset'); return }
  lastClick = { x: current.x, y: current.y, startedAt: current.startedAt }
  void action('show')
}

function cancelPress(event: PointerEvent) {
  if (event.pointerId === press?.id) reset()
}

function context(event: MouseEvent) {
  event.preventDefault()
  void action('menu')
}

function themeChanged() { applyTheme(theme) }

onMounted(async () => {
  document.documentElement.classList.add('floating-ball-host')
  unlisteners.push(
    await listen<boolean>('floating-ball-drop', event => { hoveringFiles.value = event.payload; reset() }),
    await listen<string>('floating-ball-theme', event => { theme = event.payload; themeChanged() }),
    await listen<string>('theme-color-changed', event => applyThemeColor(event.payload)),
    await listen('floating-ball-reset', () => { reset(); hoveringFiles.value = false }),
  )
  const appearance = await invoke<{ theme: string }>('get_window_appearance')
  theme = appearance.theme
  await initializeAppearance()
  systemTheme.addEventListener('change', themeChanged)
  await nextTick()
  doubleClickMs = await invoke<number>('floating_ball_ready')
})

onBeforeUnmount(() => {
  reset()
  for (const unlisten of unlisteners) unlisten()
  systemTheme.removeEventListener('change', themeChanged)
  document.documentElement.classList.remove('floating-ball-host')
})
</script>

<template>
  <div class="floating-ball-shell">
    <button class="floating-ball" :class="{ 'drop-hover': hoveringFiles }"
      :title="errorText || '单击显示或隐藏 bBar · 双击清空并返回搜索 · 拖动移动 · 长按截图 · 右键菜单'"
      aria-label="bBar 悬浮球，单击显示或隐藏主面板，双击清空并返回搜索，右键显示菜单，长按截图，拖入文件进行处理" :aria-busy="busy"
      @pointerdown="down" @pointermove="move" @pointerup="up" @pointercancel="cancelPress" @lostpointercapture="cancelPress" @contextmenu="context"
      @keydown.enter.prevent="reset(); action('show')" @keydown.space.prevent="reset(); action('show')">
      <svg v-if="holding" class="hold-progress" viewBox="0 0 52 52" aria-hidden="true"><circle cx="26" cy="26" r="24" :style="{ animationDuration: `${holdDurationMs}ms` }" /></svg>
      <Files v-if="hoveringFiles" :size="25" :stroke-width="1.7" />
      <BrandMark v-else />
    </button>
  </div>
</template>

<style scoped>
:global(html.floating-ball-host), :global(html.floating-ball-host body), :global(html.floating-ball-host #app) { background: transparent !important; overflow: hidden; }
.floating-ball-shell { width: 100%; height: 100%; display: grid; place-items: center; padding: 2px; }
.floating-ball { position: relative; width: 52px; height: 52px; display: grid; place-items: center; padding: 0; border: 3px solid color-mix(in srgb, var(--accent) 60%, transparent); border-radius: 50%; color: #eff6ff; background: var(--surface); background-clip: padding-box; cursor: default; touch-action: none; transition: border-color 120ms ease; }
.floating-ball.drop-hover { border-color: var(--accent); }
.floating-ball :deep(.brand-mark) { width: 44px; height: 44px; pointer-events: none; }
.hold-progress { position: absolute; inset: -3px; width: 52px; height: 52px; transform: rotate(-90deg); pointer-events: none; }
.hold-progress circle { fill: none; stroke: var(--accent); stroke-width: 3; stroke-dasharray: 150.8; stroke-dashoffset: 150.8; animation: hold-fill linear forwards; }
@keyframes hold-fill { to { stroke-dashoffset: 0; } }
@media (prefers-reduced-motion: reduce) { .floating-ball { transition: none; } }
</style>
