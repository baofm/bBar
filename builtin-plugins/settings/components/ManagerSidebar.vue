<script setup lang="ts">
import { AppWindow, Blocks, ExternalLink, HardDrive, MousePointer2, RotateCw, Settings2, Keyboard, List, Download } from '@lucide/vue'
import BrandMark from '../../../src/components/BrandMark.vue'

type Destination = 'plugins' | 'apps' | 'running' | 'schedules' | 'settings' | 'panel-settings' | 'data' | 'functions' | 'shortcuts' | 'updates'
defineProps<{ current: string; pluginCount: number; version: string }>()
const emit = defineEmits<{ navigate: [destination: Destination] }>()
const groups = [
  { title: '工作空间', items: [
    { page: 'plugins', label: '我的插件', icon: Blocks },
    { page: 'apps', label: '本地应用', icon: AppWindow },
    { page: 'functions', label: '所有功能', icon: List },
    { page: 'running', label: '运行中的页面', icon: ExternalLink },
    { page: 'schedules', label: '扩展服务', icon: RotateCw },
  ] },
  { title: '偏好设置', items: [
    { page: 'settings', label: '通用设置', icon: Settings2 },
    { page: 'shortcuts', label: '快捷方式', icon: Keyboard },
    { page: 'panel-settings', label: '超级面板', icon: MousePointer2 },
    { page: 'data', label: '数据与备份', icon: HardDrive },
    { page: 'updates', label: '应用更新', icon: Download },
  ] },
] as const
</script>

<template>
  <aside class="sidebar" aria-label="管理导航">
    <div v-for="group in groups" :key="group.title" class="sidebar-group">
      <span class="sidebar-label">{{ group.title }}</span>
      <nav :aria-label="group.title">
        <button v-for="item in group.items" :key="item.page" :class="{ active: current === item.page }" :aria-current="current === item.page ? 'page' : undefined" @click="emit('navigate', item.page)">
          <span class="nav-highlight" :class="{ visible: current === item.page }" aria-hidden="true" />
          <component :is="item.icon" :size="17" :stroke-width="1.7" /><span>{{ item.label }}</span><span v-if="item.page === 'plugins'" class="nav-count">{{ pluginCount }}</span>
        </button>
      </nav>
    </div>
    <div class="sidebar-bottom"><BrandMark /><div><strong>bBar</strong><span>{{ version }}</span></div></div>
  </aside>
</template>
