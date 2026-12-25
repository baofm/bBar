<script setup lang="ts">
import { computed, onMounted, onBeforeUnmount, ref, watch } from 'vue'
import { invoke } from '../../../src/management'
import { listen, type UnlistenFn } from '../../../src/management'
import { Pencil, Plus, Search, Play, Pin } from '@lucide/vue'
import CommandIcon from '../../../src/components/CommandIcon.vue'
import ModalDialog from '../../../src/components/ModalDialog.vue'
import { isMac } from '../../../src/platform'
import { formatShortcut, shortcutFromEvent } from '../../../src/shortcutKeys'
import type { CommandItem, CommandPreference, ManagedCommand } from '../../../src/types'

const props = defineProps<{ mode: 'all' | 'shortcuts'; pins: string[] }>()
const emit = defineEmits<{ run: [command: CommandItem]; pin: [command: CommandItem, pinned: boolean] }>()
const commands = ref<ManagedCommand[]>([])
const query = ref('')
const source = ref('')
const tab = ref('command')
const error = ref('')
const busy = ref(false)
const editing = ref(false)
const selected = ref('')
const aliases = ref('')
const draft = ref<CommandPreference>({ enabled: true, aliases: [], shortcut: null, panel: false, order: 0, inputMode: 'clipboard' })
let unlisten: UnlistenFn | undefined
let request = 0
let disposed = false
const sources = computed(() => [...new Set(commands.value.map(item => item.source))])
const rows = computed(() => commands.value.filter(item => {
  const text = query.value.toLowerCase().trim()
  if (source.value && item.source !== source.value) return false
  if (text && ![item.command.title, item.source, item.command.subtitle, ...item.preference.aliases].join(' ').toLowerCase().includes(text)) return false
  if (props.mode === 'all') return (item.trigger.type === 'command') === (tab.value === 'command')
  return tab.value === 'command' ? !!item.preference.shortcut : !!item.preference.aliases.length
}))
const selectedItem = computed(() => commands.value.find(item => item.command.id === selected.value))
function rule(item: ManagedCommand) {
  const trigger = item.trigger
  switch (trigger.type) {
    case 'command': return item.command.subtitle
    case 'regex': return `正则：${trigger.pattern}`
    case 'text': return trigger.format === 'json' ? '匹配 JSON 文本' : '匹配文本内容'
    case 'files': return `${trigger.fileType === 'directory' ? '文件夹' : '文件'}${trigger.extensions.length ? ` · ${trigger.extensions.join('、')}` : ''}`
    case 'image': return '匹配剪贴板图片'
    case 'window': return `活动窗口 · ${[...trigger.apps, ...trigger.classes, trigger.titlePattern].filter(Boolean).join('、') || '按窗口上下文匹配'}`
  }
}
async function load() {
  const version = ++request
  try { const result = await invoke<ManagedCommand[]>('get_host_catalog'); if (version === request) commands.value = result }
  catch (reason) { if (version === request) error.value = String(reason) }
}
function selectCommand() {
  const item = selectedItem.value
  if (!item) return
  draft.value = { ...item.preference, aliases: [...item.preference.aliases] }
  aliases.value = item.preference.aliases.join('\n')
}
function edit(item?: ManagedCommand) {
  error.value = ''
  selected.value = item?.command.id ?? commands.value.find(item => item.available)?.command.id ?? ''
  selectCommand()
  editing.value = true
}
function recordKey(event: KeyboardEvent) {
  if (event.key === 'Tab') return
  event.preventDefault(); event.stopPropagation()
  if (event.key === 'Backspace' || event.key === 'Delete') { draft.value.shortcut = null; return }
  if (event.key === 'Escape') { (event.target as HTMLInputElement).blur(); return }
  const key = shortcutFromEvent(event)
  if (key) draft.value.shortcut = key
}
async function save(id: string, preference: CommandPreference) {
  if (busy.value) return
  busy.value = true; error.value = ''
  try { await invoke('save_command_preferences', { id, preference }); await load(); editing.value = false }
  catch (reason) { error.value = String(reason) }
  finally { busy.value = false }
}
watch(() => props.mode, () => { tab.value = 'command'; query.value = ''; source.value = '' })
onMounted(async () => { const stop = await listen('catalog-changed', () => { void load() }); if (disposed) { stop(); return }; unlisten = stop; await load() })
onBeforeUnmount(() => { disposed = true; request++; unlisten?.() })
</script>

<template>
  <section class="command-manager">
    <div class="page-heading"><div><h1>{{ mode === 'all' ? '所有功能' : '快捷方式' }}</h1><p>{{ mode === 'all' ? '查看内置功能与插件匹配，配置常用操作。' : '统一管理应用、内置功能和插件的快捷键与别名。' }}</p></div><button v-if="mode === 'shortcuts'" class="button secondary" :disabled="busy || !commands.length" @click="edit()"><Plus :size="15" />添加</button></div>
    <div class="catalog-toolbar"><div class="catalog-tabs"><button :class="{ active: tab === 'command' }" @click="tab = 'command'">{{ mode === 'all' ? '功能' : '全局快捷键' }}</button><button :class="{ active: tab === 'match' }" @click="tab = 'match'">{{ mode === 'all' ? '匹配' : '功能别名' }}</button></div><select v-model="source" aria-label="功能来源"><option value="">所有来源</option><option v-for="item in sources" :key="item">{{ item }}</option></select></div>
    <label class="catalog-search"><Search :size="15" /><input v-model="query" placeholder="搜索名称、来源或别名…" aria-label="搜索功能" /></label>
    <p v-if="error && !editing" class="inline-notice warning" role="alert">{{ error }}</p>
    <div v-if="!rows.length" class="empty-state"><h2>{{ mode === 'all' ? '没有匹配的功能' : '还没有对应的快捷方式' }}</h2><p>{{ mode === 'all' ? '更换关键词或功能来源。' : '点击“添加”，选择需要配置的功能。' }}</p></div>
    <div v-else class="catalog-rows"><article v-for="item in rows" :key="item.command.id" class="catalog-row" :class="{ inactive: !item.available || !item.preference.enabled }">
      <CommandIcon :id="item.command.id" :kind="item.command.kind" :icon="item.command.icon" /><div class="catalog-copy"><strong>{{ item.command.title }}</strong><small>{{ item.source }} · {{ rule(item) }}</small><span v-if="item.preference.aliases.length" class="catalog-aliases">别名：{{ item.preference.aliases.join('、') }}</span><span v-if="!item.available" class="muted">来源已停用</span></div>
      <kbd v-if="item.preference.shortcut">{{ formatShortcut(item.preference.shortcut, isMac) }}</kbd>
      <button v-if="mode === 'all'" class="switch" :class="{ checked: item.preference.enabled }" role="switch" :aria-checked="item.preference.enabled" :aria-label="`启用 ${item.command.title}`" :disabled="busy" @click="save(item.command.id, { ...item.preference, enabled: !item.preference.enabled })"><span /></button>
      <button v-if="mode === 'all'" class="icon-button small" :class="{ active: pins.includes(item.command.id) }" :disabled="!item.available || !item.preference.enabled" :title="pins.includes(item.command.id) ? '取消固定' : '固定到搜索框'" @click="emit('pin', item.command, !pins.includes(item.command.id))"><Pin :size="14" /></button>
      <button class="icon-button small" title="配置快捷键与别名" :aria-label="`配置 ${item.command.title}`" :disabled="busy" @click="edit(item)"><Pencil :size="14" /></button>
      <button v-if="mode === 'all' && item.trigger.type === 'command'" class="icon-button small" title="运行" :disabled="!item.available || !item.preference.enabled" @click="emit('run', item.command)"><Play :size="14" /></button>
    </article></div>
    <ModalDialog v-if="editing" title="配置快捷方式" :busy="busy" @close="editing = false">
      <div class="catalog-editor"><label>触发功能<select v-model="selected" :disabled="busy" @change="selectCommand"><option v-for="item in commands" :key="item.command.id" :value="item.command.id">{{ item.source }} · {{ item.command.title }}{{ item.trigger.type === 'command' ? '' : '（匹配）' }}</option></select></label>
      <label>全局快捷键<div class="catalog-key"><input data-shortcut-recorder :value="formatShortcut(draft.shortcut ?? '', isMac)" placeholder="点击后按下组合键" readonly :disabled="busy" @keydown="recordKey" /><button class="text-button" :disabled="busy" @click="draft.shortcut = null">清除</button></div></label>
      <label>功能别名<textarea v-model="aliases" rows="3" placeholder="每行一个别名" :disabled="busy" /></label>
      <label v-if="selectedItem?.pluginId">触发时的内容<select v-model="draft.inputMode" :disabled="busy"><option value="clipboard">读取剪贴板</option><option value="selection">{{ isMac ? '读取原窗口的选中文字' : '自动复制选中内容' }}</option><option value="none">不传入内容</option></select></label>
      <p v-if="selectedItem?.trigger.type !== 'command'" class="muted">此功能需要符合匹配规则的输入；快捷键会使用所选内容来源。</p>
      <p v-if="error" class="inline-notice warning" role="alert">{{ error }}</p></div>
      <template #actions><button class="button secondary" :disabled="busy" @click="editing = false">取消</button><button class="button primary" :disabled="busy || !selected" @click="save(selected, { ...draft, aliases: aliases.split(/\r?\n/).map(s => s.trim()).filter(Boolean) })">保存</button></template>
    </ModalDialog>
  </section>
</template>

<style scoped>
.catalog-toolbar,.catalog-tabs,.catalog-search,.catalog-row,.catalog-key{display:flex;align-items:center;gap:10px}.catalog-toolbar{justify-content:space-between;margin-bottom:14px}.catalog-tabs{gap:4px;background:var(--surface-inset);padding:3px;border-radius:8px}.catalog-tabs button{padding:7px 12px;border-radius:6px;color:var(--muted)}.catalog-tabs button.active{background:var(--surface-selected);color:var(--text)}.catalog-search{padding:9px 12px;border:1px solid var(--line);border-radius:9px;margin-bottom:16px;color:var(--muted)}.catalog-search input{border:0;background:transparent;outline:0;width:100%}.catalog-row{padding:13px 3px;border-bottom:1px solid var(--line)}.catalog-copy{min-width:0;flex:1;display:flex;flex-direction:column;gap:4px}.catalog-copy strong{font-size:13px}.catalog-copy small,.catalog-aliases,.muted{color:var(--muted);font-size:11px;line-height:1.5;overflow-wrap:anywhere}.catalog-copy small{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.catalog-row.inactive .catalog-copy{opacity:.6}.catalog-row kbd{font-size:11px;white-space:nowrap}.catalog-editor{display:grid;gap:15px}.catalog-editor label{display:grid;gap:7px;font-size:12px}.catalog-editor select,.catalog-editor input,.catalog-editor textarea,.catalog-toolbar select{border:1px solid var(--line);border-radius:7px;padding:8px;background:var(--surface);color:var(--text);min-width:0;max-width:100%}.catalog-key input{flex:1}.catalog-editor textarea{resize:vertical}.catalog-toolbar select{max-width:185px}.catalog-row>.switch{flex-shrink:0}
</style>
