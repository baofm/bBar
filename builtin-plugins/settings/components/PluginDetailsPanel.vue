<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { invoke, listen, type UnlistenFn } from '../../../src/management'
import { ArrowLeft, Check, CircleAlert, Code2, Cpu, FileText, FolderOpen, History, Info, LoaderCircle, Play, RotateCw, Search, Square, Trash2, X } from '@lucide/vue'
import CommandIcon from '../../../src/components/CommandIcon.vue'
import PluginPermissions from './PluginPermissions.vue'
import PluginHistoryPanel from './PluginHistoryPanel.vue'
import PluginInstructions from './PluginInstructions.vue'
import DiagnosticExport from '../../../src/components/DiagnosticExport.vue'
import PluginRuntimeSettings from './PluginRuntimeSettings.vue'
import PageSurface from '../../../src/components/PageSurface.vue'
import NodeRuntimeSettings from '../../../src/components/NodeRuntimeSettings.vue'
import type { DevelopmentStatus, PluginDetails, PluginDetailsTab, PluginHistoryEntry, PluginInfo, PluginLogEntry } from '../../../src/types'

const props = defineProps<{ plugin: PluginInfo; busy: boolean; initialTab: PluginDetailsTab; developmentStatus?: DevelopmentStatus }>()
const emit = defineEmits<{
  close: []
  install: [kind: 'directory']
  reload: [plugin: PluginInfo]
  autoReload: [plugin: PluginInfo]
  stopNative: [plugin: PluginInfo]
  toggle: [plugin: PluginInfo]
  remove: [plugin: PluginInfo]
  run: [plugin: PluginInfo, code?: string]
  rollback: [plugin: PluginInfo, entry: PluginHistoryEntry]
}>()

const tab = ref<PluginDetailsTab>(props.initialTab)
const instructionBusy = ref(false)
const busy = computed(() => props.busy || instructionBusy.value)
const details = ref<PluginDetails>()
const detailsLoading = ref(false)
const detailsError = ref('')
const logs = ref<PluginLogEntry[]>([])
const logsLoading = ref(false)
const clearingLogs = ref(false)
const logsError = ref('')
const logsLoaded = ref(false)
const logsUpdatedAt = ref<number>()
const logLevel = ref<'all' | PluginLogEntry['level']>('all')
const logQuery = ref('')
const logContainer = ref<HTMLElement>()
const backButton = ref<HTMLButtonElement>()
let detailsRevision = 0
let logsRevision = 0
const unsubscribers: UnlistenFn[] = []
let disposed = false
onMounted(async () => {
  for (const event of ['catalog-changed', 'settings-changed', 'sessions-changed']) {
    const unlisten = await listen(event, () => { void loadDetails() })
    if (disposed) unlisten(); else unsubscribers.push(unlisten)
  }
})
onBeforeUnmount(() => { disposed = true; unsubscribers.forEach(unlisten => unlisten()) })

const sourceLabel = computed(() => ({ directory: '开发目录', bundled: '随附插件', package: '本地安装', system: '内置系统插件' })[props.plugin.sourceType])
const levels = [
  { value: 'all', label: '全部' },
  { value: 'error', label: '错误' },
  { value: 'warn', label: '警告' },
  { value: 'info', label: '信息' },
] as const
const levelLabels = { info: '信息', warn: '警告', error: '错误' }
const timeFormatter = new Intl.DateTimeFormat('zh-CN', { hour: '2-digit', minute: '2-digit', second: '2-digit', fractionalSecondDigits: 3, hour12: false })
const dateFormatter = new Intl.DateTimeFormat('zh-CN', { year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit', fractionalSecondDigits: 3, hour12: false })
const filteredLogs = computed(() => {
  const query = logQuery.value.trim().toLocaleLowerCase()
  return logs.value.filter(entry => (logLevel.value === 'all' || entry.level === logLevel.value)
    && `${entry.message} ${entry.source}`.toLocaleLowerCase().includes(query))
})

function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

function formatTime(timestamp: number, includeDate = false) {
  return (includeDate ? dateFormatter : timeFormatter).format(timestamp)
}

async function loadDetails() {
  const revision = ++detailsRevision
  if (details.value?.plugin.id !== props.plugin.id) details.value = undefined
  detailsLoading.value = true
  detailsError.value = ''
  try {
    const result = await invoke<PluginDetails>('get_plugin_details', { id: props.plugin.id })
    if (revision === detailsRevision) details.value = result
  } catch (error) {
    if (revision === detailsRevision) detailsError.value = errorText(error)
  } finally {
    if (revision === detailsRevision) detailsLoading.value = false
  }
}

async function loadLogs() {
  if (clearingLogs.value) return
  const revision = ++logsRevision
  logsLoading.value = true
  logsError.value = ''
  try {
    const result = await invoke<PluginLogEntry[]>('get_plugin_logs', { id: props.plugin.id })
    if (revision !== logsRevision) return
    logs.value = result
    logsLoaded.value = true
    logsUpdatedAt.value = Date.now()
    await nextTick()
    if (revision === logsRevision && logContainer.value) logContainer.value.scrollTop = logContainer.value.scrollHeight
  } catch (error) {
    if (revision === logsRevision) logsError.value = errorText(error)
  } finally {
    if (revision === logsRevision) logsLoading.value = false
  }
}

async function clearLogs() {
  if (clearingLogs.value || logsLoading.value || props.busy) return
  const revision = ++logsRevision
  clearingLogs.value = true
  logsError.value = ''
  try {
    await invoke('clear_plugin_logs', { id: props.plugin.id })
    if (revision !== logsRevision) return
    logs.value = []
    logsUpdatedAt.value = Date.now()
    logsLoaded.value = true
  } catch (error) {
    if (revision === logsRevision) logsError.value = errorText(error)
  } finally {
    if (revision === logsRevision) clearingLogs.value = false
  }
}

function handleKeys(event: KeyboardEvent) {
  if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) return
  event.preventDefault()
  event.stopPropagation()
  if (logQuery.value && (event.target as HTMLElement).closest('.plugin-log-search')) logQuery.value = ''
  else if (!busy.value && !clearingLogs.value) emit('close')
}

watch(() => props.plugin, () => { loadDetails() }, { immediate: true })
watch(() => props.initialTab, value => { tab.value = value })
watch(tab, value => { if (value === 'logs' && !logsLoaded.value) loadLogs() }, { immediate: true })
onMounted(() => backButton.value?.focus({ preventScroll: true }))
onBeforeUnmount(() => { detailsRevision += 1; logsRevision += 1 })
</script>

<template>
  <section class="plugin-details-page" @keydown="handleKeys">
    <button ref="backButton" class="plugin-detail-back" :disabled="busy || clearingLogs" @click="emit('close')"><ArrowLeft :size="14" />返回插件列表</button>
    <div class="plugin-detail-heading">
      <CommandIcon kind="plugin" :icon="plugin.icon" />
      <div class="plugin-detail-identity"><h1>{{ plugin.name }}</h1><div><span class="version-tag">{{ plugin.version }}</span><span :class="['plugin-state', { enabled: plugin.enabled }]"><span class="tiny-dot" />{{ plugin.enabled ? '已启用' : '已停用' }}</span><span>{{ sourceLabel }}</span></div></div>
      <div class="plugin-detail-actions">
        <PluginRuntimeSettings v-if="plugin.sourceType !== 'system'" :key="plugin.id" :plugin-id="plugin.id" :details="details" :busy="busy" @saved="loadDetails" />
        <DiagnosticExport :plugin-id="plugin.id" :name="plugin.name" :disabled="busy" />
        <button v-if="plugin.sourceType === 'directory'" class="icon-button outlined" title="从开发目录重载" aria-label="从开发目录重载" :disabled="busy || !plugin.developmentPath" @click="emit('reload', plugin)"><RotateCw :size="16" /></button>
        <button class="button primary compact" :disabled="busy || !plugin.enabled || !!plugin.issue || !plugin.features.length" @click="emit('run', plugin)"><Play :size="13" />打开</button>
      </div>
    </div>
    <p v-if="plugin.description" class="plugin-detail-description">{{ plugin.description }}</p>

    <div class="filter-tabs plugin-detail-tabs" aria-label="插件详情栏目">
      <button :class="{ active: tab === 'details' }" :aria-pressed="tab === 'details'" :disabled="instructionBusy" @click="tab = 'details'"><Info :size="14" />功能与信息</button>
      <button :class="{ active: tab === 'logs' }" :aria-pressed="tab === 'logs'" :disabled="instructionBusy" @click="tab = 'logs'"><FileText :size="14" />运行日志</button>
      <button :class="{ active: tab === 'history' }" :aria-pressed="tab === 'history'" :disabled="instructionBusy" @click="tab = 'history'"><History :size="14" />版本历史</button>
    </div>

    <PageSurface :page-key="tab" :page-order="['details', 'logs', 'history']" :appear="false">
    <template v-if="tab === 'details'">
      <div v-if="plugin.sourceType === 'directory'" class="plugin-development-note inline-notice">
        <Code2 :size="16" />
        <div v-if="plugin.developmentPath"><strong>{{ plugin.autoReload ? (plugin.enabled ? '保存文件后自动重载' : '插件已停用，目录监听暂停') : '修改源码后，点击重载更新插件' }}</strong><p>连续保存会合并处理；配置错误时保留当前版本，新增权限时暂停并等待审核。重载会重新打开此插件的所有页面，未保存的页面内容可能丢失；已保存的数据会保留。</p><p>打开插件后，点击顶部的“开发调试”可查看页面、控制台和网络请求。</p><label class="plugin-auto-reload"><input type="checkbox" :checked="plugin.autoReload" :disabled="busy" @change="emit('autoReload', plugin)" />保存后自动重载</label></div>
        <div v-else><strong>尚未关联开发目录</strong><p>请重新加载此插件的源目录一次，建立关联后即可一键重载。</p><button class="button secondary compact" :disabled="busy" @click="emit('install', 'directory')"><FolderOpen :size="13" />重新加载开发目录</button></div>
      </div>

      <div v-if="developmentStatus" class="plugin-development-status" role="status"><CircleAlert :size="16" /><div><strong>{{ developmentStatus.kind === 'permissions' ? '自动重载等待权限确认' : '当前版本已保留' }}</strong><p>{{ developmentStatus.message }}</p><button class="button secondary compact" :disabled="busy" @click="emit('reload', plugin)">{{ developmentStatus.kind === 'permissions' ? '审核并重载' : '重试重载' }}</button></div></div>

      <section v-if="plugin.native" class="plugin-native-panel">
        <NodeRuntimeSettings v-if="plugin.native.runtime === 'node'" :key="plugin.id" :plugin-id="plugin.id" :disabled="props.busy" @activity="instructionBusy = $event" />
        <div class="plugin-native-heading"><Cpu :size="17" /><h2>{{ plugin.native.background ? '后台服务' : '原生扩展' }}</h2><span :class="['plugin-state', { enabled: plugin.nativeRunning }]"><span class="tiny-dot" />{{ plugin.nativeRunning ? '运行中' : '未运行' }}</span><button v-if="plugin.nativeRunning" class="button secondary compact" :disabled="busy" @click="emit('stopNative', plugin)"><Square :size="12" />停止运行</button></div>
        <p>{{ plugin.native.background ? '服务启动后，关闭插件页面仍会继续运行。可在这里或插件列表中手动停止。' : '原生程序随插件页面运行，可在这里手动停止。' }}</p>
      </section>

      <PluginInstructions v-if="plugin.sourceType !== 'system'" :plugin="plugin" :busy="props.busy" @run="code => emit('run', plugin, code)" @activity="active => instructionBusy = active" />

      <section class="plugin-detail-section"><h2 class="section-label">权限</h2><PluginPermissions :permissions="plugin.permissions" /></section>

      <section class="plugin-detail-section" :aria-busy="detailsLoading">
        <div class="plugin-section-heading"><h2 class="section-label">安装信息</h2><LoaderCircle v-if="detailsLoading" class="spin" :size="13" /></div>
        <div v-if="detailsError" class="plugin-inline-error" role="alert"><CircleAlert :size="15" /><span>{{ detailsError }}</span><button class="button ghost compact" :disabled="detailsLoading" @click="loadDetails">重试</button></div>
        <div v-if="plugin.issue" class="plugin-inline-error" role="alert"><CircleAlert :size="15" /><span>{{ plugin.issue }}。可导出数据、安装兼容版本或卸载，原启停偏好已保留。</span></div>
        <dl class="plugin-metadata">
          <div><dt>插件 ID</dt><dd><code>{{ plugin.id }}</code></dd></div>
          <div><dt>目标数据版本</dt><dd>{{ plugin.dataVersion }}</dd></div>
          <div v-if="plugin.author"><dt>作者</dt><dd>{{ plugin.author }}</dd></div>
          <div><dt>安装来源</dt><dd>{{ sourceLabel }}</dd></div>
          <template v-if="plugin.native"><div><dt>原生程序</dt><dd><code>{{ plugin.native.executable }}</code></dd></div><div><dt>运行平台</dt><dd>{{ plugin.native.platform }}</dd></div></template>
          <div v-if="plugin.sourceType === 'directory'"><dt>开发目录</dt><dd><code v-if="plugin.developmentPath">{{ plugin.developmentPath }}</code><span v-else>未关联，需重新加载开发目录</span></dd></div>
          <template v-if="details">
            <div v-if="plugin.sourceType !== 'system'"><dt>安装目录</dt><dd><code>{{ details.installedPath }}</code></dd></div>
            <div><dt>入口文件</dt><dd><code>{{ details.main }}</code></dd></div>
            <div><dt>宿主版本</dt><dd><code>{{ details.engineRange }}</code></dd></div>
            <div><dt>SDK API 版本</dt><dd><code>{{ details.apiVersion }}</code></dd></div>
          </template>
        </dl>
      </section>

      <p v-if="plugin.sourceType === 'system'" class="data-scope-note">内置设置随 bBar 更新，不可停用、卸载或单独替换。</p>
      <div v-else class="plugin-detail-footer"><button class="button secondary compact" :disabled="busy" @click="emit('toggle', plugin)"><Check v-if="!plugin.enabled" :size="13" />{{ plugin.enabled ? '停用插件' : '启用插件' }}</button><button class="button ghost compact danger-hover" :disabled="busy" @click="emit('remove', plugin)"><Trash2 :size="13" />卸载插件</button></div>
    </template>

    <template v-else-if="tab === 'history'">
      <p v-if="plugin.sourceType === 'system'" class="data-scope-note">设置随 bBar 一起升级，版本变化请查看应用更新。</p>
      <PluginHistoryPanel v-else :plugin="plugin" :busy="busy" @rollback="entry => emit('rollback', plugin, entry)" />
    </template>

    <section v-else class="plugin-logs" :aria-busy="logsLoading || clearingLogs">
      <div class="plugin-logs-heading"><p>仅显示此插件最近 500 条日志，点击刷新获取最新记录。</p><div><button class="icon-button outlined" :disabled="busy || logsLoading || clearingLogs" title="刷新日志" aria-label="刷新日志" @click="loadLogs"><RotateCw :size="15" :class="{ spin: logsLoading }" /></button><button class="icon-button outlined danger-hover" :disabled="busy || logsLoading || clearingLogs || !logs.length" title="清空此插件的日志" aria-label="清空此插件的日志" @click="clearLogs"><LoaderCircle v-if="clearingLogs" :size="15" class="spin" /><Trash2 v-else :size="15" /></button></div></div>
      <div class="plugin-log-toolbar">
        <div class="plugin-log-levels" aria-label="日志级别"><button v-for="level in levels" :key="level.value" :class="{ active: logLevel === level.value }" :aria-pressed="logLevel === level.value" @click="logLevel = level.value">{{ level.label }}<span v-if="level.value !== 'all'">{{ logs.filter(entry => entry.level === level.value).length }}</span></button></div>
        <label class="plugin-log-search"><Search :size="13" /><input v-model="logQuery" aria-label="筛选日志文本或来源" placeholder="筛选内容或来源…" spellcheck="false" /><button v-if="logQuery" class="icon-button small" title="清空日志筛选" aria-label="清空日志筛选" @click="logQuery = ''"><X :size="12" /></button></label>
      </div>
      <div v-if="logsError" class="plugin-inline-error" role="alert"><CircleAlert :size="15" /><span>{{ logsError }}</span><button class="button ghost compact" :disabled="logsLoading || clearingLogs" @click="loadLogs">重试</button></div>
      <div class="plugin-log-summary"><span>{{ filteredLogs.length }} / {{ logs.length }} 条</span><span v-if="logsUpdatedAt">更新于 {{ formatTime(logsUpdatedAt).slice(0, 8) }}</span></div>
      <div ref="logContainer" class="plugin-log-list" tabindex="0" aria-label="插件日志内容">
        <div v-if="!logsLoaded && logsLoading" class="plugin-log-empty"><LoaderCircle :size="20" class="spin" /><p>正在读取日志…</p></div>
        <div v-else-if="!filteredLogs.length" class="plugin-log-empty"><FileText :size="24" :stroke-width="1.5" /><h3>{{ logs.length ? '没有匹配的日志' : logsError ? '日志暂时无法读取' : '还没有运行日志' }}</h3><p>{{ logs.length ? '调整级别或文本筛选后再试。' : logsError ? '点击上方重试，重新读取此插件的日志。' : '运行插件后，可在这里查看输出、警告和错误。' }}</p></div>
        <article v-for="entry in filteredLogs" :key="entry.id" class="plugin-log-entry" :class="entry.level">
          <div class="plugin-log-entry-heading"><time :datetime="new Date(entry.timestamp).toISOString()" :title="formatTime(entry.timestamp, true)">{{ formatTime(entry.timestamp) }}</time><span class="plugin-log-badge">{{ levelLabels[entry.level] }}</span><code class="plugin-log-source">{{ entry.source }}</code></div>
          <pre>{{ entry.message }}</pre>
        </article>
      </div>
      <p class="plugin-log-note">日志内容可选中复制；清空仅影响此插件的日志。</p>
    </section>
    </PageSurface>
  </section>
</template>
