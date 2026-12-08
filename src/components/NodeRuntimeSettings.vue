<script setup lang="ts">
import { hostPlatform, isMac } from '../platform'
import { onBeforeUnmount, ref, watch } from 'vue'
import { Download, FolderOpen, LoaderCircle, RotateCw } from '@lucide/vue'
import { invoke } from '../management'

type Configuration = {
  configuredPath: string | null; inheritedPath: string | null; required: string | null
  available: boolean; message: string
  runtime: { path: string; version: string; arch: string } | null
}
const props = defineProps<{ pluginId?: string; resume?: boolean; disabled?: boolean }>()
const emit = defineEmits<{ ready: []; activity: [busy: boolean] }>()
const configuration = ref<Configuration>()
const path = ref('')
const busy = ref(false)
const error = ref('')
let revision = 0
let disposed = false
async function action(command: string, args: Record<string, unknown> = {}, continueAfter = false) {
  if (busy.value || props.disabled) return
  const request = ++revision
  busy.value = true; error.value = ''; emit('activity', true)
  try {
    const result = await invoke<Configuration | null>(command, { pluginId: props.pluginId ?? null, ...args })
    if (disposed || request !== revision) return
    if (result) { configuration.value = result; path.value = result.configuredPath ?? '' }
    if (continueAfter && result?.available && props.resume) emit('ready')
  } catch (cause) {
    if (!disposed && request === revision) error.value = String(cause)
  } finally {
    if (!disposed && request === revision) { busy.value = false; emit('activity', false) }
  }
}
watch(() => props.pluginId, () => { configuration.value = undefined; path.value = ''; void action('get_node_runtime') }, { immediate: true })
onBeforeUnmount(() => { disposed = true; revision++; emit('activity', false) })
</script>

<template>
  <section class="node-runtime-settings" aria-label="Node.js 运行环境" :aria-busy="busy">
    <h2 v-if="!resume">Node.js 运行环境</h2>
    <p>{{ pluginId ? '为此插件选择兼容的 Node.js；留空时使用全局配置或自动检测。' : '需要 Node.js 的插件使用本机运行环境，bBar 不附带 Node.js。' }}</p>
    <p v-if="configuration?.required">插件要求：<strong>{{ configuration.required }}</strong></p>
    <p v-if="configuration" :class="{ 'node-runtime-warning': !configuration.available }" role="status">{{ configuration.message }}<template v-if="configuration.runtime"><br />当前版本：{{ configuration.runtime.version }} · {{ configuration.runtime.arch }}<br /><span class="node-runtime-path">{{ configuration.runtime.path }}</span></template></p>
    <p v-else-if="busy" role="status"><LoaderCircle class="spin" :size="14" /> 正在检测 Node.js…</p>
    <form @submit.prevent="action('configure_node_runtime', { path: path.trim() || null }, true)">
      <label>{{ pluginId ? '此插件的程序路径' : '全局程序路径' }}<input v-model="path" aria-label="Node.js 程序路径" :placeholder="isMac ? '留空自动检测，或填写 node 的完整路径' : '留空自动检测，或填写 node.exe 的完整路径'" :disabled="busy || disabled" spellcheck="false" /></label>
      <button class="button secondary compact" :disabled="busy || disabled">验证并保存</button>
    </form>
    <div class="node-runtime-actions">
      <button class="button secondary compact" :disabled="busy || disabled" @click="action('choose_node_runtime', {}, true)"><FolderOpen :size="14" />选择已有程序</button>
      <button class="button secondary compact" :disabled="busy || disabled" @click="action('get_node_runtime', {}, true)"><RotateCw :size="14" />{{ resume ? '重新检测并继续' : '重新检测' }}</button>
      <button class="button ghost compact" :disabled="busy || disabled" @click="action('open_node_download')"><Download :size="14" />前往官网下载</button>
    </div>
    <p v-if="error" class="node-runtime-warning" role="alert">{{ error }}</p>
    <p class="node-runtime-note">请安装 {{ hostPlatform?.label }} 的 Node.js 22 或更高版本，并满足插件声明的版本范围。修改路径后，已运行的后台会在停止并重新启动后使用新配置。</p>
  </section>
</template>

<style scoped>
.node-runtime-settings { width: 100%; max-width: 640px; text-align: left; }
h2 { font-size: 14px; margin: 0 0 10px; }
p { font-size: 12px; line-height: 1.7; color: var(--muted); margin: 10px 0; overflow-wrap: anywhere; }
strong { color: var(--text); }
form { display: flex; align-items: end; gap: 10px; margin: 14px 0; }
label { display: flex; flex: 1; min-width: 0; flex-direction: column; gap: 7px; color: var(--muted); font-size: 12px; }
input { width: 100%; min-width: 0; padding: 9px 10px; border: 1px solid var(--line); border-radius: 7px; background: var(--surface-inset); color: var(--text); font: inherit; }
.node-runtime-actions { display: flex; flex-wrap: wrap; gap: 8px; }
.node-runtime-warning { color: var(--danger); }
.node-runtime-note, .node-runtime-path { font-size: 11px; }
</style>
