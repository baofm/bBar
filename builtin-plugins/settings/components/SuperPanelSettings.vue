<script setup lang="ts">
import { formatShortcut } from '../../../src/shortcutKeys'
import { hostPlatform, isMac } from '../../../src/platform'
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '../../../src/management'
import { listen, type UnlistenFn } from '../../../src/management'
import { ArrowDown, ArrowUp, ArrowUpRight, Check, Info, Keyboard, LoaderCircle, Plus, Search, X } from '@lucide/vue'
import CommandIcon from '../../../src/components/CommandIcon.vue'
import type { CommandItem } from '../../../src/types'
import type { PanelPinMove, PanelSettings, PanelTrigger } from '../../../src/superPanelTypes'

const props = defineProps<{ settings: PanelSettings; busy: boolean; error: string | null }>()
const emit = defineEmits<{ change: [settings: Partial<PanelSettings>]; preview: [] }>()
const recording = ref(false)
const shortcutHint = ref('')
const blockedInput = ref('')
const blockedError = ref('')
const catalog = ref<CommandItem[]>([])
const catalogOpen = ref(false)
const catalogLoading = ref(true)
const catalogError = ref('')
const pinError = ref('')
const pinBusy = ref(false)
const query = ref('')
const searchInput = ref<HTMLInputElement>()
let catalogRequest = 0
let disposed = false
let unlisten: UnlistenFn | undefined

const triggers: { value: PanelTrigger; label: string }[] = [
  { value: 'middle-click', label: '单击鼠标中键' },
  { value: 'middle-hold', label: '长按鼠标中键' },
  { value: 'right-hold', label: '长按鼠标右键' },
  { value: 'back-click', label: '单击鼠标后退键' },
  { value: 'back-hold', label: '长按鼠标后退键' },
  { value: 'forward-click', label: '单击鼠标前进键' },
  { value: 'forward-hold', label: '长按鼠标前进键' },
]
const pinned = computed(() => {
  const byId = new Map(catalog.value.map(command => [command.id, command]))
  return props.settings.pins.map(id => ({ id, command: byId.get(id) }))
})
const results = computed(() => {
  const value = query.value.trim().toLocaleLowerCase()
  return catalog.value.filter(command => `${command.title} ${command.subtitle} ${command.keywords.join(' ')}`.toLocaleLowerCase().includes(value))
})

function errorText(reason: unknown) { return reason instanceof Error ? reason.message : String(reason) }

function captureShortcut(event: KeyboardEvent) {
  event.stopPropagation()
  if (event.key === 'Tab') return
  event.preventDefault()
  if (event.key === 'Escape') {
    ;(event.target as HTMLInputElement).blur()
    return
  }
  if (props.busy || event.repeat || ['Control', 'Alt', 'Shift', 'Meta'].includes(event.key)) return
  if (!event.ctrlKey && !event.altKey && !event.metaKey) {
    shortcutHint.value = isMac.value ? '请至少搭配 Control、Option 或 Command 键。' : '请至少搭配 Ctrl、Alt 或 Win 键。'
    return
  }
  const modifiers = []
  if (event.ctrlKey) modifiers.push('Ctrl')
  if (event.altKey) modifiers.push('Alt')
  if (event.shiftKey) modifiers.push('Shift')
  if (event.metaKey) modifiers.push('Super')
  const key = event.code === 'Space' ? 'Space' : event.code.startsWith('Key') ? event.code.slice(3) : event.code.startsWith('Digit') ? event.code.slice(5) : event.key
  emit('change', { shortcut: [...modifiers, key].join('+') })
  shortcutHint.value = '组合键已更新，超级面板总开关开启时生效。'
  ;(event.target as HTMLInputElement).blur()
}

function addBlockedApp() {
  if (props.busy) return
  const name = blockedInput.value.trim().toLocaleLowerCase()
  // oxlint-disable-next-line no-control-regex -- Windows executable names reject control characters.
  if (!/^[^\\/:*?"<>|\u0000-\u001f]+\.exe$/i.test(name)) {
    blockedError.value = '请输入应用的进程名，例如 photoshop.exe。'
    return
  }
  if (props.settings.blockedApps.some(item => item.toLocaleLowerCase() === name)) {
    blockedError.value = '该应用已在排除名单中。'
    return
  }
  emit('change', { blockedApps: [...props.settings.blockedApps, name] })
  blockedInput.value = ''
  blockedError.value = ''
}

function removeBlockedApp(name: string) {
  if (!props.busy) emit('change', { blockedApps: props.settings.blockedApps.filter(item => item !== name) })
}

async function refreshCatalog() {
  const current = ++catalogRequest
  try {
    const commands = await invoke<CommandItem[]>('get_super_panel_catalog')
    if (!disposed && current === catalogRequest) {
      catalog.value = commands
      catalogError.value = ''
    }
  } catch (reason) {
    if (!disposed && current === catalogRequest) catalogError.value = errorText(reason)
  } finally {
    if (!disposed && current === catalogRequest) catalogLoading.value = false
  }
}

async function toggleCatalog() {
  catalogOpen.value = !catalogOpen.value
  if (catalogOpen.value) {
    await nextTick()
    searchInput.value?.focus()
  }
}

async function setPin(id: string, isPinned: boolean, move?: PanelPinMove) {
  if (props.busy || pinBusy.value) return
  pinBusy.value = true
  pinError.value = ''
  try {
    await invoke('set_super_panel_pin', { id, pinned: isPinned, ...(move ? { move } : {}) })
    await refreshCatalog()
  } catch (reason) { if (!disposed) pinError.value = errorText(reason) }
  finally { if (!disposed) pinBusy.value = false }
}

onMounted(async () => {
  try {
    unlisten = await listen('catalog-changed', () => { void refreshCatalog() })
    if (disposed) { unlisten(); return }
  } catch (reason) { catalogError.value = errorText(reason) }
  if (!disposed) await refreshCatalog()
})
onBeforeUnmount(() => {
  disposed = true
  catalogRequest += 1
  unlisten?.()
})
</script>

<template>
  <section class="settings-page panel-settings">
    <div class="page-heading"><div><h1>超级面板</h1><p>在鼠标附近打开常用功能，或处理当前选中的内容。</p></div><button class="button secondary compact" :disabled="busy || !settings.masterEnabled" @click="emit('preview')"><ArrowUpRight :size="14" />预览</button></div>
    <div v-if="error" class="inline-notice warning panel-setting-error" role="alert"><Info :size="15" /><span>{{ error }}</span></div>

    <div class="settings-section">
      <h2 class="section-label">总开关</h2>
      <div class="settings-card"><div class="setting-row">
        <div class="setting-copy"><span>启用超级面板</span><p>关闭后收起面板并停用唤起方式，保留已有配置。</p></div>
        <button class="switch" :class="{ checked: settings.masterEnabled }" role="switch" :aria-checked="settings.masterEnabled" aria-label="启用超级面板" :disabled="busy" @click="emit('change', { masterEnabled: !settings.masterEnabled })"><span /></button>
      </div></div>
    </div>

    <div class="settings-section">
      <h2 class="section-label">唤起方式</h2>
      <div class="settings-card">
        <div v-if="hostPlatform?.mouseGestures" class="setting-row">
          <div class="setting-copy"><span>启用鼠标唤起</span><p>默认关闭，避免与其他软件的鼠标操作冲突。</p></div>
          <button class="switch" :class="{ checked: settings.enabled }" role="switch" :aria-checked="settings.enabled" aria-label="启用鼠标唤起" :disabled="busy || !hostPlatform?.mouseGestures" @click="emit('change', { enabled: !settings.enabled })"><span /></button>
        </div>
        <div v-if="hostPlatform?.mouseGestures" class="setting-row">
          <div class="setting-copy"><label for="panel-trigger">鼠标触发方式</label><p>开启鼠标唤起后使用此操作。</p></div>
          <select id="panel-trigger" class="panel-trigger-select" :value="settings.trigger" :disabled="busy" @change="emit('change', { trigger: ($event.target as HTMLSelectElement).value as PanelTrigger })"><option v-for="trigger in triggers" :key="trigger.value" :value="trigger.value">{{ trigger.label }}</option></select>
        </div>
        <div v-if="hostPlatform?.mouseGestures && settings.trigger.endsWith('-hold')" class="setting-row">
          <div class="setting-copy"><label for="panel-hold-delay">长按时间</label><p>按住鼠标多久后唤起面板。</p></div>
          <div class="panel-hold-delay"><input id="panel-hold-delay" type="range" min="200" max="1000" step="50" :value="settings.holdDelayMs" :disabled="busy" @change="emit('change', { holdDelayMs: Number(($event.target as HTMLInputElement).value) })" /><output for="panel-hold-delay">{{ settings.holdDelayMs }} ms</output></div>
        </div>
        <div class="setting-row shortcut-row">
          <div class="setting-copy"><label for="panel-shortcut">全局快捷键</label><p>{{ recording ? '正在等待组合键…' : shortcutHint || `默认 ${formatShortcut('Alt+Shift+P', isMac)}，超级面板总开关开启时生效。` }}</p></div>
          <div class="shortcut-field" :class="{ recording }"><Keyboard :size="15" /><input id="panel-shortcut" data-shortcut-recorder :value="formatShortcut(settings.shortcut, isMac)" :disabled="busy" readonly aria-label="录制超级面板快捷键" @focus="recording = true" @blur="recording = false" @keydown="captureShortcut" /></div>
        </div>
      </div>
    </div>

    <div class="settings-section">
      <h2 class="section-label">选中内容</h2>
      <div class="settings-card"><div class="setting-row"><div class="setting-copy"><span>主动读取选中内容</span><p>{{ isMac ? '开启后通过辅助功能读取原窗口的选中文字，不更改剪贴板。关闭时使用当前剪贴板内容。' : hostPlatform?.selectionCapture ? '开启时复制原窗口选中内容并恢复剪贴板；关闭时使用当前剪贴板内容。' : '当前平台使用剪贴板内容；选区读取尚未支持。' }}</p></div><button class="switch" :class="{ checked: settings.captureSelection }" role="switch" :aria-checked="settings.captureSelection" aria-label="主动读取选中内容" :disabled="busy || !hostPlatform?.selectionCapture" @click="emit('change', { captureSelection: !settings.captureSelection })"><span /></button></div></div>
    </div>

    <div v-if="hostPlatform?.mouseGestures" class="settings-section">
      <h2 class="section-label">排除应用</h2>
      <div class="settings-card panel-blocked-card">
        <p class="panel-section-description">在这些应用中禁用鼠标唤起。填写应用的进程名，也可以在面板底部屏蔽当前应用。</p>
        <form class="panel-blocked-form" @submit.prevent="addBlockedApp">
          <input v-model="blockedInput" aria-label="排除应用的进程名" placeholder="例如 photoshop.exe" spellcheck="false" autocomplete="off" :disabled="busy" @input="blockedError = ''" />
          <button class="button secondary compact" :disabled="busy || !blockedInput.trim()" type="submit"><Plus :size="13" />添加</button>
        </form>
        <p v-if="blockedError" class="panel-field-error" role="alert">{{ blockedError }}</p>
        <ul v-if="settings.blockedApps.length" class="panel-blocked-list" aria-label="已排除的应用"><li v-for="name in settings.blockedApps" :key="name"><span :title="name">{{ name }}</span><button class="icon-button small" :aria-label="`从排除名单移除 ${name}`" :disabled="busy" @click="removeBlockedApp(name)"><X :size="12" /></button></li></ul>
        <p v-else class="panel-no-exclusions">尚未排除任何应用。</p>
      </div>
    </div>

    <div class="settings-section">
      <div class="panel-section-heading"><h2 class="section-label">固定功能</h2><button class="text-button" :aria-expanded="catalogOpen" :disabled="busy" @click="toggleCatalog"><component :is="catalogOpen ? X : Plus" :size="13" />{{ catalogOpen ? '收起选择' : '添加功能' }}</button></div>
      <p class="panel-pin-description">未选中内容时显示可直接打开的功能；内容匹配指令仅在条件符合时出现。</p>
      <div v-if="pinError || catalogError" class="inline-notice warning panel-catalog-error" role="alert"><Info :size="14" /><span>{{ pinError || catalogError }}</span><button v-if="catalogError" class="text-button" :disabled="busy || pinBusy" @click="refreshCatalog">重试</button></div>

      <div v-if="catalogLoading" class="panel-catalog-loading"><LoaderCircle class="spin" :size="16" /><span>正在读取功能…</span></div>
      <ol v-else-if="pinned.length" class="panel-pinned-list" aria-label="固定功能顺序">
        <li v-for="(item, index) in pinned" :key="item.id" class="panel-pinned-row">
          <CommandIcon :id="item.id" :kind="item.command?.kind" :icon="item.command?.icon" />
          <div class="panel-command-copy"><strong :title="item.command?.title || item.id">{{ item.command?.title || item.id }}</strong><span>{{ item.command?.subtitle || (item.command ? '固定功能' : '功能暂不可用，可从面板移除') }}</span></div>
          <div class="panel-pin-actions">
            <button class="icon-button small" :disabled="busy || pinBusy || index === 0" :aria-label="`将 ${item.command?.title || item.id} 向前移动`" title="向前移动" @click="setPin(item.id, true, 'up')"><ArrowUp :size="14" /></button>
            <button class="icon-button small" :disabled="busy || pinBusy || index === pinned.length - 1" :aria-label="`将 ${item.command?.title || item.id} 向后移动`" title="向后移动" @click="setPin(item.id, true, 'down')"><ArrowDown :size="14" /></button>
            <button class="icon-button small" :disabled="busy || pinBusy" :aria-label="`取消固定 ${item.command?.title || item.id}`" title="取消固定" @click="setPin(item.id, false)"><X :size="14" /></button>
          </div>
        </li>
      </ol>
      <div v-else class="panel-pins-empty"><span>还没有固定功能</span><button class="text-button" :disabled="busy" @click="catalogOpen || toggleCatalog()"><Plus :size="13" />选择常用功能</button></div>

      <div v-if="catalogOpen" class="panel-catalog">
        <div class="panel-catalog-search"><Search :size="14" /><input ref="searchInput" v-model="query" aria-label="筛选可固定功能" placeholder="搜索应用、插件与功能…" /><button v-if="query" class="icon-button small" aria-label="清空筛选" @click="query = ''; searchInput?.focus()"><X :size="12" /></button></div>
        <div v-if="!catalogLoading && !results.length" class="panel-catalog-empty">{{ query ? '没有符合条件的功能' : '暂无可固定的功能' }}</div>
        <div v-else class="panel-catalog-list" aria-label="可固定功能">
          <button v-for="command in results" :key="command.id" class="panel-catalog-item" :class="{ pinned: settings.pins.includes(command.id) }" :aria-pressed="settings.pins.includes(command.id)" :disabled="busy || pinBusy" :title="command.subtitle || command.title" @click="setPin(command.id, !settings.pins.includes(command.id))">
            <CommandIcon :id="command.id" :kind="command.kind" :icon="command.icon" />
            <span class="panel-command-copy"><strong>{{ command.title }}</strong><span>{{ command.subtitle }}</span></span>
            <Check v-if="settings.pins.includes(command.id)" :size="15" /><Plus v-else :size="15" />
          </button>
        </div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.panel-settings { --disabled-opacity: 1; }
.page-heading > .button { flex-shrink: 0; margin-top: 1px; }
.panel-setting-error { margin-bottom: 15px; }
.panel-setting-error > span, .panel-catalog-error > span { min-width: 0; overflow-wrap: anywhere; }
.panel-trigger-select { width: 162px; min-width: 0; flex-shrink: 0; height: 34px; padding: 0 8px; border: 1px solid var(--line); border-radius: 7px; background: var(--surface-inset); color: var(--text); font-size: 11px; }
.panel-trigger-select option { background: var(--surface-raised); color: var(--text); }
.panel-settings .shortcut-field { width: 162px; }
.panel-hold-delay { display: flex; flex-direction: column; gap: 5px; width: 162px; flex-shrink: 0; font-size: 11px; text-align: right; color: var(--muted); }
.panel-hold-delay input { width: 100%; accent-color: var(--accent); }
.panel-blocked-card { padding: 13px 14px; }
.panel-section-description { color: var(--subtle); font-size: 10px; line-height: 18px; }
.panel-blocked-form { display: flex; gap: 8px; margin-top: 10px; }
.panel-blocked-form > input { flex: 1; min-width: 0; height: 32px; padding: 0 9px; border: 1px solid var(--line); border-radius: 7px; background: var(--surface-inset); color: var(--text); font-size: 11px; }
.panel-blocked-form > input::placeholder { color: var(--subtle); }
.panel-blocked-form > .button { min-height: 32px; }
.panel-blocked-form > .button:disabled { color: var(--subtle); }
.panel-field-error { margin-top: 7px; color: var(--danger); font-size: 10px; line-height: 17px; }
.panel-blocked-list { display: flex; flex-wrap: wrap; gap: 6px; list-style: none; padding: 0; margin: 11px 0 0; }
.panel-blocked-list > li { display: flex; align-items: center; gap: 2px; max-width: 100%; padding-left: 8px; border: 1px solid var(--line-soft); border-radius: 6px; background: var(--surface-inset); }
.panel-blocked-list > li > span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); font-size: 10px; }
.panel-blocked-list .icon-button { width: 24px; height: 24px; }
.panel-no-exclusions { color: var(--subtle); font-size: 10px; margin-top: 11px; }
.panel-section-heading { display: flex; align-items: center; justify-content: space-between; gap: 12px; min-height: 24px; }
.panel-section-heading > .text-button { font-size: 10px; }
.panel-pin-description { margin: 3px 0 10px; color: var(--subtle); font-size: 10px; line-height: 17px; }
.panel-catalog-error { margin-bottom: 10px; }
.panel-catalog-error > .text-button { margin-left: auto; flex-shrink: 0; padding-top: 0; padding-bottom: 0; font-size: 10px; }
.panel-catalog-loading { display: flex; align-items: center; justify-content: center; gap: 8px; min-height: 66px; color: var(--subtle); font-size: 11px; }
.panel-pinned-list { display: grid; list-style: none; padding: 0; margin: 0; overflow: hidden; border: 1px solid var(--line-soft); border-radius: 10px; background: var(--surface-card); box-shadow: var(--card-shadow); }
.panel-pinned-row { display: flex; align-items: center; gap: 10px; min-width: 0; padding: 10px 11px; }
.panel-pinned-row + .panel-pinned-row { border-top: 1px solid var(--line-soft); }
.panel-pinned-row :deep(.command-icon), .panel-catalog-item :deep(.command-icon) { width: 28px; height: 28px; border-radius: 7px; }
.panel-pinned-row :deep(.command-icon svg), .panel-catalog-item :deep(.command-icon svg) { width: 20px; height: 20px; }
.panel-command-copy { display: flex; flex: 1; flex-direction: column; gap: 4px; min-width: 0; text-align: left; }
.panel-command-copy > strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text); font-size: 11px; font-weight: 500; line-height: 16px; }
.panel-command-copy > span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--subtle); font-size: 10px; line-height: 15px; }
.panel-pin-actions { display: flex; gap: 1px; flex-shrink: 0; }
.panel-pin-actions > button:disabled { color: color-mix(in srgb, var(--subtle) 50%, transparent); }
.panel-pins-empty { display: flex; align-items: center; justify-content: space-between; gap: 8px; min-height: 56px; padding: 12px 14px; border: 1px dashed var(--line); border-radius: 10px; color: var(--subtle); font-size: 11px; }
.panel-pins-empty > .text-button { font-size: 10px; }
.panel-catalog { margin-top: 10px; overflow: hidden; border: 1px solid var(--line); border-radius: 10px; background: var(--surface-card); }
.panel-catalog-search { display: flex; align-items: center; gap: 8px; height: 38px; padding: 0 11px; border-bottom: 1px solid var(--line-soft); color: var(--subtle); }
.panel-catalog-search > input { flex: 1; min-width: 0; width: 100%; padding: 0; border: 0; background: transparent; color: var(--text); font-size: 11px; outline: none; }
.panel-catalog-search > input::placeholder { color: var(--subtle); }
.panel-catalog-search:focus-within { box-shadow: inset 0 -1px 0 var(--accent); }
.panel-catalog-list { display: grid; gap: 2px; max-height: 246px; overflow: auto; padding: 4px; }
.panel-catalog-item { display: flex; align-items: center; gap: 10px; min-width: 0; width: 100%; min-height: 48px; padding: 7px; border-radius: 6px; }
.panel-catalog-item:hover:not(:disabled) { background: var(--surface-hover); }
.panel-catalog-item.pinned { background: var(--accent-soft); }
.panel-catalog-item > svg { color: var(--subtle); }
.panel-catalog-item.pinned > svg { color: var(--accent); }
.panel-catalog-empty { padding: 22px 12px; text-align: center; color: var(--subtle); font-size: 11px; }
@media (max-width: 720px) {
  .panel-trigger-select, .panel-settings .shortcut-field { width: 146px; }
  .panel-pinned-row { gap: 8px; padding-right: 7px; }
}
</style>
