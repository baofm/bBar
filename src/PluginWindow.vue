<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { Copy, Info, LoaderCircle, Minus, Pin, RotateCw, Square, X } from '@lucide/vue'
import CommandIcon from './components/CommandIcon.vue'
import PluginRuntimePanel from './components/PluginRuntimePanel.vue'
import type { PluginRuntimeState, PluginSession, SessionView } from './types'
import { isSubInputKey, subInputKey } from './subInputKeys'
import { applyTheme, applyThemeColor } from './appearance'

const page = ref<SessionView>()
const input = ref('')
const subInput = ref<HTMLInputElement>()
const busy = ref(false)
const error = ref('')
const composing = ref(false)
const maximized = ref(false)
const diagnostics = ref<{ title: string; entries: string[] }>()
let revision = 0
let inputTimer: ReturnType<typeof setTimeout> | undefined
const unlisteners: UnlistenFn[] = []
const systemTheme = window.matchMedia('(prefers-color-scheme: dark)')
const shellLabel = getCurrentWebview().label
const currentWindow = getCurrentWindow()
let disposed = false

function message(value: unknown) { return typeof value === 'string' ? value : value instanceof Error ? value.message : String(value) }
function theme() {
  const preference = page.value?.theme || 'system'
  applyTheme(preference)
  applyThemeColor(page.value?.themeColor)
}
async function refreshMaximized() {
  const value = await currentWindow.isMaximized()
  if (!disposed) maximized.value = value
}
function dragWindow(event: MouseEvent) {
  if (event.button !== 0 || (event.target as Element).closest('button, input')) return
  event.preventDefault()
  void currentWindow.startDragging().catch(reason => { error.value = message(reason) })
}
function toggleMaximized(event: MouseEvent) {
  if ((event.target as Element).closest('button, input')) return
  void act('maximize')
}
async function refresh() {
  const request = ++revision
  try {
    const state = await invoke<SessionView>('get_session')
    if (disposed || request !== revision) return
    if (page.value?.session.token !== state.session.token) {
      clearTimeout(inputTimer)
      input.value = state.subInput
    }
    page.value = state
    theme()
  } catch (reason) {
    if (page.value && request === revision) error.value = message(reason)
  }
}
async function act(action: string) {
  if (busy.value) return
  busy.value = true
  error.value = ''
  try {
    clearTimeout(inputTimer)
    if (action === 'reload' && page.value?.runtime.state === 'ready') await invoke('set_session_input', { value: input.value })
    await invoke<PluginSession | null>('session_action', { action })
    diagnostics.value = undefined
    if (!['close', 'back'].includes(action)) await refresh()
  } catch (reason) { error.value = message(reason) }
  finally { busy.value = false }
}
function scheduleInput() {
  clearTimeout(inputTimer)
  if (composing.value) return
  const token = page.value?.session.token
  inputTimer = setTimeout(() => {
    inputTimer = undefined
    invoke('set_session_input', { token, value: input.value }).catch(reason => { error.value = message(reason) })
  }, 45)
}
function handleInputKey(event: KeyboardEvent) {
  if (event.defaultPrevented || composing.value || busy.value || page.value?.runtime.state !== 'ready' || !isSubInputKey(event, page.value.subInputForwardKeys)) return
  event.preventDefault()
  clearTimeout(inputTimer)
  inputTimer = undefined
  void invoke('forward_sub_input_key', { token: page.value.session.token, value: input.value, event: subInputKey(event) })
    .catch(reason => { error.value = message(reason) })
}
async function showDiagnostics(kind: 'logs' | 'history') {
  try {
    const result = await invoke<{ logs: { level: string; message: string }[]; history: { version: string; reason: string }[] }>('get_session_diagnostics')
    diagnostics.value = {
      title: kind === 'logs' ? '插件日志' : '版本历史',
      entries: kind === 'logs' ? result.logs.map(entry => `[${entry.level}] ${entry.message}`)
        : result.history.map(entry => `${entry.version} · ${entry.reason}`),
    }
  } catch (reason) { error.value = message(reason) }
}

async function capture(source: 'files' | 'clipboard') {
  if (busy.value || page.value?.runtime.state !== 'ready') return
  busy.value = true; error.value = ''
  try {
    clearTimeout(inputTimer)
    const token = page.value.session.token
    await invoke('set_session_input', { token, value: input.value })
    if (!await invoke<boolean>('capture_session_input', { token, source }) && source === 'clipboard') error.value = '剪贴板中没有可处理的图片或文件'
  } catch (reason) { error.value = message(reason) }
  finally { busy.value = false }
}
function paste(event: ClipboardEvent) {
  if (composing.value || event.defaultPrevented || !event.clipboardData) return
  if (event.clipboardData.files.length || [...event.clipboardData.types].includes('Files') || [...event.clipboardData.items].some(item => item.type.startsWith('image/'))) {
    event.preventDefault()
    void capture('clipboard')
  }
}

onMounted(async () => {
  systemTheme.addEventListener('change', theme)
  const listeners = await Promise.all([
    currentWindow.onResized(() => { void refreshMaximized() }),
    listen('session-changed', () => { void refresh() }),
    listen<string>('theme-color-changed', event => applyThemeColor(event.payload)),
    listen<PluginSession>('plugin-replaced', () => { void refresh() }),
    listen<PluginRuntimeState>('plugin-runtime', event => {
      if (page.value?.session.token === event.payload.token) page.value.runtime = event.payload
    }),
    listen<{ token: string; value: string; source: string | null }>('plugin-input', event => {
      if (event.payload.source !== shellLabel && page.value?.session.token === event.payload.token) {
        clearTimeout(inputTimer)
        input.value = event.payload.value
      }
    }),
    listen<{ token: string; action: 'focus' | 'blur' | 'select' }>('plugin-input-action', async event => {
      if (page.value?.session.token !== event.payload.token) return
      await refresh()
      await nextTick()
      if (page.value?.session.token === event.payload.token && !composing.value) subInput.value?.[event.payload.action]()
    }),
    listen<string>('input-error', event => { error.value = event.payload }),
  ])
  if (disposed) { listeners.forEach(unlisten => unlisten()); return }
  unlisteners.push(...listeners)
  await refreshMaximized()
  await refresh()
  await nextTick()
  if (!disposed) await invoke('plugin_window_ready')
})
onBeforeUnmount(() => {
  disposed = true
  clearTimeout(inputTimer)
  revision += 1
  systemTheme.removeEventListener('change', theme)
  unlisteners.forEach(unlisten => unlisten())
})
</script>

<template>
  <div class="app-shell detached-shell" :class="{ 'toolbar-hidden': page?.toolbarVisible === false, 'settings-open': page?.session.id === 'bbar.settings' && page.runtime.state === 'ready' && !diagnostics }">
    <header v-if="page?.toolbarVisible !== false" class="topbar" @mousedown="dragWindow" @dblclick="toggleMaximized">
      <div class="detached-identity">
        <CommandIcon class="detached-plugin-icon" kind="plugin" :icon="page?.icon" />
        <div v-if="page?.subInputVisible !== false" class="search-field detached-search" @contextmenu.prevent.stop><input ref="subInput" v-model="input" aria-label="插件子输入" :placeholder="page?.subInputPlaceholder ?? '输入内容，交给当前工具…'" :disabled="busy || page?.runtime.state === 'failed'" @input="scheduleInput" @keydown="handleInputKey" @paste="paste" @compositionstart="composing = true" @compositionend="composing = false; scheduleInput()" /></div>
        <span v-else class="detached-title" :title="page?.toolbarTitle">{{ page?.toolbarTitle }}</span>
      </div>
      <div class="header-actions">
        <button class="icon-button" title="重新加载此页面，未保存内容会丢失" aria-label="重新加载此页面" :disabled="busy" @click="act('reload')"><RotateCw :size="18" :stroke-width="1.6" :class="{ spin: busy }" /></button>
        <button class="icon-button" :class="{ active: page?.pinned }" :aria-pressed="page?.pinned || false" :title="page?.pinned ? '取消窗口置顶' : '窗口置顶'" aria-label="切换窗口置顶" :disabled="busy" @click="act('pin')"><Pin :size="18" :stroke-width="1.6" /></button>
        <div class="detached-window-controls" role="group" aria-label="窗口控制">
          <button class="icon-button" title="收起窗口" aria-label="收起窗口" :disabled="busy" @click="act('minimize')"><Minus :size="18" :stroke-width="1.6" /></button>
          <button class="icon-button" :title="maximized ? '还原窗口' : '最大化窗口'" :aria-label="maximized ? '还原窗口' : '最大化窗口'" :disabled="busy" @click="act('maximize')"><component :is="maximized ? Copy : Square" :size="16" :stroke-width="1.6" /></button>
          <button class="icon-button detached-close" title="关闭窗口" aria-label="关闭窗口" :disabled="busy" @click="act('close')"><X :size="19" :stroke-width="1.6" /></button>
        </div>
      </div>
    </header>
    <main class="plugin-viewport">
      <section v-if="diagnostics" class="session-diagnostics">
        <div class="page-heading"><h1>{{ diagnostics.title }}</h1><button class="icon-button" aria-label="返回故障页" @click="diagnostics = undefined"><X :size="17" /></button></div>
        <p v-if="!diagnostics.entries.length">暂无记录</p>
        <pre v-for="(entry, index) in diagnostics.entries" :key="index">{{ entry }}</pre>
        <p v-if="diagnostics.title === '版本历史'" class="modal-note">回退会影响此插件全部页面，请从主面板的插件管理中操作。</p>
      </section>
      <PluginRuntimePanel v-else-if="page && page.runtime.state !== 'ready'" :session="page.session" :runtime="page.runtime" :busy="busy" :show-back="false" @restart="act('reload')" @logs="showDiagnostics('logs')" @history="showDiagnostics('history')" />
      <div v-else-if="!page" class="boot-state"><LoaderCircle class="spin" :size="24" /><p>正在准备插件窗口…</p></div>
    </main>
    <div v-if="error" class="session-error" role="alert"><Info :size="15" /><span>{{ error }}</span><button class="icon-button small" aria-label="关闭提示" @click="error = ''"><X :size="13" /></button></div>
  </div>
</template>
