<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { isMac } from '../../../src/platform'
import { invoke } from '../../../src/management'
import { Settings2 } from '@lucide/vue'
import type { PluginDetails, PluginRuntimeSettings } from '../../../src/types'

const props = defineProps<{ pluginId: string; details?: PluginDetails; busy: boolean }>()
const emit = defineEmits<{ saved: [settings: PluginRuntimeSettings] }>()
const open = ref(false)
const saving = ref(false)
const error = ref('')
const root = ref<HTMLElement>()
const trigger = ref<HTMLButtonElement>()
const options = computed(() => [
  { key: 'autoDetach', label: '自动分离为独立窗口', hint: '下次打开插件时，直接使用独立窗口。', supported: true },
  { key: 'terminateOnExit', label: '退出到后台立即结束运行', hint: '返回首页或切换插件时结束当前实例；失焦和最小化不受影响。', supported: true },
  { key: 'runAtStartup', label: '跟随主程序同时启动运行', hint: props.details?.runtimeCapabilities.startup ? '下次启动 bBar 时在后台运行。' : '此插件没有可无输入启动的已启用指令。', supported: !!props.details?.runtimeCapabilities.startup },
  { key: 'allowSearchPush', label: '允许推送内容到搜索框', hint: props.details?.runtimeCapabilities.searchPush ? '允许此插件在主搜索框中提供动态搜索结果。' : '此插件未声明动态搜索能力。', supported: !!props.details?.runtimeCapabilities.searchPush },
] as const)

async function toggleMenu() {
  open.value = !open.value
  if (open.value) {
    await nextTick()
    root.value?.querySelector<HTMLButtonElement>('[role="switch"]:not(:disabled)')?.focus()
  }
}

async function toggle(key: Exclude<keyof PluginRuntimeSettings, 'nodePath' | 'browserProcessMode'>) {
  if (props.details) await save({ [key]: !props.details.runtimeSettings[key] })
}

async function save(change: Partial<PluginRuntimeSettings>) {
  if (!props.details || saving.value || props.busy) return
  saving.value = true
  error.value = ''
  try {
    const settings = { ...props.details.runtimeSettings, ...change }
    const saved = await invoke<PluginRuntimeSettings>('set_plugin_runtime_settings', { id: props.pluginId, settings })
    emit('saved', saved)
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : String(cause)
  } finally {
    saving.value = false
  }
}

function dismiss(event: PointerEvent | FocusEvent) {
  if (event.target instanceof Node && !root.value?.contains(event.target)) open.value = false
}
function keydown(event: KeyboardEvent) {
  if (open.value && event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    open.value = false
    trigger.value?.focus()
  }
}
onMounted(() => { document.addEventListener('pointerdown', dismiss); document.addEventListener('focusin', dismiss) })
onBeforeUnmount(() => { document.removeEventListener('pointerdown', dismiss); document.removeEventListener('focusin', dismiss) })
</script>

<template>
  <div ref="root" class="plugin-runtime-settings" @keydown="keydown">
    <button ref="trigger" class="icon-button outlined" title="运行设置" aria-label="运行设置" :aria-expanded="open" aria-controls="plugin-runtime-popover" :disabled="!details" @click="toggleMenu"><Settings2 :size="16" /></button>
    <div v-if="open && details" id="plugin-runtime-popover" class="plugin-runtime-popover" role="group" aria-label="插件运行设置" :aria-busy="saving">
      <button v-for="option in options" :key="option.key" class="plugin-runtime-option" :class="{ unsupported: !option.supported }" role="switch" :aria-checked="option.supported && details.runtimeSettings[option.key]" :aria-disabled="busy || saving || !option.supported" :title="option.hint" :disabled="busy || !option.supported" @click="toggle(option.key)">
        <span>{{ option.label }}</span><span class="plugin-runtime-switch" aria-hidden="true" />
      </button>
      <fieldset v-if="!isMac" class="browser-mode" :disabled="busy || saving">
        <legend>与主程序共享浏览器进程</legend>
        <div class="browser-mode-choices">
          <label v-for="choice in ([{ value: 'inherit', label: '默认' }, { value: 'shared', label: '开启' }, { value: 'isolated', label: '关闭' }] as const)" :key="choice.value">
            <input type="radio" :name="`browser-mode-${pluginId}`" :value="choice.value" :checked="details.runtimeSettings.browserProcessMode === choice.value" :disabled="choice.value === 'shared' && !details.browserRuntime.supported" @change="save({ browserProcessMode: choice.value })" />{{ choice.label }}
          </label>
        </div>
        <p>{{ details.runtimeSettings.browserProcessMode === 'inherit' ? `跟随总开关（${details.browserRuntime.global ? '开启' : '关闭'}）` : '此插件单独设置' }} · 期望{{ details.browserRuntime.desiredShared ? '共享' : '独立' }}</p>
        <p>{{ details.browserRuntime.actualShared === null ? '尚未运行' : details.browserRuntime.actualShared ? '当前共享运行' : '当前独立运行' }}<template v-if="details.browserRuntime.pending">；关闭全部界面后，下次启动生效。</template></p>
        <p v-if="details.browserRuntime.reason" role="status">{{ details.browserRuntime.reason }}</p>
        <p>两种模式分别保存浏览器本地数据，切换后可能需要重新登录。共享浏览器故障可能同时影响主界面。</p>
      </fieldset>
      <p v-if="error" class="plugin-runtime-error" role="alert">{{ error }}</p>
    </div>
  </div>
</template>

<style scoped>
.plugin-runtime-settings { position: relative; }
.browser-mode { margin: 8px 16px; padding: 8px 0 0; border: 0; border-top: 1px solid var(--line); font-size: 13px; }
.browser-mode legend { padding-top: 8px; }
.browser-mode-choices { display: flex; gap: 16px; }
.browser-mode-choices label { display: flex; align-items: center; gap: 4px; }
.browser-mode p { margin: 8px 0 0; color: var(--muted); font-size: 12px; line-height: 1.5; }
.plugin-runtime-popover { position: absolute; top: calc(100% + 8px); right: 0; z-index: 20; width: 304px; padding: 8px 0; border: 1px solid var(--line); border-radius: 12px; background: var(--surface-raised); box-shadow: var(--shadow); }
.plugin-runtime-option { display: flex; align-items: center; justify-content: space-between; gap: 20px; width: 100%; min-height: 42px; padding: 9px 16px; border: 0; background: transparent; color: var(--text); text-align: left; font: inherit; font-size: 13px; cursor: pointer; }
.plugin-runtime-option:hover:not(:disabled) { background: var(--surface-hover); }
.plugin-runtime-option:disabled { cursor: default; }
.plugin-runtime-option.unsupported { opacity: .42; }
.plugin-runtime-option:focus-visible { outline: 2px solid var(--accent); outline-offset: -3px; }
.plugin-runtime-switch { flex: 0 0 30px; height: 18px; padding: 3px; border-radius: 12px; background: var(--line); transition: background .12s; }
.plugin-runtime-switch::after { content: ''; display: block; width: 12px; height: 12px; border-radius: 50%; background: var(--muted); transition: transform .12s, background .12s; }
[aria-checked="true"] .plugin-runtime-switch { background: var(--accent); }
[aria-checked="true"] .plugin-runtime-switch::after { transform: translateX(12px); background: white; }
.plugin-runtime-error { margin: 6px 16px; color: var(--danger); font-size: 12px; line-height: 1.5; }
</style>
