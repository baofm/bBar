<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { formatShortcut } from '../../../src/shortcutKeys'
import { isMac } from '../../../src/platform'
import { invoke } from '../../../src/management'
import { Check, ChevronDown, CircleAlert, ListFilter, LoaderCircle, Pencil, Pin, Play, RotateCw, Search, X } from '@lucide/vue'
import type { InstructionTrigger, InstructionView, PluginInfo } from '../../../src/types'

type RuleDetail = { label: string; value: string; code?: boolean }
type InstructionGroup = { code: string; title: string; instructions: InstructionView[] }

const props = defineProps<{ plugin: PluginInfo; busy: boolean }>()
const emit = defineEmits<{ run: [code: string]; activity: [active: boolean] }>()
const instructions = ref<InstructionView[]>([])
const tab = ref<'command' | 'match'>('command')
const query = ref('')
const loading = ref(false)
const loaded = ref(false)
const pending = ref<string | null>(null)
const loadError = ref('')
const actionError = ref('')
const notice = ref('')
const editingId = ref<string | null>(null)
const aliasDraft = ref('')
const routingId = ref<string | null>(null)
const routingDraft = ref({ shortcut: '', panel: false, order: 0, inputMode: 'clipboard' as InstructionView['inputMode'] })
const aliasEditors = ref<HTMLTextAreaElement[]>([])
let revision = 0
let disposed = false
let refreshPending = false

const locked = computed(() => props.busy || loading.value || pending.value !== null)
const tabCounts = computed(() => ({
  command: new Set(instructions.value.filter(item => item.trigger.type === 'command').map(item => item.featureCode)).size,
  match: instructions.value.filter(item => item.trigger.type !== 'command').length,
}))
const filtered = computed(() => {
  const filter = query.value.trim().toLocaleLowerCase()
  return instructions.value.filter(item => {
    if ((item.trigger.type === 'command') !== (tab.value === 'command')) return false
    return !filter || [item.label, item.featureTitle, item.featureCode, item.id, ...item.aliases, ...authorCommands(item), ...ruleDetails(item.trigger).map(rule => rule.value)]
      .join(' ').toLocaleLowerCase().includes(filter)
  })
})
const groups = computed(() => {
  const result = new Map<string, InstructionGroup>()
  for (const instruction of filtered.value) {
    const group = result.get(instruction.featureCode)
    if (group) group.instructions.push(instruction)
    else result.set(instruction.featureCode, { code: instruction.featureCode, title: instruction.featureTitle, instructions: [instruction] })
  }
  return [...result.values()]
})

function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

function authorCommands(instruction: InstructionView) {
  return instruction.trigger.type === 'command' && !instruction.id
    ? props.plugin.features.find(feature => feature.code === instruction.featureCode)?.commands ?? []
    : []
}

function triggerLabel(trigger: InstructionTrigger) {
  switch (trigger.type) {
    case 'command': return '普通指令'
    case 'text': return trigger.format === 'json' ? 'JSON 文本' : '任意文本'
    case 'regex': return '正则文本'
    case 'files': return trigger.fileType === 'directory' ? '文件夹' : trigger.fileType === 'file' ? '文件' : '文件或文件夹'
    case 'image': return '图片'
    case 'window': return '活动窗口'
  }
}

function ruleDetails(trigger: InstructionTrigger): RuleDetail[] {
  switch (trigger.type) {
    case 'command': return []
    case 'text': return [
      { label: '内容', value: trigger.format === 'json' ? '有效的完整 JSON 文本' : '任意文本' },
      { label: '字符数', value: `${trigger.minLength ?? 1}～${trigger.maxLength ?? 10000}` },
      ...(trigger.exclude ? [{ label: '排除正则', value: trigger.exclude, code: true }] : []),
    ]
    case 'regex': return [
      { label: '正则表达式', value: trigger.pattern, code: true },
      { label: '字符数', value: `${trigger.minLength ?? 1}～${trigger.maxLength ?? 10000}` },
    ]
    case 'files': return [
      { label: '类型', value: triggerLabel(trigger) },
      { label: '数量', value: `${trigger.minLength ?? 1}～${trigger.maxLength ?? 64} 项，每项均须符合条件` },
      ...(trigger.extensions.length ? [{ label: '扩展名', value: trigger.extensions.join('、') }] : []),
      ...(trigger.pattern ? [{ label: '名称正则', value: trigger.pattern, code: true }] : []),
    ]
    case 'image': return [{ label: '内容', value: '主搜索中已粘贴的图片' }]
    case 'window': return [
      ...(trigger.apps.length ? [{ label: '应用', value: trigger.apps.join('、') }] : []),
      ...(trigger.classes.length ? [{ label: '窗口类', value: trigger.classes.join('、'), code: true }] : []),
      ...(trigger.titlePattern ? [{ label: '标题正则', value: trigger.titlePattern, code: true }] : []),
      { label: '条件关系', value: '每组内满足任意一项，已配置的各组须同时满足' },
    ]
  }
}

function inputRequirement(trigger: InstructionTrigger) {
  switch (trigger.type) {
    case 'command': return ''
    case 'text':
    case 'regex': return '在主搜索粘贴符合规则的文字后运行。'
    case 'files': return `在主搜索拖入符合规则的${triggerLabel(trigger)}后运行。`
    case 'image': return '在主搜索粘贴图片后运行。'
    case 'window': return '在符合规则的应用窗口中呼出 bBar 后运行。'
  }
}

function acceptInstructions(result: InstructionView[]) {
  instructions.value = result
  loaded.value = true
  if (editingId.value && !result.some(item => item.commandId === editingId.value)) {
    editingId.value = null
    actionError.value = '正在编辑的指令已被移除，请重新选择。'
  }
}

async function loadInstructions() {
  if (pending.value) { refreshPending = true; return }
  const request = ++revision
  loading.value = true
  loadError.value = ''
  try {
    const result = await invoke<InstructionView[]>('get_plugin_instructions', { id: props.plugin.id })
    if (request === revision) acceptInstructions(result)
  } catch (error) {
    if (request === revision) loadError.value = errorText(error)
  } finally {
    if (request === revision) loading.value = false
  }
}

async function changeInstruction(commandId: string, operation: () => Promise<InstructionView[]>, message: string) {
  if (locked.value) return false
  const request = ++revision
  pending.value = commandId
  actionError.value = ''
  notice.value = ''
  emit('activity', true)
  try {
    const result = await operation()
    if (request !== revision) return false
    acceptInstructions(result)
    notice.value = message
    return true
  } catch (error) {
    if (request === revision) actionError.value = errorText(error)
    return false
  } finally {
    if (!disposed) {
      pending.value = null
      emit('activity', false)
      if (refreshPending) {
        refreshPending = false
        void loadInstructions()
      }
    }
  }
}

async function toggleInstruction(instruction: InstructionView) {
  if (editingId.value) return
  const enabled = !instruction.enabled
  await changeInstruction(instruction.commandId, () => invoke<InstructionView[]>('set_instruction_preferences', {
    id: props.plugin.id, commandId: instruction.commandId, enabled, aliases: instruction.aliases,
  }), `${instruction.label} 已${enabled ? '启用' : '禁用'}`)
}

async function togglePin(instruction: InstructionView) {
  if (editingId.value) return
  const id = props.plugin.id
  const pinned = !instruction.pinned
  await changeInstruction(instruction.commandId, async () => {
    await invoke('set_pinned', { id: instruction.commandId, pinned })
    return invoke<InstructionView[]>('get_plugin_instructions', { id })
  }, pinned ? '已固定到搜索框' : '已取消固定')
}

async function editAliases(instruction: InstructionView) {
  if (locked.value || editingId.value) return
  editingId.value = instruction.commandId
  aliasDraft.value = instruction.aliases.join('\n')
  actionError.value = ''
  notice.value = ''
  await nextTick()
  aliasEditors.value[0]?.focus()
}

function cancelAliases() {
  if (pending.value) return
  editingId.value = null
  aliasDraft.value = ''
  actionError.value = ''
}

async function saveAliases() {
  const instruction = instructions.value.find(item => item.commandId === editingId.value)
  if (!instruction) return
  const aliases = [...new Set(aliasDraft.value.split(/\r?\n/).map(value => value.trim()).filter(Boolean))]
  const saved = await changeInstruction(instruction.commandId, () => invoke<InstructionView[]>('set_instruction_preferences', {
    id: props.plugin.id, commandId: instruction.commandId, enabled: instruction.enabled, aliases,
  }), '别名已保存')
  if (saved) editingId.value = null
}

function editRouting(instruction: InstructionView) {
  if (locked.value || editingId.value) return
  routingId.value = instruction.commandId
  routingDraft.value = { shortcut: instruction.shortcut ?? '', panel: instruction.panel, order: instruction.order, inputMode: instruction.inputMode }
  actionError.value = ''; notice.value = ''
}

async function saveRouting() {
  const instruction = instructions.value.find(item => item.commandId === routingId.value)
  if (!instruction) return
  const saved = await changeInstruction(instruction.commandId, () => invoke<InstructionView[]>('set_instruction_routing', {
    id: props.plugin.id, commandId: instruction.commandId, ...routingDraft.value, shortcut: routingDraft.value.shortcut.trim() || null,
  }), '快捷键和超级面板设置已保存')
  if (saved) routingId.value = null
}

function recordShortcut(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return
  if (event.key === 'Tab' || event.key === 'Escape') return
  event.preventDefault()
  if (event.key === 'Backspace' || event.key === 'Delete') { routingDraft.value.shortcut = ''; return }
  if (['Control', 'Alt', 'Shift', 'Meta'].includes(event.key)) return
  const modifiers = [event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift', event.metaKey && 'Super'].filter(Boolean)
  if (!modifiers.length) { actionError.value = isMac.value ? '请搭配 Control、Option、Shift 或 Command 键。' : '快捷键需包含 Ctrl、Alt、Shift 或 Win 修饰键。'; return }
  const key = event.code.startsWith('Key') ? event.code.slice(3) : event.code.startsWith('Digit') ? event.code.slice(5) : event.key === ' ' ? 'Space' : event.key
  routingDraft.value.shortcut = [...modifiers, key].join('+')
  actionError.value = ''
}

function openInstruction(instruction: InstructionView) {
  if (locked.value || editingId.value || !props.plugin.enabled || props.plugin.issue || !instruction.enabled || instruction.trigger.type !== 'command') return
  emit('run', instruction.id ? `${instruction.featureCode}:${instruction.id}` : instruction.featureCode)
}

function handleKeys(event: KeyboardEvent) {
  if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) return
  if (routingId.value) {
    event.preventDefault(); event.stopPropagation()
    if (!pending.value) routingId.value = null
  } else if (editingId.value) {
    event.preventDefault()
    event.stopPropagation()
    cancelAliases()
  } else if (query.value && (event.target as HTMLElement).closest('.instruction-filter')) {
    event.preventDefault()
    event.stopPropagation()
    query.value = ''
  }
}

watch(() => props.plugin, () => { void loadInstructions() }, { immediate: true })
onBeforeUnmount(() => { disposed = true; revision += 1; emit('activity', false) })
</script>

<template>
  <section class="plugin-instructions" aria-label="功能与匹配指令" :aria-busy="loading || !!pending" @keydown="handleKeys">
    <div class="instruction-toolbar">
      <div class="instruction-tabs" aria-label="指令类型">
        <button :class="{ active: tab === 'command' }" :aria-pressed="tab === 'command'" :disabled="!!editingId || !!pending" @click="tab = 'command'">功能<span>{{ tabCounts.command }}</span></button>
        <button :class="{ active: tab === 'match' }" :aria-pressed="tab === 'match'" :disabled="!!editingId || !!pending" @click="tab = 'match'">匹配<span>{{ tabCounts.match }}</span></button>
      </div>
      <label class="instruction-filter"><Search :size="13" /><input v-model="query" aria-label="筛选指令" placeholder="筛选名称、别名或规则…" :disabled="!!editingId" spellcheck="false" /><button v-if="query" class="icon-button small" aria-label="清空指令筛选" :disabled="!!editingId" @click="query = ''"><X :size="12" /></button></label>
      <button class="icon-button small" title="刷新指令" aria-label="刷新指令" :disabled="locked || !!editingId" @click="loadInstructions"><RotateCw :size="14" :class="{ spin: loading }" /></button>
    </div>
    <div class="instruction-summary"><span>{{ groups.length }} 个功能组 · {{ filtered.length }} 条指令</span><span v-if="filtered.length">{{ filtered.filter(item => item.enabled).length }} 条已启用</span></div>
    <p v-if="!plugin.enabled" class="instruction-notice">插件已停用。指令设置将在启用插件后生效。</p>
    <p v-else-if="plugin.issue" class="instruction-notice">插件暂时无法运行，请在下方安装信息中查看原因。</p>
    <div v-if="loadError" class="plugin-inline-error" role="alert"><CircleAlert :size="15" /><span>{{ loadError }}</span><button class="button ghost compact" :disabled="locked" @click="loadInstructions">重试</button></div>
    <div v-if="actionError" class="plugin-inline-error" role="alert"><CircleAlert :size="15" /><span>{{ actionError }}</span></div>
    <p v-if="notice" class="instruction-status" role="status"><Check :size="13" />{{ notice }}</p>
    <div v-if="loading && !loaded" class="instruction-empty" role="status"><LoaderCircle class="spin" :size="20" /><p>正在读取指令…</p></div>
    <div v-else-if="loaded && !groups.length" class="instruction-empty"><ListFilter :size="24" /><p>{{ query ? '没有匹配的指令' : tab === 'command' ? '此插件没有普通功能指令' : '此插件没有内容匹配指令' }}</p><button v-if="query" class="button ghost compact" @click="query = ''">清空筛选</button></div>
    <div v-else class="instruction-groups">
      <section v-for="group in groups" :key="group.code" class="instruction-group">
        <div class="instruction-group-heading"><h3>{{ group.title }}</h3><span>{{ group.instructions.length }} 条指令</span><code>{{ group.code }}</code></div>
        <article v-for="instruction in group.instructions" :key="instruction.commandId" class="instruction-row" :class="{ disabled: !instruction.enabled }">
          <div class="instruction-row-heading">
            <div class="instruction-identity"><strong>{{ instruction.label }}</strong><span class="instruction-kind">{{ triggerLabel(instruction.trigger) }}</span><span v-if="!instruction.enabled" class="instruction-disabled-label">已禁用</span></div>
            <button class="switch" :class="{ checked: instruction.enabled }" role="switch" :aria-checked="instruction.enabled" :aria-label="`${instruction.enabled ? '禁用' : '启用'}指令 ${instruction.label}`" :disabled="locked || !!editingId" @click="toggleInstruction(instruction)"><span /></button>
          </div>
          <div v-if="authorCommands(instruction).length" class="instruction-words"><span>命令词</span><div><code v-for="command in authorCommands(instruction)" :key="command">{{ command }}</code></div></div>
          <div v-if="instruction.aliases.length" class="instruction-words"><span>别名</span><div><code v-for="alias in instruction.aliases" :key="alias">{{ alias }}</code></div></div>
          <div v-if="instruction.shortcut || instruction.panel" class="instruction-words"><span>入口</span><div><code v-if="instruction.shortcut">{{ formatShortcut(instruction.shortcut, isMac) }}</code><span v-if="instruction.panel">已固定到超级面板</span></div></div>
          <p v-if="instruction.trigger.type !== 'command'" class="instruction-requirement">{{ inputRequirement(instruction.trigger) }}</p>
          <details v-if="instruction.trigger.type !== 'command'" class="instruction-rules"><summary>匹配规则<ChevronDown :size="13" /></summary><dl><div v-for="rule in ruleDetails(instruction.trigger)" :key="rule.label"><dt>{{ rule.label }}</dt><dd><code v-if="rule.code">{{ rule.value }}</code><span v-else>{{ rule.value }}</span></dd></div></dl></details>
          <form v-if="editingId === instruction.commandId" class="instruction-alias-editor" @submit.prevent="saveAliases">
            <label for="instruction-aliases">编辑别名</label>
            <p id="instruction-alias-help">每行一个别名，留空可清除。{{ instruction.trigger.type === 'command' ? '别名可用于主搜索。' : '别名用于筛选匹配结果，仍需满足原匹配条件。' }}</p>
            <textarea id="instruction-aliases" ref="aliasEditors" v-model="aliasDraft" rows="3" aria-describedby="instruction-alias-help" :disabled="!!pending || busy" spellcheck="false" />
            <div><button class="button secondary compact" type="button" :disabled="!!pending" @click="cancelAliases">取消</button><button class="button primary compact" type="submit" :disabled="locked"><LoaderCircle v-if="pending === instruction.commandId" class="spin" :size="13" />保存别名</button></div>
          </form>
          <div v-else class="instruction-actions">
            <button class="button ghost compact" :disabled="locked || !!editingId" @click="editAliases(instruction)"><Pencil :size="12" />{{ instruction.aliases.length ? '编辑别名' : '添加别名' }}</button>
            <button class="button ghost compact" :class="{ 'instruction-pinned': instruction.pinned }" :aria-pressed="instruction.pinned" :disabled="locked || !!editingId || (!instruction.pinned && (!instruction.enabled || !plugin.enabled || !!plugin.issue))" @click="togglePin(instruction)"><Pin :size="12" />{{ instruction.pinned ? '取消固定' : '固定到搜索框' }}</button>
            <button class="button ghost compact" :disabled="locked || !!editingId" @click="editRouting(instruction)">快捷键与面板</button>
            <button class="button ghost compact" :title="inputRequirement(instruction.trigger) || '打开此指令'" :disabled="locked || !!editingId || !plugin.enabled || !!plugin.issue || !instruction.enabled || instruction.trigger.type !== 'command'" @click="openInstruction(instruction)"><Play :size="12" />打开</button>
          </div>
          <form v-if="routingId === instruction.commandId" class="instruction-routing-editor" @submit.prevent="saveRouting">
            <label>快捷键<input data-shortcut-recorder :value="formatShortcut(routingDraft.shortcut, isMac)" readonly placeholder="按下组合键，Delete 清除" autocomplete="off" :disabled="locked" @keydown="recordShortcut" /></label>
            <label class="routing-checkbox"><input v-model="routingDraft.panel" type="checkbox" :disabled="locked" />显示在超级面板</label>
            <label>匹配顺序<input v-model.number="routingDraft.order" type="number" step="1" :disabled="locked" /></label>
            <label>快捷键内容来源<select v-model="routingDraft.inputMode" :disabled="locked"><option value="clipboard">当前剪贴板</option><option value="selection">原窗口的选中文字</option><option value="none">不读取内容</option></select></label>
            <p>超级面板的触发方式和固定功能顺序可在设置中调整。匹配顺序数字越小越靠前；面板使用呼出时的内容，快捷键单独使用此处的内容来源。</p>
            <div class="instruction-routing-actions"><button class="button secondary compact" type="button" :disabled="!!pending" @click="routingId = null">取消</button><button class="button primary compact" type="submit" :disabled="locked">保存入口</button></div>
          </form>
        </article>
      </section>
    </div>
  </section>
</template>
