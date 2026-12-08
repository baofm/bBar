<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '../../../src/management'
import { Archive, CircleAlert, Download, HardDrive, History, LoaderCircle, RotateCcw, RotateCw, Trash2, Upload } from '@lucide/vue'
import ModalDialog from '../../../src/components/ModalDialog.vue'
import type { BackupPreview, PluginDataInfo, RestorePoint, RestoreResult, Snapshot } from '../../../src/types'

defineProps<{ dataDir: string }>()
const emit = defineEmits<{ snapshot: [snapshot: Snapshot]; activity: [active: boolean]; notice: [message: string] }>()
const data = ref<PluginDataInfo[]>([])
const points = ref<RestorePoint[]>([])
const filter = ref<'all' | 'installed' | 'leftover'>('all')
const busy = ref('')
const error = ref('')
const warnings = ref<string[]>([])
const preview = ref<BackupPreview>()
const restoreSettings = ref(false)
const restorePins = ref(false)
const selectedIds = ref<string[]>([])
const clearing = ref<PluginDataInfo>()
const clearScope = ref<'kv' | 'cache' | 'native' | 'all'>('kv')
const undo = ref<RestorePoint>()
let disposed = false
let revision = 0
const visible = computed(() => data.value.filter(item => filter.value === 'all' || item.installed === (filter.value === 'installed')))
const canRestore = computed(() => restoreSettings.value || restorePins.value || selectedIds.value.length > 0)
const scopeDescriptions = {
  kv: '清空当前 SDK 数据；保留历史快照和原生文件。',
  cache: '清除原生缓存与 WebView 浏览器数据；保留 SDK 数据和原生持久文件。',
  native: '删除宿主管理的原生持久数据目录；此范围不属于 SDK 备份。',
  all: '删除 SDK 数据及其全部历史、恢复检查点副本，并删除受管原生数据、缓存和浏览器数据。',
}
const bytes = (value: number) => value < 1024 ? `${value} B` : value < 1024 * 1024 ? `${(value / 1024).toFixed(1)} KiB` : `${(value / 1024 / 1024).toFixed(1)} MiB`
const time = (value: number) => new Date(value * 1000).toLocaleString('zh-CN', { hour12: false })
const name = (id: string) => data.value.find(item => item.id === id)?.name || id
const describePoint = (point: RestorePoint) => [...(point.settings ? ['应用设置'] : []), ...(point.pins ? ['固定项'] : []), ...point.pluginIds.map(name)].join('、') || '无可恢复内容'
function message(reason: unknown) { return reason instanceof Error ? reason.message : String(reason) }
async function refresh() {
  const request = ++revision
  const [items, checkpoints] = await Promise.all([invoke<PluginDataInfo[]>('get_data_overview'), invoke<RestorePoint[]>('get_restore_points')])
  if (!disposed && request === revision) { data.value = items; points.value = checkpoints }
}
async function act(key: string, operation: () => Promise<void>) {
  if (busy.value) return
  busy.value = key; error.value = ''; emit('activity', true)
  try { await operation() }
  catch (reason) { error.value = message(reason) }
  finally { busy.value = ''; emit('activity', false) }
}
async function choose() {
  await act('choose', async () => {
    const result = await invoke<BackupPreview | null>('choose_backup')
    if (result) {
      preview.value = result
      selectedIds.value = []
      restoreSettings.value = false; restorePins.value = false
    }
  })
}
async function cancelPreview() {
  const token = preview.value?.token
  preview.value = undefined
  if (token) await act('cancel', () => invoke('cancel_backup_restore', { token }))
}
async function applyResult(result: RestoreResult) {
  emit('snapshot', result.snapshot)
  warnings.value = result.warnings
  emit('notice', result.warnings.length ? '数据已恢复，部分系统设置需要重试' : '恢复完成，已保存恢复前检查点')
  await refresh()
}
async function restore() {
  const token = preview.value?.token
  if (!token || !canRestore.value) return
  await act('restore', async () => {
    try {
      const result = await invoke<RestoreResult>('restore_backup', { token, selection: { settings: restoreSettings.value, pins: restorePins.value, pluginIds: [...selectedIds.value] } })
      preview.value = undefined
      await applyResult(result)
    } catch (reason) {
      preview.value = undefined
      throw reason
    }
  })
}
async function revert() {
  const point = undo.value
  if (!point) return
  await act('undo', async () => { await applyResult(await invoke<RestoreResult>('undo_restore', { id: point.id })); undo.value = undefined })
}
async function clear() {
  const item = clearing.value
  if (!item) return
  await act('clear', async () => {
    emit('snapshot', await invoke<Snapshot>('clear_plugin_data', { id: item.id, scope: clearScope.value }))
    clearing.value = undefined
    emit('notice', clearScope.value === 'all' || clearScope.value === 'cache'
      ? '已处理所选范围；共享浏览器数据可能等待退出后删除，可在通用设置查看清理状态'
      : '所选数据范围已清理')
    await refresh()
  })
}
async function exportAll() {
  await act('export', async () => { const path = await invoke<string | null>('export_backup'); if (path) emit('notice', `备份已保存：${path}`) })
}
async function exportItem(item: PluginDataInfo) {
  await act(`export:${item.id}`, async () => {
    const path = await invoke<string | null>('export_plugin_data', { id: item.id, raw: !!item.issue || item.oversized })
    if (path) emit('notice', item.issue || item.oversized ? '原始数据已导出，此文件不能直接作为备份恢复' : `插件数据备份已保存：${path}`)
  })
}
onMounted(() => { void act('load', refresh) })
onBeforeUnmount(() => {
  disposed = true; revision += 1
  if (preview.value) void invoke('cancel_backup_restore', { token: preview.value.token }).catch(() => {})
})
</script>

<template>
  <section class="data-page">
    <div class="page-heading"><div><h1>数据与备份</h1><p>本地管理设置、插件 SDK 数据及原生文件。</p></div><button class="icon-button outlined" aria-label="刷新数据状态" title="刷新数据状态" :disabled="!!busy" @click="act('refresh', refresh)"><RotateCw :size="16" :class="{ spin: busy === 'refresh' }" /></button></div>
    <p v-if="error" class="plugin-inline-error" role="alert"><CircleAlert :size="15" />{{ error }}</p>
    <div v-if="warnings.length" class="data-warning" role="status"><strong>数据库已恢复，系统设置尚未全部应用</strong><p v-for="warning in warnings" :key="warning">{{ warning }}</p><button class="button secondary compact" :disabled="!!busy" @click="act('retry', async () => { warnings = await invoke<string[]>('retry_system_settings') })">重试应用系统设置</button></div>
    <div class="data-location"><span class="section-label">数据位置</span><code>{{ dataDir }}</code></div>
    <div class="data-backup-actions"><button class="button primary" :disabled="!!busy" @click="exportAll"><Download :size="15" />导出设置与 SDK 数据</button><button class="button secondary" :disabled="!!busy" @click="choose"><Upload :size="15" />从备份恢复</button></div>
    <p class="data-scope-note">备份为明文 JSON，包含所选设置与 SDK 数据。插件程序、授权、原生文件、浏览器缓存和运行中任务需分别管理。</p>
    <div class="filter-tabs" aria-label="数据筛选"><button :class="{ active: filter === 'all' }" @click="filter = 'all'">全部数据</button><button :class="{ active: filter === 'installed' }" @click="filter = 'installed'">已安装</button><button :class="{ active: filter === 'leftover' }" @click="filter = 'leftover'">卸载后保留</button></div>
    <div v-if="busy === 'load'" class="empty-state"><LoaderCircle class="spin" :size="24" /><p>正在读取数据状态…</p></div>
    <div v-else-if="!visible.length" class="empty-state"><HardDrive :size="25" /><p>此范围暂无插件数据</p></div>
    <div v-else class="plugin-data-list">
      <article v-for="item in visible" :key="item.id" class="plugin-data-card">
        <div class="plugin-data-heading"><div><h2>{{ item.name }} <span v-if="!item.installed" class="version-tag">未安装</span></h2><code>{{ item.id }}</code></div><div class="heading-actions"><button class="button ghost compact" :disabled="!!busy" @click="exportItem(item)"><Download :size="13" />{{ item.issue || item.oversized ? '导出原始数据' : '导出' }}</button><button class="icon-button danger-hover" :aria-label="`清理 ${item.name} 的数据`" title="选择清理范围" :disabled="!!busy" @click="clearing = item; clearScope = 'kv'"><Trash2 :size="15" /></button></div></div>
        <p class="data-usage">{{ item.keys }} / 1,000 项 · {{ bytes(item.bytes) }} / 16 MiB · 数据版本 {{ item.dataVersion }}<template v-if="item.targetVersion !== null"> / 程序目标 {{ item.targetVersion }}</template> · {{ item.historySnapshots }} 个关联快照</p>
        <p class="data-usage">文档附件与扩展记录：{{ item.platformKeys }} / 10,000 项 · {{ bytes(item.platformBytes) }} / 64 MiB</p>
        <p v-if="item.issue || item.oversized" class="session-list-error">{{ item.issue || '数据超过当前限额，可以导出原始数据、删除，或在兼容插件中缩减。' }}</p>
        <details v-if="item.nativeDataPresent || item.cachePresent"><summary>原生文件与缓存</summary><code>{{ item.nativeDataPath }}</code><p>此目录中的文件不属于 SDK 数据备份。</p></details>
      </article>
    </div>
    <section class="restore-points"><h2 class="section-label"><History :size="14" /> 恢复前检查点</h2><p class="data-scope-note">保留最近 3 次恢复前的数据，可将相同范围恢复到操作前。</p>
      <p v-if="!points.length" class="data-scope-note">暂无检查点</p>
      <article v-for="point in points" :key="point.id" class="restore-point"><div><strong>{{ time(point.createdAt) }}</strong><p>{{ describePoint(point) }}</p><p v-if="point.removedPluginIds.length" class="session-list-error">已删除且不能恢复：{{ point.removedPluginIds.map(name).join('、') }}</p></div><button class="button secondary compact" :disabled="!!busy || (!point.settings && !point.pins && !point.pluginIds.length)" @click="undo = point"><RotateCcw :size="13" />撤销此范围的恢复</button></article>
    </section>
  </section>
  <ModalDialog v-if="preview" title="选择恢复范围" :busy="!!busy" @close="cancelPreview">
    <p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p>
    <p class="modal-description">选择的插件数据会完整覆盖当前 SDK 数据，相关页面与原生任务将关闭。未选范围保持不变，提交前会保存检查点。</p>
    <label v-if="preview.hasSettings" class="data-option"><input v-model="restoreSettings" type="checkbox" :disabled="!!busy" /><span>应用设置（含主题、全局快捷键及开机启动偏好）</span></label>
    <p v-if="restoreSettings" class="modal-note">{{ preview.formatVersion >= 5 ? '恢复共享浏览器总开关会影响所有跟随默认策略的插件；已有界面关闭后生效。' : '旧格式备份保留本机的共享浏览器总开关和插件单独设置。' }}</p>
    <label v-if="preview.hasPins" class="data-option"><input v-model="restorePins" type="checkbox" :disabled="!!busy" /><span>首页固定项</span></label>
    <div class="restore-selection"><label v-for="item in preview.items" :key="item.id" class="data-option"><input v-model="selectedIds" type="checkbox" :value="item.id" :disabled="!!busy || !item.eligible" /><span><strong>{{ name(item.id) }}</strong><small>{{ item.keys }} 项 · {{ bytes(item.bytes) }} · 数据版本 {{ item.dataVersion }}{{ item.targetVersion === null ? ' · 未安装，不会自动安装程序' : ` · 程序目标 ${item.targetVersion}` }}</small><small v-if="item.reason" :class="{ 'session-list-error': !item.eligible }">{{ item.reason }}</small></span></label></div>
    <template #actions><button class="button secondary" :disabled="!!busy" @click="cancelPreview">取消</button><button class="button primary" :disabled="!!busy || !canRestore" @click="restore">{{ busy === 'restore' ? '正在恢复…' : '恢复所选范围' }}</button></template>
  </ModalDialog>
  <ModalDialog v-if="clearing" :title="`清理 ${clearing.name} 的数据`" :busy="!!busy" @close="clearing = undefined">
    <p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p>
    <p class="modal-description">此操作会关闭该插件所有页面并停止共享原生进程。请选择要删除的范围：</p>
    <label v-for="(description, scope) in scopeDescriptions" :key="scope" class="data-option"><input v-model="clearScope" type="radio" name="clear-scope" :value="scope" :disabled="!!busy" /><span>{{ description }}</span></label>
    <p class="modal-note">删除不能依靠未包含该范围的备份恢复；开发源码和受管目录之外的文件不在此操作范围。</p>
    <template #actions><button class="button secondary" :disabled="!!busy" @click="clearing = undefined">取消</button><button class="button danger" :disabled="!!busy" @click="clear">{{ busy === 'clear' ? '正在清理…' : '确认删除所选数据' }}</button></template>
  </ModalDialog>
  <ModalDialog v-if="undo" title="恢复到检查点" :busy="!!busy" @close="undo = undefined">
    <p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p>
    <p class="modal-description">将以下范围覆盖为 {{ time(undo.createdAt) }} 保存的数据：{{ describePoint(undo) }}。</p><p class="modal-note">相关插件页面和原生任务会关闭；当前数据会再保存为一个检查点。</p>
    <template #actions><button class="button secondary" :disabled="!!busy" @click="undo = undefined">取消</button><button class="button primary" :disabled="!!busy" @click="revert">确认恢复到检查点</button></template>
  </ModalDialog>
</template>
