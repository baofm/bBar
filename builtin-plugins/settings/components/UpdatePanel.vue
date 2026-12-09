<script setup lang="ts">
import { hostPlatform } from '../../../src/platform'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { invoke } from '../../../src/management'
import { listen, type UnlistenFn } from '../../../src/management'
import { Download, KeyRound, LoaderCircle, RefreshCw, X } from '@lucide/vue'

type Progress = { phase: string; downloaded: number; total: number; error: string | null }
type Release = { version: string; notes: string; publishedAt: string | null; prerelease: boolean; size: number }
type UpdateView = { currentVersion: string; repository: string; includePrerelease: boolean; hasToken: boolean; release: Release | null; progress: Progress }
const props = defineProps<{ checkRequested: boolean }>()
const emit = defineEmits<{ checkHandled: [] }>()
const ready = ref(false)
const state = ref<UpdateView>()
const tokenDraft = ref('')
const saving = ref(false)
const error = ref('')
const notice = ref('')
let disposed = false
let unlisten: UnlistenFn | undefined
const active = computed(() => ['checking', 'downloading', 'verifying', 'installing'].includes(state.value?.progress.phase ?? ''))
const downloading = computed(() => ['downloading', 'verifying'].includes(state.value?.progress.phase ?? ''))
const installing = computed(() => state.value?.progress.phase === 'installing')
const locked = computed(() => saving.value || active.value)
const statusText = computed(() => ({
  idle: '点击检查更新，获取可用的新版本。', checking: '正在检查 GitHub Releases…', current: '当前更新渠道中没有比此版本更新的可用版本。',
  available: '发现新版本，可以下载并安装。', downloading: '正在下载更新，完成并验证后将自动安装重启…', verifying: '正在验证更新，验证通过后自动安装…',
  installing: '验证通过，正在安装更新，完成后自动重新打开 bBar…', error: '此次检查未完成，请根据提示重试。',
})[state.value?.progress.phase ?? 'idle'])

function size(bytes: number) { return bytes < 1024 * 1024 ? `${(bytes / 1024).toFixed(0)} KiB` : `${(bytes / (1024 * 1024)).toFixed(1)} MiB` }
async function refresh() {
  const value = await invoke<UpdateView>('get_app_update_state')
  if (!disposed) state.value = value
}
async function run(command: 'check_app_update' | 'download_app_update') {
  if (locked.value) return
  error.value = ''; notice.value = ''
  if (state.value) state.value.progress.phase = command === 'check_app_update' ? 'checking' : 'downloading'
  try {
    const value = await invoke<UpdateView>(command)
    if (!disposed) state.value = value
  } catch (reason) { if (!disposed) { error.value = String(reason); await refresh() } }
}
async function configure(includePrerelease: boolean, accessToken: string | null = null, removeToken = false) {
  if (locked.value) return
  saving.value = true; error.value = ''; notice.value = ''
  try {
    const value = await invoke<UpdateView>('set_app_update_options', { includePrerelease, accessToken, removeToken })
    if (!disposed) { state.value = value; notice.value = accessToken ? '访问令牌已保存在此设备的系统凭据中。' : removeToken ? '已清除访问令牌。' : '更新渠道已修改。' }
  } catch (reason) { if (!disposed) error.value = String(reason) }
  finally { tokenDraft.value = ''; saving.value = false }
}
async function cancel() {
  try { await invoke('cancel_app_update') }
  catch (reason) { error.value = String(reason) }
}
watch([() => props.checkRequested, ready, saving], ([requested, initialized, configuring]) => {
  if (!requested || !initialized || configuring) return
  emit('checkHandled')
  if (hostPlatform.value?.updater) void run('check_app_update').catch(reason => { if (!disposed) error.value = String(reason) })
})
onMounted(async () => {
  if (!hostPlatform.value?.updater) { ready.value = true; return }
  try {
    const stop = await listen<Progress>('app-update-progress', event => {
      if (disposed) return
      if (state.value) state.value.progress = event.payload
      if (['available', 'current', 'error'].includes(event.payload.phase)) {
        void refresh().catch(reason => { if (!disposed) error.value = String(reason) })
      }
    })
    if (disposed) { stop(); return }
    unlisten = stop
    await refresh()
    if (!disposed) ready.value = true
  } catch (reason) { if (!disposed) error.value = String(reason) }
})
onBeforeUnmount(() => { disposed = true; tokenDraft.value = ''; unlisten?.() })
</script>

<template>
  <section class="updates-page">
    <div class="page-heading"><div><h1>应用更新</h1><p>从 bBar 的 GitHub Releases 获取更新，保留现有设置与插件数据。</p></div></div>
    <p v-if="error || state?.progress.error" class="inline-notice warning" role="alert">{{ error || state?.progress.error }}</p>
    <p v-if="notice" class="update-notice" role="status">{{ notice }}</p>
    <p v-if="!hostPlatform?.updater" class="inline-notice">当前平台的应用内更新尚未开放，请从项目 Releases 获取安装包。</p>
    <div v-if="state" class="settings-section">
      <div class="settings-card update-overview">
        <div class="update-heading"><div><strong>bBar {{ state.currentVersion }}</strong><p>{{ hostPlatform?.label }} · {{ state.repository }}</p></div><button class="button secondary compact" :disabled="locked" @click="run('check_app_update')"><LoaderCircle v-if="state.progress.phase === 'checking'" class="spin" :size="14" /><RefreshCw v-else :size="14" />检查更新</button></div>
        <p class="update-status" role="status">{{ statusText }}</p>
        <div class="setting-row">
          <div class="setting-copy"><span>接收预发布版本</span><p>开启后可以获取 Alpha、Beta 和 RC 版本。</p></div>
          <button class="switch" :class="{ checked: state.includePrerelease }" :disabled="locked" role="switch" :aria-checked="state.includePrerelease" aria-label="接收预发布版本" @click="configure(!state.includePrerelease)"><span /></button>
        </div>
      </div>
      <article v-if="state.release" class="settings-card update-release">
        <div class="update-heading"><div><h2>{{ state.release.version }} <span v-if="state.release.prerelease" class="update-tag">预发布</span></h2><p>{{ state.release.publishedAt ? new Date(state.release.publishedAt).toLocaleString() : '新版本' }} · {{ size(state.release.size) }}</p></div>
          <button v-if="installing" class="button primary compact" disabled><LoaderCircle class="spin" :size="14" />正在安装…</button>
          <button v-else-if="!downloading" class="button primary compact" :disabled="locked" @click="run('download_app_update')"><Download :size="14" />下载并安装</button>
          <button v-if="downloading" class="button secondary compact" @click="cancel"><X :size="14" />取消下载</button>
        </div>
        <p class="update-install-hint">下载完成并验证后会自动安装、重启 bBar。请先保存插件中正在编辑的内容。</p>
        <div v-if="downloading || installing" class="update-progress"><progress :value="state.progress.downloaded" :max="state.progress.total || 1" aria-label="更新下载进度" /><span>{{ size(state.progress.downloaded) }} / {{ size(state.progress.total) }}</span></div>
        <pre class="update-notes">{{ state.release.notes || '此版本未填写更新说明。' }}</pre>
      </article>
      <div class="settings-card update-access">
        <h2><KeyRound :size="16" />GitHub 访问凭据</h2>
        <p>公开仓库 <strong>{{ state.repository }}</strong> 的 Releases 无需令牌即可检查与下载；如遇请求频率限制或访问私有仓库，可为 <strong>{{ state.repository }}</strong> 配置 <strong>Contents: Read-only</strong> 访问令牌。</p>
        <p class="update-token-status">{{ state.hasToken ? '此设备已配置令牌。已保存的内容不会回显。' : '此设备尚未配置令牌；当前公开更新源可直接访问。' }}</p>
        <form class="update-token-form" @submit.prevent="configure(state.includePrerelease, tokenDraft)">
          <input v-model="tokenDraft" type="password" autocomplete="off" spellcheck="false" aria-label="GitHub 只读访问令牌" placeholder="输入只读访问令牌" :disabled="locked" />
          <button class="button secondary compact" type="submit" :disabled="locked || !tokenDraft.trim()">{{ state.hasToken ? '替换令牌' : '保存令牌' }}</button>
          <button v-if="state.hasToken" class="text-button" type="button" :disabled="locked" @click="configure(state.includePrerelease, null, true)">清除</button>
        </form>
      </div>
    </div>
    <div v-else-if="!error" class="loading-state"><LoaderCircle class="spin" :size="20" /><span>正在读取更新设置…</span></div>
  </section>
</template>

<style scoped>
.update-overview, .update-release, .update-access { padding: 18px 20px; margin-bottom: 16px; }
.update-heading { display: flex; align-items: center; justify-content: space-between; gap: 16px; }
.update-heading strong { font-size: 17px; font-weight: 600; }
.update-heading h2, .update-access h2 { font-size: 14px; font-weight: 600; display: flex; align-items: center; gap: 8px; }
.update-heading p, .update-access p, .update-status { color: var(--muted); font-size: 12px; line-height: 1.7; margin-top: 7px; }
.update-status { margin: 15px 0 4px; }
.update-install-hint { margin-top: 14px; color: var(--muted); font-size: 12px; line-height: 1.7; }
.update-overview .setting-row { padding: 14px 0 0; margin-top: 12px; border-top: 1px solid var(--line-soft); }
.update-tag { color: var(--accent); background: var(--accent-soft); border-radius: 5px; padding: 2px 6px; font-size: 10px; font-weight: 400; }
.update-notes { white-space: pre-wrap; overflow-wrap: anywhere; font: inherit; font-size: 12px; line-height: 1.9; user-select: text; color: var(--muted); border-top: 1px solid var(--line-soft); padding-top: 14px; margin-top: 16px; }
.update-progress { display: flex; align-items: center; gap: 14px; margin-top: 16px; color: var(--subtle); font-size: 11px; }
.update-progress progress { flex: 1; min-width: 0; height: 7px; accent-color: var(--accent); }
.update-token-form { display: flex; gap: 8px; margin-top: 14px; }
.update-token-form input { flex: 1; min-width: 0; border: 1px solid var(--line); background: var(--surface-inset); border-radius: 7px; padding: 9px 11px; color: var(--text); font: inherit; }
.update-token-status { color: var(--subtle) !important; }
.update-notice { margin-bottom: 12px; color: var(--accent); font-size: 12px; }
</style>
