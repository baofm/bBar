<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '../../../src/management'
import { AlertTriangle, Check, Copy, KeyRound, Plug, Power, RotateCw, Trash2 } from '@lucide/vue'
import ModalDialog from '../../../src/components/ModalDialog.vue'
import CommandIcon from '../../../src/components/CommandIcon.vue'
import type { PluginInfo } from '../../../src/types'

type Tool = { name: string; title: string; description: string; commandId: string; inputSchema: unknown; outputSchema?: unknown; enabled: boolean; fromManifest?: boolean }
type Entry = { pluginId: string; pluginName: string; runnable: boolean; available: boolean; tool: Tool }
type Status = { enabled: boolean; running: boolean; port: number; url: string; error: string | null; clients: number; activeRequests: string[] }
type Client = { id: string; name: string; path: string; section: string; detected: boolean; exists: boolean; configured: boolean }
type Connection = { configuration: { mcpServers: Record<string, { type: string; url: string; headers: Record<string,string> }> }; clients: Client[] }
defineProps<{ plugins: PluginInfo[] }>()
const emit = defineEmits<{ activity: [busy: boolean] }>()
const status = ref<Status>()
const tools = ref<Entry[]>([])
const port = ref(53335)
const busy = ref(false)
const error = ref('')
const notice = ref('')
const connection = ref<Connection>()
const rotateConfirm = ref(false)
let disposed = false
let refreshing = false
let timer: ReturnType<typeof setInterval> | undefined
const groups = computed(() => {
  const groups = new Map<string, { id: string; name: string; runnable: boolean; entries: Entry[] }>()
  for (const entry of tools.value) {
    if (!groups.has(entry.pluginId)) groups.set(entry.pluginId, { id: entry.pluginId, name: entry.pluginName, runnable: entry.runnable, entries: [] })
    groups.get(entry.pluginId)!.entries.push(entry)
  }
  return [...groups.values()]
})
const enabledTools = computed(() => tools.value.filter(entry => entry.available).length)
const enabledPlugins = computed(() => groups.value.filter(group => group.entries.some(entry => entry.available)).length)
const orderedClients = computed(() => {
  const list = connection.value?.clients ?? []
  return [...list].sort((a, b) => Number(b.configured) - Number(a.configured) || Number(b.detected) - Number(a.detected))
})
const maskedConfiguration = computed(() => {
  if (!connection.value) return ''
  const value: Connection['configuration'] = JSON.parse(JSON.stringify(connection.value.configuration))
  value.mcpServers.bbar!.headers.Authorization = 'Bearer <复制配置时包含完整密钥>'
  return JSON.stringify(value, null, 2)
})
async function refresh() {
  if (refreshing) return
  refreshing = true
  try {
    const [next, entries] = await Promise.all([invoke<Status>('get_mcp_status'), invoke<Entry[]>('get_tools')])
    if (disposed) return
    if (!status.value || next.running) port.value = next.port
    status.value = next; tools.value = entries
  } catch (reason) { if (!disposed) error.value = String(reason) }
  finally { refreshing = false }
}
async function act(operation: () => Promise<void>) {
  if (busy.value) return
  busy.value = true; error.value = ''; notice.value = ''; emit('activity', true)
  try { await operation(); await refresh() }
  catch (reason) { error.value = String(reason) }
  finally { busy.value = false; if (!disposed) emit('activity', false) }
}
async function setServer(enabled: boolean) {
  await act(async () => { status.value = await invoke<Status>('set_mcp_server', { enabled, port: port.value }); notice.value = enabled ? 'MCP 服务已开启，后续随 bBar 启动' : 'MCP 服务已关闭' })
}
async function savePort() {
  await act(async () => { status.value = await invoke<Status>('set_mcp_server', { enabled: false, port: port.value }); notice.value = '端口已保存，请同步更新 AI Agent 的连接配置' })
}
async function connectAgent() {
  await act(async () => { connection.value = await invoke<Connection>('get_mcp_connection'); rotateConfirm.value = false })
}
async function copyConfiguration() {
  await act(async () => { connection.value = await invoke<Connection>('get_mcp_connection'); await navigator.clipboard.writeText(JSON.stringify(connection.value.configuration, null, 2)); notice.value = status.value?.running ? '已复制含访问密钥的连接配置' : '已复制连接配置；请先开启本地 MCP 服务后再让客户端连接' })
}
async function rotate() {
  await act(async () => { await invoke('rotate_mcp_key'); connection.value = await invoke<Connection>('get_mcp_connection'); rotateConfirm.value = false; notice.value = '密钥已更新，旧连接已撤销，请重新配置 AI Agent' })
}
async function configureClient(id: string) {
  await act(async () => {
    const result = await invoke<{ name: string; path: string; backup: string | null }>('configure_mcp_client', { client: id })
    connection.value = await invoke<Connection>('get_mcp_connection')
    const suffix = status.value?.running
      ? '重启或重连客户端后生效。'
      : '请先点击上方“立即开启服务”，再重启或重连客户端。'
    notice.value = result.backup
      ? `已更新 ${result.name} 的 bBar 连接，${suffix}原配置备份：${result.backup}`
      : `已为 ${result.name} 创建 bBar 连接配置（${result.path}），${suffix}`
  })
}
async function removeClient(id: string) {
  await act(async () => {
    const result = await invoke<{ name: string; path: string; backup: string | null }>('remove_mcp_client', { client: id })
    connection.value = await invoke<Connection>('get_mcp_connection')
    notice.value = result.backup
      ? `已从 ${result.name} 移除 bBar 连接，重启客户端后生效。原配置备份：${result.backup}`
      : `已从 ${result.name} 移除 bBar 连接，重启客户端后生效。`
  })
}
onMounted(async () => { await refresh(); if (!disposed) timer = setInterval(() => { if (!busy.value && !document.hidden) void refresh() }, 3000) })
onBeforeUnmount(() => { disposed = true; clearInterval(timer); connection.value = undefined; emit('activity', false) })
</script>

<template>
  <section class="mcp-manager">
    <div class="page-heading"><div><h1>MCP 服务</h1><p>让 AI Agent 通过本机连接，调用你开放的插件工具。</p></div><button class="icon-button" aria-label="刷新 MCP 状态" :disabled="busy" @click="refresh"><RotateCw :size="16" /></button></div>
    <p v-if="error && !connection" class="plugin-inline-error" role="alert">{{ error }}</p>
    <p v-if="notice && !connection" class="mcp-notice" role="status"><Check :size="15" />{{ notice }}</p>
    <article class="mcp-card">
      <div class="mcp-heading"><Plug :size="21" /><strong>本地 MCP 服务</strong><button class="button secondary compact" :disabled="busy || !status" @click="connectAgent">连接 AI Agent</button><button class="switch" :class="{ checked: status?.enabled }" role="switch" :aria-checked="status?.enabled || false" aria-label="本地 MCP 服务总开关" :disabled="busy || !status" @click="setServer(!status?.enabled)"><span /></button></div>
      <p v-if="status?.running">运行中 · {{ status.url }}</p>
      <div v-else-if="status" class="mcp-start-guide" role="status">
        <AlertTriangle :size="16" class="mcp-guide-icon" />
        <div class="mcp-guide-body">
          <strong>本地 MCP 服务尚未开启</strong>
          <p>请先开启服务（监听 <code>{{ status.url }}</code>），再启动或重连 AI Agent，否则客户端会因无法连接端口而报错。</p>
        </div>
        <button class="button primary compact" :disabled="busy" @click="setServer(true)"><Power :size="14" />立即开启服务</button>
      </div>
      <p v-if="status?.error" class="plugin-inline-error">启动失败：{{ status.error }}。检查端口后可重新开启服务。</p>
      <p v-if="status?.running">{{ status.clients }} 个客户端会话 · {{ status.activeRequests.length }} 个进行中的调用</p>
      <details class="mcp-port"><summary>端口与启动设置</summary><form @submit.prevent="savePort"><label>本机端口<input v-model.number="port" type="number" min="1024" max="65535" required :disabled="busy || status?.running" /></label><button class="button secondary compact" :disabled="busy || status?.running">保存端口</button></form><p>启用状态会保存，下一次启动 bBar 时恢复。只监听 127.0.0.1，连接须携带访问密钥；修改端口前请停止服务。</p></details>
    </article>
    <p class="mcp-summary">已开放 {{ enabledPlugins }} 个插件，共 {{ enabledTools }} 个 AI Agent 可用工具</p>
    <p v-if="status && !groups.length" class="data-scope-note">暂无工具。支持 MCP 的插件可在 bbar.json 中声明 tools，或运行后通过 SDK 注册。</p>
    <article v-for="group in groups" :key="group.id" class="mcp-card">
      <div class="mcp-heading"><CommandIcon kind="plugin" :icon="plugins.find(plugin => plugin.id === group.id)?.icon" /><div class="mcp-plugin-name"><strong>{{ group.name }}</strong><p>{{ group.entries.filter(entry => entry.tool.enabled).length }} / {{ group.entries.length }} 个工具已开放</p></div><button class="switch" :class="{ checked: group.entries.every(entry => entry.tool.enabled) }" role="switch" :aria-checked="group.entries.every(entry => entry.tool.enabled)" :aria-label="`${group.name}全部工具开关`" :disabled="busy || !group.runnable" @click="act(async () => { await invoke('set_plugin_tools_enabled', { pluginId: group.id, enabled: !group.entries.every(entry => entry.tool.enabled) }) })"><span /></button></div>
      <p v-if="!group.runnable">插件已停用或不兼容，工具不会对外开放。</p>
      <details class="mcp-tools"><summary>查看工具与参数</summary>
        <section v-for="entry in group.entries" :key="entry.tool.name" class="mcp-tool">
          <div class="mcp-heading"><strong>{{ entry.tool.title }}</strong><button class="switch" :class="{ checked: entry.tool.enabled }" role="switch" :aria-checked="entry.tool.enabled" :aria-label="`${entry.tool.title}工具开关`" :disabled="busy || !group.runnable" @click="act(async () => { await invoke('set_tool_enabled', { pluginId: group.id, name: entry.tool.name, enabled: !entry.tool.enabled }) })"><span /></button></div>
          <code>{{ entry.tool.name }}</code><p>{{ entry.tool.description }}</p><p>{{ entry.tool.fromManifest ? '静态声明 · 无需预先打开插件' : '运行时注册' }}</p>
          <p v-if="entry.tool.enabled && !entry.available">已批准，但插件或对应指令不可用，当前不会对外开放。</p>
          <details><summary>输入与输出 Schema</summary><pre>{{ JSON.stringify({ inputSchema: entry.tool.inputSchema, outputSchema: entry.tool.outputSchema }, null, 2) }}</pre></details>
        </section>
      </details>
    </article>
  </section>
  <ModalDialog v-if="connection" title="连接 AI Agent" :busy="busy" @close="connection = undefined">
    <div class="mcp-connection">
      <div v-if="!status?.running" class="mcp-start-guide" role="alert">
        <AlertTriangle :size="16" class="mcp-guide-icon" />
        <div class="mcp-guide-body">
          <strong>本地 MCP 服务尚未开启</strong>
          <p>建议先开启服务再写入配置并重启客户端，否则客户端首次连接会报错（ECONNREFUSED）并可能缓存失败状态。</p>
        </div>
        <button class="button primary compact" :disabled="busy" @click="setServer(true)"><Power :size="14" />立即开启服务</button>
      </div>
      <p class="modal-description">可直接对下方任意 AI Agent 一键写入或移除配置（未安装时也会自动创建目录和配置文件），或复制通用 JSON 手动添加。</p>
      <pre>{{ maskedConfiguration }}</pre><div class="mcp-actions"><button class="button primary compact" :disabled="busy" @click="copyConfiguration"><Copy :size="14" />复制连接配置</button><button class="button ghost compact" :disabled="busy" @click="rotateConfirm = !rotateConfirm"><KeyRound :size="14" />重新生成密钥</button></div>
      <div v-if="rotateConfirm" class="mcp-rotation"><p>更新会取消正在执行的工具调用，并使旧配置失效。</p><button class="button secondary compact" :disabled="busy" @click="rotate">确认更新密钥</button></div>
      <article v-for="client in orderedClients" :key="client.id" class="mcp-card mcp-client-card">
        <div class="mcp-client-header">
          <div class="mcp-client-title">
            <strong>{{ client.name }}</strong>
            <span v-if="client.configured" class="mcp-client-badge">已配置</span>
            <span v-else-if="!client.detected" class="mcp-client-badge muted">未检测到目录</span>
          </div>
          <div class="mcp-client-actions">
            <button v-if="client.configured" class="button ghost compact danger-hover" :disabled="busy" @click="removeClient(client.id)"><Trash2 :size="13" />移除配置</button>
            <button class="button secondary compact" :disabled="busy" @click="configureClient(client.id)">{{ client.configured ? '更新配置' : '一键配置' }}</button>
          </div>
        </div>
        <p class="mcp-client-path">{{ client.path }}</p>
        <p>{{ client.exists ? `仅更新 ${client.section}，修改前自动备份原配置。` : `将自动创建目录和配置文件并写入 ${client.section}。` }}</p>
      </article>
      <p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p><p v-if="notice" class="mcp-notice" role="status">{{ notice }}</p>
    </div>
    <template #actions><button class="button secondary" :disabled="busy" @click="connection = undefined">完成</button></template>
  </ModalDialog>
</template>

<style scoped>
.mcp-card { padding: 18px; margin: 14px 0; border: 1px solid var(--line-soft); border-radius: 10px; background: var(--surface-card); }
.mcp-heading { display: flex; align-items: center; gap: 12px; }.mcp-heading>strong,.mcp-plugin-name { flex: 1; min-width: 0; }.mcp-heading strong { font-size: 14px; }.mcp-heading .switch { flex-shrink: 0; }
.mcp-card p,.mcp-summary,.mcp-card details,.mcp-connection p { font-size: 12px; color: var(--muted); line-height: 1.8; margin: 9px 0 0; overflow-wrap: anywhere; }.mcp-plugin-name p { margin: 2px 0 0; }.mcp-card summary { cursor: pointer; }
.mcp-start-guide { display: flex; align-items: center; gap: 12px; margin-top: 12px; padding: 12px 14px; border-radius: 8px; border: 1px solid color-mix(in srgb, var(--accent) 45%, var(--line-soft)); background: color-mix(in srgb, var(--accent) 10%, var(--surface-inset)); }
.mcp-connection .mcp-start-guide { margin: 0 0 12px; }
.mcp-guide-icon { flex-shrink: 0; color: var(--accent); }
.mcp-guide-body { flex: 1; min-width: 0; }
.mcp-guide-body strong { display: block; font-size: 13px; color: var(--text); }
.mcp-guide-body p { margin: 2px 0 0; font-size: 12px; color: var(--muted); line-height: 1.6; }
.mcp-start-guide button { flex-shrink: 0; }
.mcp-port form { display: flex; align-items: end; gap: 12px; margin-top: 12px; }.mcp-port label { display: grid; gap: 6px; }.mcp-port input { width: 130px; padding: 7px 10px; border-radius: 6px; border: 1px solid var(--line-soft); color: var(--text); background: var(--surface-inset); }
.mcp-tool { padding: 14px 0; border-top: 1px solid var(--line-soft); margin-top: 12px; }.mcp-tool code { display: block; font-size: 11px; color: var(--subtle); margin-top: 6px; }
.mcp-manager pre,.mcp-connection pre { white-space: pre-wrap; overflow-wrap: anywhere; font-size: 11px; line-height: 1.7; padding: 14px; border-radius: 8px; background: var(--surface-inset); user-select: text; max-height: 250px; overflow: auto; }
.mcp-actions { display: flex; flex-wrap: wrap; gap: 8px; margin: 14px 0; }.mcp-notice { display: flex; align-items: center; gap: 8px; color: var(--accent); overflow-wrap: anywhere; font-size: 12px; }.mcp-rotation { padding: 10px; border: 1px solid var(--line-soft); border-radius: 8px; }.mcp-rotation button { margin-top: 8px; }
.mcp-client-card { padding: 14px 16px; margin: 10px 0; }
.mcp-client-header { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
.mcp-client-title { display: flex; align-items: center; gap: 8px; min-width: 0; flex-wrap: wrap; }
.mcp-client-title strong { font-size: 13px; }
.mcp-client-actions { display: flex; align-items: center; gap: 8px; flex-shrink: 0; }
.mcp-client-badge { font-size: 11px; padding: 1px 7px; border-radius: 999px; background: var(--surface-inset); color: var(--accent); border: 1px solid var(--line-soft); }
.mcp-client-badge.muted { color: var(--subtle); }
.mcp-client-path { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 11px; }
</style>
