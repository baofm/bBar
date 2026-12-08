<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import { invoke } from '../../../src/management'
import { CircleAlert, History, LoaderCircle, RotateCcw, RotateCw } from '@lucide/vue'
import type { PluginHistoryEntry, PluginInfo } from '../../../src/types'

const props = defineProps<{ plugin: PluginInfo; busy: boolean }>()
defineEmits<{ rollback: [entry: PluginHistoryEntry] }>()
const history = ref<PluginHistoryEntry[]>([])
const loading = ref(false)
const error = ref('')
let revision = 0
const reasons = { install: '安装或更新前', reload: '手动重载前', automatic: '自动重载前', rollback: '版本回退前' }
const sources = { package: '本地安装', directory: '开发目录', bundled: '随附插件', system: '内置系统插件' }
const formatter = new Intl.DateTimeFormat('zh-CN', { year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false })

async function refresh() {
  const currentRevision = ++revision
  loading.value = true
  error.value = ''
  try {
    const entries = await invoke<PluginHistoryEntry[]>('get_plugin_history', { id: props.plugin.id })
    if (currentRevision === revision) history.value = entries
  } catch (cause) {
    if (currentRevision === revision) error.value = cause instanceof Error ? cause.message : String(cause)
  } finally {
    if (currentRevision === revision) loading.value = false
  }
}

watch(() => props.plugin, refresh, { immediate: true })
onBeforeUnmount(() => { revision += 1 })
</script>

<template>
  <section class="plugin-history" :aria-busy="loading">
    <div class="plugin-history-heading"><div><h2 class="section-label">历史快照</h2><p>保留最近 3 个回退点；当前版本为 {{ plugin.version }}。</p></div><button class="icon-button outlined" title="刷新版本历史" aria-label="刷新版本历史" :disabled="busy || loading" @click="refresh"><RotateCw :size="15" :class="{ spin: loading }" /></button></div>
    <div v-if="error" class="plugin-inline-error" role="alert"><CircleAlert :size="15" /><span>{{ error }}</span><button class="button ghost compact" :disabled="busy || loading" @click="refresh">重试</button></div>
    <div v-if="!history.length" class="plugin-history-empty"><LoaderCircle v-if="loading" class="spin" :size="23" /><History v-else :size="27" :stroke-width="1.5" /><h3>{{ loading ? '正在读取版本历史…' : error ? '版本历史暂时无法读取' : '还没有历史快照' }}</h3><p v-if="!loading && !error">安装更新或重载后，旧版本会保存在这里。</p></div>
    <div v-else class="plugin-history-list">
      <article v-for="entry in history" :key="entry.id" class="plugin-history-card" :class="{ unavailable: !entry.available }">
        <div class="plugin-history-card-top"><div><h3>{{ entry.name }}<span class="version-tag">{{ entry.version }}</span></h3><time :datetime="new Date(entry.createdAt).toISOString()">{{ formatter.format(entry.createdAt) }}</time></div><button class="button secondary compact" :disabled="busy || loading || !entry.available" @click="$emit('rollback', entry)"><RotateCcw :size="13" />回退到此快照</button></div>
        <div class="plugin-history-meta"><span>{{ reasons[entry.reason] }}</span><span>·</span><span>{{ sources[entry.sourceType] }}</span><span>·</span><span>{{ entry.permissions.length }} 项权限</span></div>
        <p class="data-scope-note">{{ entry.dataVersion === null ? '仅程序快照，没有关联数据' : `关联 SDK 数据：版本 ${entry.dataVersion}，${entry.dataKeys} 项` }}</p>
        <p v-if="!entry.available" class="plugin-history-unavailable"><CircleAlert :size="13" />{{ entry.issue || '快照文件缺失或不可用，无法回退。' }}</p>
      </article>
    </div>
    <p class="plugin-history-note">同版本的连续自动重载合并为一个回退点。可选择保留兼容数据，或同时恢复关联数据；回退会关闭自动重载。</p>
  </section>
</template>
