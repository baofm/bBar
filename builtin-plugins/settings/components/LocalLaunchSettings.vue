<script setup lang="ts">
import { ref } from 'vue'
import { invoke } from '../../../src/management'
import { FilePlus, FolderPlus, Pencil, Trash2, Check, X } from '@lucide/vue'
import CommandIcon from '../../../src/components/CommandIcon.vue'
import type { CustomLaunch, Settings } from '../../../src/types'
defineProps<{ settings: Settings; busy: boolean }>()
const emit = defineEmits<{ change: [settings: Partial<Settings>]; changed: [] }>()
const pending = ref(false)
const error = ref('')
const editing = ref('')
const name = ref('')
async function perform(operation: () => Promise<unknown>) {
  pending.value = true; error.value = ''
  try { await operation(); emit('changed'); editing.value = '' }
  catch (reason) { error.value = String(reason) }
  finally { pending.value = false }
}
function add(folder: boolean) { return perform(() => invoke('add_custom_launches', { folder })) }
function rename(entry: CustomLaunch) { editing.value = entry.id; name.value = entry.name }
function saveName(id: string) { return perform(() => invoke('edit_custom_launch', { id, name: name.value })) }
</script>

<template>
  <div class="local-launch-settings">
    <div class="settings-card">
      <div class="setting-row"><div class="setting-copy"><span>本地启动</span><p>搜索本地应用、系统设置，以及自定义文件和文件夹。</p></div><button class="switch" :class="{ checked: settings.localLaunchEnabled }" role="switch" :aria-checked="settings.localLaunchEnabled" aria-label="启用本地启动" :disabled="busy || pending" @click="emit('change', { localLaunchEnabled: !settings.localLaunchEnabled })"><span /></button></div>
    </div>
    <div class="custom-launch-heading"><strong>自定义启动项</strong><button class="button secondary small" :disabled="busy || pending" @click="add(false)"><FilePlus :size="14" />添加文件</button><button class="button secondary small" :disabled="busy || pending" @click="add(true)"><FolderPlus :size="14" />添加文件夹</button></div>
    <div class="custom-launch-list">
      <p v-if="!settings.customLaunches.length" class="custom-drop-hint">将文件或文件夹拖到此页面，即可添加为启动项。</p>
      <article v-for="entry in settings.customLaunches" :key="entry.id" class="custom-launch-row">
        <CommandIcon kind="app" :icon="entry.icon" />
        <div class="custom-launch-copy"><input v-if="editing === entry.id" v-model="name" aria-label="启动项名称" :disabled="pending" @keydown.enter.prevent="saveName(entry.id)" @keydown.escape.stop="editing = ''" /><strong v-else>{{ entry.name }}</strong><small :title="entry.path">{{ entry.path }}</small></div>
        <template v-if="editing === entry.id"><button class="icon-button small" title="保存名称" :disabled="pending" @click="saveName(entry.id)"><Check :size="14" /></button><button class="icon-button small" title="取消" :disabled="pending" @click="editing = ''"><X :size="14" /></button></template>
        <template v-else><button class="icon-button small" title="重命名启动项" :disabled="pending" @click="rename(entry)"><Pencil :size="14" /></button><button class="icon-button small danger-hover" title="移除启动项（保留原文件）" :disabled="pending" @click="perform(() => invoke('edit_custom_launch', { id: entry.id, name: null }))"><Trash2 :size="14" /></button></template>
      </article>
      <p v-if="settings.customLaunches.length" class="custom-drop-hint">可继续拖入文件或文件夹；移除启动项会保留原文件。</p>
    </div>
    <p v-if="error" class="inline-notice warning" role="alert">{{ error }}</p>
  </div>
</template>

<style scoped>
.local-launch-settings{margin-bottom:24px}.custom-launch-heading{display:flex;align-items:center;gap:8px;margin:20px 0 10px}.custom-launch-heading strong{margin-right:auto;font-size:12px}.custom-launch-list{border:1px dashed var(--line);border-radius:10px;padding:4px 12px}.custom-drop-hint{padding:14px 4px;color:var(--muted);font-size:12px;line-height:1.6}.custom-launch-row{display:flex;align-items:center;gap:10px;padding:10px 0;border-bottom:1px solid var(--line-soft)}.custom-launch-copy{display:flex;flex-direction:column;gap:5px;flex:1;min-width:0}.custom-launch-copy strong{font-size:12px}.custom-launch-copy small{color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-size:11px}.custom-launch-copy input{border:1px solid var(--line);border-radius:5px;padding:5px 7px;color:var(--text);background:var(--surface-inset)}
</style>
