<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { invoke, isTauri } from '../../../src/management'
import { listen, type UnlistenFn } from '../../../src/management'
import { Download, FolderOpen, Play, Trash2, Blocks, CircleCheck, Code2, Cpu, Info, RotateCw, Square } from '@lucide/vue'
import CommandIcon from '../../../src/components/CommandIcon.vue'
import PluginDetailsPanel from './PluginDetailsPanel.vue'
import type { DevelopmentStatus, NativeStatus, PluginDetailsTab, PluginHistoryEntry, PluginInfo, SessionView } from '../../../src/types'

const props = defineProps<{ plugins: PluginInfo[]; filter: string; busy: boolean; selectedPluginId: string | null; initialTab: PluginDetailsTab; developmentStatus: Record<string, DevelopmentStatus> }>()
const emit = defineEmits<{
  install: [kind: 'package' | 'directory']
  toggle: [plugin: PluginInfo]
  remove: [plugin: PluginInfo]
  run: [plugin: PluginInfo, code?: string]
  reload: [plugin: PluginInfo]
  autoReload: [plugin: PluginInfo]
  stopNative: [plugin: PluginInfo]
  rollback: [plugin: PluginInfo, entry: PluginHistoryEntry]
  select: [id: string | null]
}>()

const status = ref<'all' | 'enabled' | 'disabled' | 'issues' | 'running'>('all')
const runningIds = ref(new Set<string>())
const runtimeError = ref('')
const unlisteners: UnlistenFn[] = []
let runtimeRevision = 0
let disposed = false
let refreshTimer: ReturnType<typeof setTimeout> | undefined
const selectedPlugin = computed(() => props.plugins.find(plugin => plugin.id === props.selectedPluginId))
const listedPlugins = computed(() => props.plugins.filter(plugin => plugin.id !== 'bbar.settings'))
const enabledCount = computed(() => listedPlugins.value.filter(plugin => plugin.enabled).length)
const runningCount = computed(() => listedPlugins.value.filter(plugin => runningIds.value.has(plugin.id)).length)
const visiblePlugins = computed(() => {
  const query = props.filter.trim().toLocaleLowerCase()
  return listedPlugins.value.filter(plugin => {
    const matchesStatus = {
      all: true, enabled: plugin.enabled, disabled: !plugin.enabled,
      issues: !!plugin.issue, running: runningIds.value.has(plugin.id),
    }[status.value]
    const matchesQuery = [plugin.name, plugin.id, plugin.description, plugin.author, ...plugin.features.flatMap(feature => [feature.title, feature.code, ...(feature.commands ?? []), ...(feature.instructions?.map(instruction => instruction.label) ?? [])])]
      .join(' ').toLocaleLowerCase().includes(query)
    return matchesStatus && matchesQuery
  })
})

function sourceLabel(plugin: PluginInfo) {
  return { directory: '开发目录', bundled: '随附插件', package: '本地安装', system: '内置系统插件' }[plugin.sourceType]
}

async function refreshRunning() {
  const revision = ++runtimeRevision
  try {
    const [pages, processes] = await Promise.all([invoke<SessionView[]>('get_sessions'), invoke<NativeStatus[]>('get_native_status')])
    if (disposed || revision !== runtimeRevision) return
    runningIds.value = new Set([
      ...pages.filter(page => page.runtime.state !== 'failed').map(page => page.session.id),
      ...processes.filter(process => process.running).map(process => process.id),
    ])
    runtimeError.value = ''
  } catch (reason) {
    if (!disposed && revision === runtimeRevision) runtimeError.value = String(reason)
  }
}
function scheduleRefresh() {
  if (refreshTimer) return
  refreshTimer = setTimeout(() => { refreshTimer = undefined; void refreshRunning() }, 100)
}
onMounted(async () => {
  if (!isTauri()) return
  const listeners = await Promise.all([listen('sessions-changed', scheduleRefresh), listen('native-status-changed', scheduleRefresh), listen('catalog-changed', scheduleRefresh)])
  if (disposed) { listeners.forEach(unlisten => unlisten()); return }
  unlisteners.push(...listeners)
  await refreshRunning()
})
onBeforeUnmount(() => { disposed = true; runtimeRevision += 1; clearTimeout(refreshTimer); unlisteners.forEach(unlisten => unlisten()) })
watch(selectedPlugin, plugin => { if (!plugin && props.selectedPluginId) emit('select', null) })
</script>

<template>
  <PluginDetailsPanel
    v-if="selectedPlugin"
    :key="selectedPlugin.id"
    :plugin="selectedPlugin"
    :busy="busy"
    :initial-tab="initialTab"
    :development-status="developmentStatus[selectedPlugin.id]"
    @close="emit('select', null)"
    @install="kind => emit('install', kind)"
    @reload="plugin => emit('reload', plugin)"
    @auto-reload="plugin => emit('autoReload', plugin)"
    @stop-native="plugin => emit('stopNative', plugin)"
    @toggle="plugin => emit('toggle', plugin)"
    @remove="plugin => emit('remove', plugin)"
    @run="(plugin, code) => emit('run', plugin, code)"
    @rollback="(plugin, entry) => emit('rollback', plugin, entry)"
  />
  <section v-else class="plugins-page">
    <div class="page-heading">
      <div><h1>我的插件</h1><p>把需要的工具，装进你的工作空间。</p></div>
      <div class="heading-actions">
        <button class="icon-button outlined" title="加载开发目录" aria-label="加载开发目录" :disabled="busy" @click="$emit('install', 'directory')"><FolderOpen :size="17" /></button>
        <button class="button primary compact" :disabled="busy" @click="$emit('install', 'package')"><Download :size="15" />本地安装</button>
      </div>
    </div>

    <div class="filter-tabs plugin-filter-tabs" aria-label="筛选插件">
      <button :class="{ active: status === 'all' }" @click="status = 'all'">全部 <span>{{ listedPlugins.length }}</span></button>
      <button :class="{ active: status === 'enabled' }" @click="status = 'enabled'">已启用 <span>{{ enabledCount }}</span></button>
      <button :class="{ active: status === 'disabled' }" @click="status = 'disabled'">已停用 <span>{{ listedPlugins.length - enabledCount }}</span></button>
      <button :class="{ active: status === 'issues' }" @click="status = 'issues'">需处理 <span>{{ listedPlugins.filter(plugin => plugin.issue).length }}</span></button>
      <button :class="{ active: status === 'running' }" @click="status = 'running'">运行中 <span>{{ runningCount }}</span></button>
    </div>
    <p v-if="runtimeError" class="plugin-inline-error" role="status">运行状态暂未更新：{{ runtimeError }}<button class="button ghost compact" @click="refreshRunning">重试</button></p>

    <div v-if="!visiblePlugins.length" class="empty-state plugin-empty">
      <span class="empty-symbol"><Blocks :size="27" :stroke-width="1.4" /></span>
      <h2>{{ listedPlugins.length ? '没有找到对应插件' : '让工作空间，多一点可能' }}</h2>
      <p>{{ listedPlugins.length ? '试试其他名称，或切换上方的筛选条件。' : '从本地安装工具插件，安装数量不限。' }}</p>
      <button v-if="!listedPlugins.length" class="button secondary" :disabled="busy" @click="$emit('install', 'package')"><Download :size="15" />选择插件包</button>
    </div>

    <div v-else class="plugin-list">
      <article v-for="plugin in visiblePlugins" :key="plugin.id" class="plugin-card" :class="{ disabled: !plugin.enabled }">
        <div class="plugin-card-top">
          <CommandIcon kind="plugin" :icon="plugin.icon" />
          <div class="plugin-identity"><div class="plugin-name"><h2>{{ plugin.name }}</h2><span class="version-tag">{{ plugin.version }}</span></div><p>{{ plugin.description || '一个属于你的效率工具。' }}</p></div>
          <button
            v-if="plugin.sourceType !== 'system'"
            class="switch"
            :class="{ checked: plugin.enabled }"
            role="switch"
            :aria-checked="plugin.enabled"
            :aria-label="`${plugin.enabled ? '停用' : '启用'} ${plugin.name}`"
            :disabled="busy"
            @click="$emit('toggle', plugin)"
          ><span /></button>
        </div>
        <div class="plugin-feature-tags"><span v-for="feature in plugin.features.slice(0, 3)" :key="feature.code">{{ feature.commands?.[0] || feature.instructions?.[0]?.label || feature.title }}</span><span v-if="plugin.features.length > 3">+{{ plugin.features.length - 3 }}</span></div>
        <button v-if="plugin.issue" class="plugin-development-alert" @click="emit('select', plugin.id)">{{ plugin.issue }}</button>
        <div v-if="plugin.nativeRunning" class="plugin-native-status"><span><Cpu :size="13" /><span class="tiny-dot" />{{ plugin.native?.background ? '后台服务运行中' : '原生程序运行中' }}</span><button class="button ghost compact" :disabled="busy" :aria-label="`停止 ${plugin.name} 的原生程序`" @click="emit('stopNative', plugin)"><Square :size="12" />停止</button></div>
        <button v-if="developmentStatus[plugin.id]" class="plugin-development-alert" @click="emit('select', plugin.id)">{{ developmentStatus[plugin.id]?.kind === 'permissions' ? '自动重载已暂停：待确认新增权限' : '自动重载失败：查看详情' }}</button>
        <div class="plugin-card-bottom">
          <div class="plugin-source"><Code2 v-if="plugin.sourceType === 'directory'" :size="12" /><CircleCheck v-else :size="12" /><span>{{ sourceLabel(plugin) }}</span><span v-if="plugin.author" class="plugin-author">· {{ plugin.author }}</span></div>
          <div class="plugin-card-actions">
            <button v-if="plugin.sourceType !== 'system'" class="icon-button small danger-hover" :title="`卸载 ${plugin.name}`" :aria-label="`卸载 ${plugin.name}`" :disabled="busy" @click="$emit('remove', plugin)"><Trash2 :size="14" /></button>
            <button v-if="plugin.sourceType === 'directory'" class="icon-button small" :title="plugin.developmentPath ? `重载 ${plugin.name}` : '重新加载开发目录后可一键重载'" :aria-label="`重载 ${plugin.name}`" :disabled="busy || !plugin.developmentPath" @click="$emit('reload', plugin)"><RotateCw :size="14" /></button>
            <button class="button ghost compact" :disabled="busy" @click="emit('select', plugin.id)"><Info :size="13" />详情</button>
            <button class="button ghost compact" :disabled="busy || !plugin.enabled || !!plugin.issue || !plugin.features.length" @click="$emit('run', plugin)"><Play :size="13" />打开</button>
          </div>
        </div>
      </article>
    </div>
    <div class="page-note"><Blocks :size="13" /><span>插件独立安装与管理，随时添加，按需启用。</span></div>
  </section>
</template>
