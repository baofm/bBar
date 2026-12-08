<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '../../../src/management'
import { listen, type UnlistenFn } from '../../../src/management'
import { AppWindow, ArrowUpRight, CircleAlert, Cpu, RotateCw, Square, X } from '@lucide/vue'
import ModalDialog from '../../../src/components/ModalDialog.vue'
import DiagnosticExport from '../../../src/components/DiagnosticExport.vue'
import type { NativeStatus, NativeTask, PluginInfo, SessionView, Snapshot } from '../../../src/types'

const props = defineProps<{ plugins: PluginInfo[] }>()
const emit = defineEmits<{ snapshot: [value: Snapshot]; activity: [value: boolean] }>()
const pages = ref<SessionView[]>([])
const processes = ref<NativeStatus[]>([])
const browsers = ref<{ id: string; pluginId: string; owner: string; url: string; state: string; step: number; completedSteps: number; message: string }[]>([])
const error = ref('')
const busy = ref('')
const stopping = ref<NativeStatus>()
const unlisteners: UnlistenFn[] = []
let revision = 0
let disposed = false
let hostVisible = true
let refreshing = false
let refreshAgain = false
let timer: ReturnType<typeof setInterval> | undefined
let refreshTimer: ReturnType<typeof setTimeout> | undefined
const taskStates = { running: '运行中', cancelling: '正在取消', completed: '已完成', cancelled: '已取消', failed: '失败' }
const lifecycles = { loading: '正在加载', initializing: '正在初始化', foreground: '主面板', background: '后台驻留', detached: '独立窗口', custom: '自定义窗口', failed: '运行故障' }
const name = (id: string) => props.plugins.find(plugin => plugin.id === id)?.name || id
const started = (seconds: number) => new Date(seconds * 1000).toLocaleString('zh-CN', { hour12: false })
const activeTasks = (process: NativeStatus) => process.tasks.filter(task => task.state === 'running' || task.state === 'cancelling').length
async function refresh() {
  if (disposed || !hostVisible || document.hidden) return
  if (refreshing) { refreshAgain = true; return }
  refreshing = true
  const request = ++revision
  try {
    const [sessions, native, browser] = await Promise.all([invoke<SessionView[]>('get_sessions'), invoke<NativeStatus[]>('get_native_status'), invoke<typeof browsers.value>('get_browser_sessions')])
    if (!disposed && revision === request) { pages.value = sessions.filter(page => page.session.id !== 'bbar.settings'); processes.value = native; browsers.value = browser }
  } catch (reason) { if (!disposed && revision === request) error.value = String(reason) }
  finally { refreshing = false; if (refreshAgain) { refreshAgain = false; scheduleRefresh() } }
}
function scheduleRefresh() {
  if (disposed || !hostVisible || document.hidden || refreshTimer) return
  refreshTimer = setTimeout(() => { refreshTimer = undefined; void refresh() }, 100)
}
async function act(key: string, operation: () => Promise<void>) {
  if (busy.value) return
  busy.value = key; error.value = ''; emit('activity', true)
  try { await operation(); await refresh() }
  catch (reason) { error.value = String(reason) }
  finally { busy.value = ''; emit('activity', false) }
}
async function pageAction(page: SessionView, action: 'focus' | 'close' | 'reload' | 'closePlugin') {
  await act(page.session.token, async () => { await invoke('session_action', { token: page.session.token, action }) })
}
async function cancel(process: NativeStatus, task: NativeTask) {
  await act(task.id, () => invoke('cancel_native_task', { id: process.id, taskId: task.id }))
}
async function stop() {
  const process = stopping.value
  if (!process) return
  await act(process.id, async () => {
    emit('snapshot', await invoke<Snapshot>('stop_plugin_native', { id: process.id }))
    stopping.value = undefined
  })
}
function updatePolling() {
  clearInterval(timer)
  clearTimeout(refreshTimer)
  refreshTimer = undefined
  revision += 1
  if (disposed || !hostVisible || document.hidden) return
  timer = setInterval(scheduleRefresh, 2000)
  scheduleRefresh()
}
onMounted(async () => {
  unlisteners.push(window.bbar.onHide(() => { hostVisible = false; updatePolling() }), window.bbar.onShow(() => { hostVisible = true; updatePolling() }))
  document.addEventListener('visibilitychange', updatePolling)
  const listeners = await Promise.all([listen('sessions-changed', scheduleRefresh), listen('native-status-changed', scheduleRefresh), listen('catalog-changed', scheduleRefresh)])
  if (disposed) { listeners.forEach(unlisten => unlisten()); return }
  unlisteners.push(...listeners)
  updatePolling()
  await refresh()
})
onBeforeUnmount(() => { document.removeEventListener('visibilitychange', updatePolling); disposed = true; revision += 1; clearInterval(timer); clearTimeout(refreshTimer); unlisteners.forEach(unlisten => unlisten()) })
</script>

<template>
  <section class="running-page">
    <div class="page-heading"><div><h1>运行中的页面与后台</h1><p>定位独立窗口，查看后台任务和取消进度。</p></div><button class="icon-button outlined" title="刷新运行状态" aria-label="刷新运行状态" :disabled="!!busy" @click="refresh"><RotateCw :size="16" /></button></div>
    <p v-if="error" class="session-list-error" role="alert">{{ error }}</p>
    <h2 class="section-label">插件页面 · {{ pages.length }}</h2>
    <div v-if="!pages.length" class="empty-state"><AppWindow :size="28" /><h2>暂无打开的插件页面</h2><p>打开插件后，可分离为独立窗口继续工作。</p></div>
    <div v-else class="session-list">
      <article v-for="page in pages" :key="page.session.token" class="session-row">
        <CircleAlert v-if="page.runtime.state === 'failed'" class="session-failed" :size="22" /><AppWindow v-else :size="22" />
        <div class="session-row-info"><strong>{{ page.session.name }}</strong><span>{{ page.session.featureTitle }} · {{ lifecycles[page.lifecycle] }}<template v-if="!['failed', 'background', 'loading', 'initializing'].includes(page.lifecycle)"> · {{ page.minimized ? '已最小化' : page.visible ? '显示中' : '已隐藏' }}</template></span></div>
        <button v-if="page.runtime.state === 'failed'" class="icon-button" aria-label="重新加载此页面" title="重新加载此页面" :disabled="!!busy" @click="pageAction(page, 'reload')"><RotateCw :size="16" /></button>
        <button class="button ghost compact" :disabled="!!busy" @click="pageAction(page, 'focus')"><ArrowUpRight :size="15" />定位</button>
        <button v-if="page.session.id !== 'bbar.settings'" class="icon-button danger-hover" :aria-label="'结束 ' + page.session.name + ' 此实例'" title="结束此实例" :disabled="!!busy" @click="pageAction(page, 'close')"><X :size="16" /></button>
        <button v-if="page.session.id !== 'bbar.settings'" class="button ghost compact danger-hover" title="结束此插件全部页面和原生任务" :disabled="!!busy" @click="pageAction(page, 'closePlugin')">结束插件</button>
      </article>
    </div>
    <section class="native-processes"><h2 class="section-label">插件浏览器 · {{ browsers.length }}</h2><p v-if="!browsers.length" class="data-scope-note">暂无浏览器会话。</p><article v-for="browser in browsers" :key="browser.id" class="native-process"><div class="plugin-data-heading"><div><h2>{{ name(browser.pluginId) }}</h2><p>{{ browser.state === 'running' ? `正在执行第 ${browser.step} 步` : browser.state === 'failed' ? '操作失败' : browser.state === 'cancelled' ? '已停止' : '就绪' }}</p></div><div class="heading-actions"><button class="button ghost compact" :disabled="!!busy" @click="act(browser.id, async () => { await invoke('browser_action', { id: browser.id, action: 'focus' }) })">定位</button><button v-if="browser.state === 'running'" class="button ghost compact" :disabled="!!busy" @click="act(browser.id, async () => { await invoke('browser_action', { id: browser.id, action: 'stop' }) })">停止</button><button class="button ghost compact danger-hover" :disabled="!!busy" @click="act(browser.id, async () => { await invoke('browser_action', { id: browser.id, action: 'close' }) })">关闭</button></div></div><p class="data-scope-note">{{ browser.url }}</p><p v-if="browser.completedSteps" class="data-scope-note">已完成 {{ browser.completedSteps }} 步</p><p v-if="browser.message" class="data-scope-note">{{ browser.message }}</p></article></section>
    <section class="native-processes"><h2 class="section-label">原生后台 · {{ processes.filter(process => process.running).length }} 个运行中</h2>
      <p v-if="!processes.length" class="data-scope-note">当前没有原生进程。支持后台运行的插件可在页面关闭后继续工作。</p>
      <article v-for="process in processes" :key="process.generation" class="native-process">
        <div class="plugin-data-heading"><div><h2><Cpu :size="16" />{{ name(process.id) }}</h2><p>{{ process.running ? (process.background ? '后台运行中' : '运行中') : '已停止' }} · {{ activeTasks(process) }} 个未结束任务</p></div><div class="heading-actions"><DiagnosticExport :plugin-id="process.id" :name="name(process.id)" :disabled="!!busy" /><button class="button ghost compact danger-hover" :disabled="!!busy || !process.running" @click="stopping = process; error = ''"><Square :size="13" />停止进程</button></div></div>
        <details class="native-process-details"><summary>进程信息</summary><p>进程 {{ process.pid }} · 启动于 {{ started(process.startedAt) }}</p><p>{{ process.capabilities.state === 'legacy' ? '旧协议：能力未经验证' : process.capabilities.state === 'unverified' ? '尚未完成协议协商' : '协议 ' + process.capabilities.protocolVersion + ' · ' + (process.capabilities.features?.join('、') || '无额外能力') }}</p></details>
        <p v-if="!process.tasks.length" class="data-scope-note">暂无任务</p>
        <div v-else class="native-task-list"><article v-for="task in process.tasks.slice().reverse()" :key="task.id" class="native-task">
          <div class="native-task-heading"><strong>{{ task.method }}</strong><span :class="{ 'session-failed': task.state === 'failed' || task.cancelOverdue }">{{ task.cancelOverdue ? '取消超时，仍在等待' : taskStates[task.state] }}</span><button v-if="task.state === 'running'" class="button ghost compact" :disabled="!!busy || !process.running" @click="cancel(process, task)">取消任务</button></div>
          <progress v-if="task.progress !== null" :value="task.progress" max="1" :aria-label="task.method + ' 的进度'" />
          <p v-if="task.message || task.error">{{ task.error || task.message }}</p><p v-if="task.state === 'cancelling'">已等待 {{ Math.floor(task.cancelWaitMs / 1000) }} 秒。{{ task.cancelOverdue ? '可以继续等待，或停止此插件的整个进程。' : '取消需要原生程序确认。' }}</p>
        </article></div>
      </article>
    </section>
  </section>
  <ModalDialog v-if="stopping" :title="'停止 ' + name(stopping.id) + ' 的原生进程'" :busy="!!busy" @close="stopping = undefined">
    <p class="modal-description">此进程由该插件的所有页面共享。停止会结束其全部原生任务与受管子进程；已打开的页面将收到后台已停止状态。</p><p class="modal-note">任务不会在重启应用后自动恢复。需要时可由插件再次启动后台。</p><p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p>
    <template #actions><button class="button secondary" :disabled="!!busy" @click="stopping = undefined">继续运行</button><button class="button danger" :disabled="!!busy" @click="stop">停止整个进程</button></template>
  </ModalDialog>
</template>
