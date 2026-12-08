<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import { invoke } from '../../../src/management'
import { Check, LoaderCircle, Plus, RotateCw, Square, Trash2 } from '@lucide/vue'
import ModalDialog from '../../../src/components/ModalDialog.vue'
import ScheduleManager from './ScheduleManager.vue'
import PageSurface from '../../../src/components/PageSurface.vue'
import McpManager from './McpManager.vue'
import NodeRuntimeSettings from '../../../src/components/NodeRuntimeSettings.vue'
import type { PluginInfo } from '../../../src/types'

type Provider = { id: string; name: string; baseUrl: string; model: string }
type MediaJob = { id: string; pluginId: string; token: string; state: string; progress: number; message: string; output: string }
type MediaConfiguration = { path: string | null; version: string | null; available: boolean }
type DirectoryGrant = { pluginId: string; pluginName: string; grant: { id: string; name: string; path: string } }
const props = defineProps<{ plugins: PluginInfo[] }>()
const emit = defineEmits<{ activity: [busy: boolean] }>()
const tab = ref<'schedules' | 'node' | 'media' | 'ai' | 'tools' | 'directories'>('schedules')
const busy = ref(false)
const error = ref('')
const refreshError = ref('')
const refreshing = ref(false)
const loaded = ref(false)
const notice = ref('')
const media = ref<MediaJob[]>([])
const mediaPath = ref('')
const mediaConfiguration = ref<MediaConfiguration>({ path: null, version: null, available: false })
const providers = ref<Provider[]>([])
const editingProvider = ref<(Provider & { token: string })>()
const editingProviderId = ref<string>()
const removingProvider = ref<Provider>()
const directories = ref<DirectoryGrant[]>([])
const revokingDirectory = ref<DirectoryGrant>()
let disposed = false
let revision = 0
const pluginName = (id: string) => props.plugins.find(plugin => plugin.id === id)?.name ?? id
const jobStates: Record<string, string> = { running: '运行中', completed: '已完成', cancelled: '已取消', failed: '失败' }
async function refresh() {
  const active = tab.value
  if (disposed || (active !== 'media' && active !== 'ai' && active !== 'directories')) return
  refreshing.value = true
  const request = ++revision
  try {
    if (active === 'media') {
      const [jobs, config] = await Promise.all([invoke<MediaJob[]>('get_media_jobs'), invoke<MediaConfiguration>('get_media_configuration')])
      if (request !== revision) return
      media.value = jobs
      if (mediaPath.value === (mediaConfiguration.value.path ?? '')) mediaPath.value = config.path ?? ''
      mediaConfiguration.value = config
    } else if (active === 'ai') {
      const result = await invoke<Provider[]>('get_ai_providers')
      if (request !== revision) return
      providers.value = result
    } else {
      const result = await invoke<DirectoryGrant[]>('get_directory_grants')
      if (request !== revision) return
      directories.value = result
    }
    loaded.value = true
    refreshError.value = ''
  } catch (reason) { if (!disposed && request === revision) refreshError.value = String(reason) }
  finally { if (!disposed && request === revision) refreshing.value = false }
}
async function act(operation: () => Promise<void>) {
  if (busy.value) return
  busy.value = true; error.value = ''; notice.value = ''; emit('activity', true)
  try { await operation(); await refresh() }
  catch (reason) { error.value = String(reason) }
  finally { busy.value = false; if (!disposed) emit('activity', false) }
}
async function configureMedia() {
  await act(async () => { const result = await invoke<{ path: string; version: string }>('configure_media', { path: mediaPath.value.trim() }); notice.value = `已验证媒体工具：${result.version}` })
}
function editProvider(provider?: Provider) {
  error.value = ''
  editingProviderId.value = provider?.id
  editingProvider.value = provider ? { ...provider, token: '' } : { id: '', name: '', baseUrl: '', model: '', token: '' }
}
async function saveProvider() {
  if (!editingProvider.value) return
  const { token, ...draft } = editingProvider.value
  const configuration = { id: editingProviderId.value ?? draft.id.trim(), name: draft.name.trim(), baseUrl: draft.baseUrl.trim(), model: draft.model.trim() }
  if (!editingProviderId.value && providers.value.some(provider => provider.id === configuration.id)) { error.value = '此服务 ID 已存在，请使用其他 ID 或编辑已有服务'; return }
  await act(async () => { await invoke('save_ai_provider', { configuration, token: token || null }); editingProvider.value = undefined; notice.value = 'AI 服务已保存' })
}
async function removeProvider() {
  if (!removingProvider.value) return
  const id = removingProvider.value.id
  await act(async () => { await invoke('remove_ai_provider', { id }); removingProvider.value = undefined })
}
watch(tab, (active, _, onCleanup) => {
  loaded.value = false
  refreshing.value = false
  refreshError.value = ''
  if (active !== 'media' && active !== 'ai' && active !== 'directories') return
  void refresh()
  const timer = setInterval(() => {
    if (!busy.value && !refreshing.value && !document.hidden) void refresh()
  }, 3000)
  onCleanup(() => {
    clearInterval(timer)
    revision += 1
  })
}, { immediate: true })
onBeforeUnmount(() => { disposed = true; editingProvider.value = undefined; emit('activity', false) })
</script>

<template>
  <section class="extension-services">
    <div class="service-tabs" aria-label="扩展服务"><button v-for="(label, id) in { schedules: '自动任务', node: 'Node.js', media: '媒体处理', ai: 'AI 服务', tools: '工具与 MCP', directories: '目录授权' }" :key="id" :class="{ active: tab === id }" :disabled="busy" @click="tab = id as typeof tab">{{ label }}</button></div>
    <p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p><p v-if="notice" class="service-notice" role="status"><Check :size="14" />{{ notice }}</p>
    <p v-if="refreshError" class="plugin-inline-error" role="alert">{{ refreshError }}<button class="button ghost compact" :disabled="refreshing" @click="refresh">重试</button></p>
    <p v-if="!loaded && refreshing" class="service-notice" role="status"><LoaderCircle :size="14" class="spin" />正在读取扩展服务状态…</p>
    <PageSurface :page-key="tab" :page-order="['schedules', 'node', 'media', 'ai', 'tools', 'directories']" :appear="false">
    <ScheduleManager v-if="tab === 'schedules'" @activity="active => { busy = active; emit('activity', active) }" />
    <NodeRuntimeSettings v-else-if="tab === 'node'" @activity="active => { busy = active; emit('activity', active) }" />
    <section v-else-if="tab === 'media'"><div class="page-heading"><div><h1>媒体处理</h1><p>配置本机 FFmpeg，查看和停止插件的转换任务。</p></div><button class="icon-button" aria-label="刷新媒体任务" :disabled="busy" @click="refresh"><RotateCw :size="16" /></button></div>
      <form class="service-form" @submit.prevent="configureMedia"><label>FFmpeg 程序路径<input v-model="mediaPath" placeholder="FFmpeg 可执行程序的完整路径" :disabled="busy" required /></label><button class="button secondary compact" :disabled="busy">验证并保存</button></form>
      <p v-if="loaded" class="data-scope-note" role="status"><strong>{{ mediaConfiguration.available ? '媒体工具已可用' : mediaConfiguration.path ? '已配置的程序当前不可用，请检查路径' : '尚未配置媒体工具' }}</strong><br v-if="mediaConfiguration.version" /><span v-if="mediaConfiguration.version">{{ mediaConfiguration.version }}</span></p>
      <p v-if="!media.length" class="data-scope-note">暂无媒体任务。支持媒体处理的插件启动任务后会在这里显示。</p>
      <article v-for="job in media" :key="job.id" class="service-card"><div class="service-heading"><strong>{{ pluginName(job.pluginId) }}</strong><span>{{ jobStates[job.state] ?? job.state }}</span><button v-if="job.state === 'running'" class="button ghost compact" :disabled="busy" @click="act(async () => { await invoke('stop_media_job', { id: job.id }) })"><Square :size="12" />停止</button></div><p>{{ job.message || '等待处理状态' }}</p><progress :value="job.progress" max="1" aria-label="媒体处理进度" /><code>{{ job.output }}</code></article>
    </section>
    <section v-else-if="tab === 'ai'"><div class="page-heading"><div><h1>AI 服务</h1><p>配置可供获准插件使用的模型服务。</p></div><button class="button primary compact" :disabled="busy" @click="editProvider()"><Plus :size="14" />添加服务</button></div>
      <p v-if="!providers.length" class="data-scope-note">尚未配置 AI 服务。</p><article v-for="provider in providers" :key="provider.id" class="service-card"><div class="service-heading"><strong>{{ provider.name }}</strong><span>{{ provider.model }}</span><button class="button ghost compact" :disabled="busy" @click="editProvider(provider)">编辑</button><button class="icon-button danger-hover" :aria-label="`删除 ${provider.name}`" :disabled="busy" @click="removingProvider = provider"><Trash2 :size="15" /></button></div><code>{{ provider.baseUrl }}</code></article>
    </section>
    <McpManager v-else-if="tab === 'tools'" :plugins="plugins" @activity="active => { busy = active; emit('activity', active) }" />
    <section v-else><div class="page-heading"><div><h1>目录授权</h1><p>查看插件可持续访问的目录，并随时撤销授权。</p></div></div><p v-if="!directories.length" class="data-scope-note">暂无持久目录授权。</p><article v-for="entry in directories" :key="`${entry.pluginId}:${entry.grant.id}`" class="service-card"><div class="service-heading"><strong>{{ entry.grant.name }}</strong><span>{{ entry.pluginName }}</span><button class="button ghost compact danger-hover" :disabled="busy" @click="revokingDirectory = entry">撤销授权</button></div><code>{{ entry.grant.path }}</code></article></section>
    </PageSurface>
  </section>
  <ModalDialog v-if="editingProvider" title="配置 AI 服务" :busy="busy" @close="editingProvider = undefined"><form id="provider-editor" class="service-form service-provider-form" @submit.prevent="saveProvider"><label>服务 ID<input v-model="editingProvider.id" required pattern="[A-Za-z0-9._-]+" :disabled="busy || !!editingProviderId" /></label><label>显示名称<input v-model="editingProvider.name" required :disabled="busy" /></label><label>API 基础地址<input v-model="editingProvider.baseUrl" type="url" required placeholder="https://服务域名/v1" :disabled="busy" /></label><label>模型名称<input v-model="editingProvider.model" required :disabled="busy" /></label><label>访问密钥<input v-model="editingProvider.token" type="password" autocomplete="new-password" placeholder="留空保留已有密钥" :disabled="busy" /></label><p class="modal-note">密钥保存在系统凭据库，插件通过宿主调用服务。</p></form><p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p><template #actions><button class="button secondary" :disabled="busy" @click="editingProvider = undefined">取消</button><button class="button primary" form="provider-editor" type="submit" :disabled="busy">保存服务</button></template></ModalDialog>
  <ModalDialog v-if="removingProvider" title="删除 AI 服务" :busy="busy" @close="removingProvider = undefined"><p class="modal-description">删除“{{ removingProvider.name }}”的服务配置。</p><p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p><template #actions><button class="button secondary" :disabled="busy" @click="removingProvider = undefined">取消</button><button class="button danger" :disabled="busy" @click="removeProvider">删除服务</button></template></ModalDialog>
  <ModalDialog v-if="revokingDirectory" title="撤销目录授权" :busy="busy" @close="revokingDirectory = undefined"><p class="modal-description">撤销 {{ revokingDirectory.pluginName }} 对“{{ revokingDirectory.grant.name }}”的授权。该插件当前实例将关闭，释放已有目录句柄。</p><p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p><template #actions><button class="button secondary" :disabled="busy" @click="revokingDirectory = undefined">取消</button><button class="button danger" :disabled="busy" @click="act(async () => { if (revokingDirectory) { await invoke('revoke_directory_grant', { pluginId: revokingDirectory.pluginId, id: revokingDirectory.grant.id }); revokingDirectory = undefined } })">撤销授权</button></template></ModalDialog>
</template>

<style scoped>
.service-tabs { display: flex; gap: 6px; margin-bottom: 24px; border-bottom: 1px solid var(--line-soft); padding-bottom: 10px; }.service-tabs button { background: transparent; color: var(--subtle); padding: 8px 12px; border: 0; border-radius: 6px; font: inherit; cursor: pointer; }.service-tabs button.active { background: var(--accent-soft); color: var(--accent); }.service-form { display: flex; align-items: end; gap: 12px; margin-bottom: 18px; }.service-form label { display: flex; flex: 1; flex-direction: column; gap: 8px; min-width: 0; font-size: 11px; color: var(--muted); }.service-form input { min-width: 0; width: 100%; background: var(--surface-inset); color: var(--text); border: 1px solid var(--line-soft); border-radius: 6px; padding: 9px; font: inherit; }.service-provider-form { display: grid; gap: 14px; }.service-card { margin-top: 12px; padding: 16px; border: 1px solid var(--line-soft); border-radius: 8px; background: var(--surface-card); }.service-heading { display: flex; align-items: center; gap: 10px; }.service-heading strong { font-size: 13px; }.service-heading>span { flex: 1; font-size: 11px; color: var(--subtle); }.service-card p, .service-card details { font-size: 11px; line-height: 1.8; margin-top: 8px; color: var(--muted); }.service-card code { display: block; margin-top: 10px; font-size: 10px; color: var(--subtle); overflow-wrap: anywhere; }.service-card pre { white-space: pre-wrap; overflow-wrap: anywhere; font-size: 10px; max-height: 220px; overflow: auto; }.service-card progress { width: 100%; margin: 8px 0; }.service-notice { display: flex; gap: 7px; align-items: center; margin-bottom: 16px; font-size: 11px; color: var(--accent); }
</style>
