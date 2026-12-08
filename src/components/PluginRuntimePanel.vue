<script setup lang="ts">
import { computed, ref } from 'vue'
import NodeRuntimeSettings from './NodeRuntimeSettings.vue'
import { ArrowLeft, CircleAlert, FileText, History, LoaderCircle, RotateCw } from '@lucide/vue'
import type { PluginRuntimeState, PluginSession } from '../types'

const props = defineProps<{ session: PluginSession; runtime: PluginRuntimeState; busy: boolean; showBack?: boolean }>()
const emit = defineEmits<{ restart: []; logs: []; history: []; back: [] }>()
const nodeBusy = ref(false)

const title = computed(() => {
  if (props.runtime.state === 'loading') return '插件正在加载'
  return {
    load: '插件未能完成加载',
    initialization: '插件未能完成初始化',
    runtime: '插件运行出错',
    unresponsive: '插件暂时没有响应',
    crash: '插件页面已意外关闭',
    migration: '插件数据未能完成准备',
    node: '此插件需要 Node.js 运行环境',
  }[props.runtime.kind || 'runtime'] || '插件运行出错'
})
</script>

<template>
  <section class="plugin-runtime-panel" :class="{ 'node-guide': runtime.kind === 'node' }" :aria-busy="runtime.state === 'loading'" :aria-label="title">
    <div class="plugin-runtime-symbol" :class="{ failed: runtime.state === 'failed' }"><LoaderCircle v-if="runtime.state === 'loading'" class="spin" :size="27" :stroke-width="1.6" /><CircleAlert v-else :size="29" :stroke-width="1.5" /></div>
    <h1>{{ title }}</h1>
    <p class="plugin-runtime-identity">{{ session.name }} · {{ session.featureTitle }}</p>
    <p v-if="runtime.message && runtime.kind !== 'node'" class="plugin-runtime-message" :role="runtime.state === 'failed' ? 'alert' : 'status'">{{ runtime.message }}</p>
    <p v-if="runtime.autoReloadStopped" class="plugin-runtime-note">此插件的自动重载已关闭。修复后可在插件详情中重新开启。</p>
    <NodeRuntimeSettings v-if="runtime.state === 'failed' && runtime.kind === 'node'" :key="session.id" :plugin-id="session.id" :disabled="busy" resume @ready="emit('restart')" @activity="nodeBusy = $event" />
    <template v-else-if="runtime.state === 'failed'">
      <div class="plugin-runtime-actions"><button class="button primary" :disabled="busy" @click="$emit('restart')"><RotateCw :size="15" />重新加载</button><button class="button secondary" :disabled="busy" @click="$emit('logs')"><FileText :size="15" />查看日志</button><button v-if="session.id !== 'bbar.settings'" class="button secondary" :disabled="busy" @click="$emit('history')"><History :size="15" />版本历史</button></div>
      <p v-if="session.id === 'bbar.settings'" class="plugin-runtime-note">重新加载内置设置。若持续失败，可查看日志或重启 bBar；已保存的设置会保留。</p>
      <p v-else class="plugin-runtime-note">重新加载会再次打开已安装版本。开发源码修改后，可使用顶部重载按钮更新。</p>
    </template>
    <button v-if="showBack !== false" class="button ghost compact plugin-runtime-back" :disabled="busy || nodeBusy" @click="$emit('back')"><ArrowLeft :size="14" />返回搜索</button>
  </section>
</template>

<style scoped>
.plugin-runtime-panel { display: flex; flex-direction: column; align-items: center; justify-content: center; height: 100%; overflow: auto; padding: 30px 34px; text-align: center; }
.plugin-runtime-symbol { display: grid; place-items: center; flex: 0 0 57px; width: 57px; margin-bottom: 19px; border: 1px solid var(--line-soft); border-radius: 16px; background: var(--surface-inset); color: var(--accent); }
.plugin-runtime-symbol.failed { color: var(--orange); }
h1 { font-size: 19px; font-weight: 600; line-height: 1.5; }
.plugin-runtime-identity { margin-top: 8px; font-size: 11px; color: var(--subtle); line-height: 1.8; }
.plugin-runtime-message { max-width: 580px; max-height: 120px; overflow: auto; margin-top: 16px; color: var(--muted); font-size: 12px; line-height: 1.8; white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; }
.plugin-runtime-note { max-width: 560px; margin-top: 13px; color: var(--subtle); font-size: 11px; line-height: 1.8; }
.plugin-runtime-actions { display: flex; flex-wrap: wrap; justify-content: center; align-items: center; gap: 8px; margin-top: 23px; }
.plugin-runtime-back { flex-shrink: 0; margin-top: 17px; }
.node-guide { justify-content: flex-start; padding-top: 22px; }
.node-guide .plugin-runtime-symbol { flex-basis: 42px; width: 42px; margin-bottom: 10px; border-radius: 12px; }
.node-guide :deep(.node-runtime-settings) { margin-top: 12px; }
</style>
