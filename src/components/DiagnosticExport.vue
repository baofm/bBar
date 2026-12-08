<script setup lang="ts">
import { onUnmounted, ref } from 'vue'
import { invoke } from '../management'
import { Download } from '@lucide/vue'
import ModalDialog from './ModalDialog.vue'

const props = defineProps<{ pluginId: string; name: string; disabled?: boolean }>()
const open = ref(false)
const busy = ref<'preview' | 'save' | null>(null)
const includeLogs = ref(false)
const preview = ref('')
const token = ref<string | null>(null)
const message = ref('')
const failed = ref(false)
let disposed = false

async function release() {
  const previous = token.value
  token.value = null
  if (previous) await invoke('cancel_plugin_diagnostics', { token: previous })
}

async function refreshPreview() {
  busy.value = 'preview'; preview.value = ''; message.value = ''; failed.value = false
  try {
    await release()
    const result = await invoke<{ token: string; report: unknown }>('preview_plugin_diagnostics', { id: props.pluginId, includeLogs: includeLogs.value })
    if (disposed) {
      await invoke('cancel_plugin_diagnostics', { token: result.token })
      return
    }
    token.value = result.token
    preview.value = JSON.stringify(result.report, null, 2)
  } catch (reason) { failed.value = true; message.value = String(reason) }
  finally { busy.value = null }
}

function show() { includeLogs.value = false; open.value = true; void refreshPreview() }
function close() { open.value = false; preview.value = ''; void release().catch(() => {}) }
onUnmounted(() => { disposed = true; void release().catch(() => {}) })

async function save() {
  busy.value = 'save'; message.value = ''; failed.value = false
  try {
    const path = await invoke<string | null>('export_plugin_diagnostics', { token: token.value })
    if (path) message.value = `诊断已保存：${path}`
  } catch (reason) { failed.value = true; message.value = String(reason) }
  finally { busy.value = null }
}
</script>

<template>
  <button class="button ghost compact" :disabled="disabled || busy !== null" @click="show"><Download :size="14" />导出诊断</button>
  <ModalDialog v-if="open" :title="`导出 ${name} 的诊断`" :busy="busy !== null" @close="close">
    <p class="modal-description">包含插件版本、权限、兼容状态、运行页面与任务状态、数据用量，便于排查问题。</p>
    <label class="data-option"><input v-model="includeLogs" type="checkbox" :disabled="busy !== null" @change="refreshPreview" /><span>同时包含插件和宿主日志<small>日志可能含本机路径、插件 ID 和业务内容，请在下方预览中检查后再分享。</small></span></label>
    <p class="modal-note">诊断不会主动收集 SDK 数据值、文件内容、剪贴板内容、请求正文和任务结果。</p>
    <div class="diagnostic-preview-heading"><span>将要保存的内容</span><button class="button ghost compact" :disabled="busy !== null" @click="refreshPreview">刷新预览</button></div>
    <p v-if="busy === 'preview'" class="modal-description" role="status">正在生成预览…</p>
    <pre v-else-if="preview" class="diagnostic-preview" aria-label="诊断内容预览" tabindex="0">{{ preview }}</pre>
    <p v-if="message" :class="failed ? 'plugin-inline-error' : 'data-scope-note'" role="status">{{ message }}</p>
    <template #actions><button class="button secondary" :disabled="busy !== null" @click="close">关闭</button><button class="button primary" :disabled="busy !== null || !token" @click="save">{{ busy === 'save' ? '正在导出…' : '选择保存位置' }}</button></template>
  </ModalDialog>
</template>

<style scoped>
.diagnostic-preview-heading { display: flex; align-items: center; justify-content: space-between; margin-top: 16px; font-size: 12px; }
.diagnostic-preview { max-height: 220px; overflow: auto; margin-top: 8px; padding: 10px; border: 1px solid var(--line); border-radius: 6px; background: var(--surface-inset); font-size: 11px; line-height: 1.6; white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; }
</style>
