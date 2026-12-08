<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { invoke } from '../../../src/management'
import { CalendarClock, Check, Pause, Play, RotateCw, Square, Trash2 } from '@lucide/vue'
import ModalDialog from '../../../src/components/ModalDialog.vue'

type Schedule = { id: string; commandId: string; text: string; at: string | null; cron: string | null; start: string | null; end: string | null; enabled: boolean; approved: boolean; next: string | null; last: string | null; state: string; message: string }
type ScheduleEntry = { pluginId: string; pluginName: string; task: Schedule }
const emit = defineEmits<{ activity: [busy: boolean] }>()
const entries = ref<ScheduleEntry[]>([])
const loading = ref(true)
const busy = ref('')
const error = ref('')
const approving = ref<ScheduleEntry>()
const removing = ref<ScheduleEntry>()
const states: Record<string, string> = { pending: '等待批准', scheduled: '等待执行', running: '正在执行', disabled: '已停用', completed: '上次已完成', cancelled: '已取消', failed: '执行失败', skipped: '错过时间未补跑', interrupted: '上次执行中断' }
let revision = 0
let disposed = false
let timer: ReturnType<typeof setInterval> | undefined
const date = (value: string | null) => value ? new Date(value).toLocaleString('zh-CN', { hour12: false }) : '—'
async function refresh() {
  const request = ++revision
  try { const result = await invoke<ScheduleEntry[]>('get_schedules'); if (!disposed && request === revision) entries.value = result }
  catch (reason) { if (!disposed && request === revision) error.value = String(reason) }
  finally { if (!disposed && request === revision) loading.value = false }
}
async function act(entry: ScheduleEntry, action: 'approve' | 'enable' | 'disable' | 'stop' | 'remove') {
  if (busy.value) return
  busy.value = `${entry.pluginId}:${entry.task.id}`; emit('activity', true); error.value = ''
  try { await invoke('schedule_action', { pluginId: entry.pluginId, id: entry.task.id, action }); approving.value = undefined; removing.value = undefined; await refresh() }
  catch (reason) { error.value = String(reason) }
  finally { busy.value = ''; emit('activity', false) }
}
onMounted(async () => { await refresh(); if (!disposed) timer = setInterval(() => { if (!busy.value && !document.hidden) void refresh() }, 3000) })
onBeforeUnmount(() => { disposed = true; revision += 1; clearInterval(timer); emit('activity', false) })
</script>

<template>
  <section class="schedule-page">
    <div class="page-heading"><div><h1>自动任务</h1><p>查看插件提出的定时任务，批准后才会自动执行。</p></div><button class="icon-button outlined" aria-label="刷新自动任务" :disabled="!!busy" @click="refresh"><RotateCw :size="16" /></button></div>
    <p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p>
    <p class="data-scope-note">日期显示为本机时区；Cron 使用 UTC，星期 0 / 7 为周日。重启前错过、执行重叠或延迟超过 30 秒的触发不会补跑。</p>
    <div v-if="!entries.length" class="empty-state"><CalendarClock :size="28" /><h2>{{ loading ? '正在读取任务…' : '暂无自动任务' }}</h2><p>支持定时功能的插件可以提出任务，随后在这里确认时间与内容。</p></div>
    <article v-for="entry in entries" :key="`${entry.pluginId}:${entry.task.id}`" class="schedule-card">
      <div class="schedule-heading"><div><h2>{{ entry.task.id }}</h2><p>{{ entry.pluginName }}</p></div><span :class="{ failed: entry.task.state === 'failed' }">{{ states[entry.task.state] ?? entry.task.state }}</span></div>
      <dl><div><dt>计划</dt><dd>{{ entry.task.at ? date(entry.task.at) : `${entry.task.cron}（UTC）` }}</dd></div><div><dt>下次执行</dt><dd>{{ date(entry.task.next) }}</dd></div><div><dt>上次执行</dt><dd>{{ date(entry.task.last) }}</dd></div></dl>
      <details><summary>任务内容与期限</summary><p>指令：<code>{{ entry.task.commandId }}</code></p><p>开始：{{ date(entry.task.start) }} · 截止：{{ date(entry.task.end) }}</p><pre>{{ entry.task.text || '无附加文本' }}</pre></details>
      <p v-if="entry.task.message" class="schedule-message">{{ entry.task.message }}</p>
      <div class="schedule-actions"><button v-if="!entry.task.approved" class="button primary compact" :disabled="!!busy" @click="approving = entry"><Check :size="14" />审核并批准</button><button v-else-if="!entry.task.enabled" class="button secondary compact" :disabled="!!busy" @click="act(entry, 'enable')"><Play :size="14" />启用</button><button v-else class="button secondary compact" :disabled="!!busy" @click="act(entry, 'disable')"><Pause :size="14" />停用</button><button v-if="entry.task.state === 'running'" class="button secondary compact" :disabled="!!busy" @click="act(entry, 'stop')"><Square :size="12" />停止执行</button><button class="button ghost compact danger-hover" :disabled="!!busy" @click="removing = entry"><Trash2 :size="14" />删除</button></div>
    </article>
  </section>
  <ModalDialog v-if="approving" title="批准自动任务" :busy="!!busy" @close="approving = undefined"><p class="modal-description">允许 {{ approving.pluginName }} 自动运行“{{ approving.task.id }}”。</p><p class="modal-description">{{ approving.task.at ? date(approving.task.at) : `${approving.task.cron}（Cron，UTC）` }}</p><p class="modal-note">批准后，bBar 运行期间将按此计划执行。任务仍使用该插件已授予的权限。</p><pre class="schedule-approval-text">{{ approving.task.text || '无附加文本' }}</pre><p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p><template #actions><button class="button secondary" :disabled="!!busy" @click="approving = undefined">取消</button><button class="button primary" :disabled="!!busy" @click="act(approving, 'approve')">批准并启用</button></template></ModalDialog>
  <ModalDialog v-if="removing" title="删除自动任务" :busy="!!busy" @close="removing = undefined"><p class="modal-description">删除 {{ removing.pluginName }} 的“{{ removing.task.id }}”。正在执行的此任务也会收到取消请求。</p><p v-if="error" class="plugin-inline-error" role="alert">{{ error }}</p><template #actions><button class="button secondary" :disabled="!!busy" @click="removing = undefined">取消</button><button class="button danger" :disabled="!!busy" @click="act(removing, 'remove')">删除任务</button></template></ModalDialog>
</template>

<style scoped>
.schedule-card { padding: 17px; margin-top: 14px; border: 1px solid var(--line-soft); border-radius: 9px; background: var(--surface-card); }.schedule-heading { display: flex; justify-content: space-between; align-items: flex-start; gap: 12px; }.schedule-heading h2 { font-size: 14px; overflow-wrap: anywhere; }.schedule-heading p, .schedule-heading>span { margin-top: 4px; font-size: 11px; color: var(--subtle); }.schedule-heading .failed { color: var(--orange); }
dl { margin: 15px 0; font-size: 11px; display: grid; gap: 7px; } dl div { display: grid; grid-template-columns: 75px minmax(0,1fr); gap: 8px; } dt { color: var(--subtle); }dd { margin: 0; overflow-wrap: anywhere; }details, .schedule-message { font-size: 11px; line-height: 1.8; color: var(--muted); }summary { cursor: pointer; }pre, code { white-space: pre-wrap; overflow-wrap: anywhere; }.schedule-actions { display: flex; gap: 8px; margin-top: 15px; flex-wrap: wrap; }.schedule-approval-text { max-height: 140px; overflow: auto; padding: 10px; background: var(--surface-inset); font-size: 11px; }
</style>
