import { defineAsyncComponent, h, type AsyncComponentLoader, type Component } from 'vue'
import type { Page } from './controller'

const loaders = {
  plugins: () => import('./components/PluginManager.vue'),
  settings: () => import('./components/SettingsPanel.vue'),
  apps: () => import('./components/LocalLaunchSettings.vue'),
  functions: () => import('./components/CommandManager.vue'),
  shortcuts: () => import('./components/CommandManager.vue'),
  updates: () => import('./components/UpdatePanel.vue'),
  running: () => import('./components/RunningSessions.vue'),
  'panel-settings': () => import('./components/SuperPanelSettings.vue'),
  schedules: () => import('./components/ExtensionServices.vue'),
  data: () => import('./components/DataManager.vue'),
} satisfies Record<Page, () => Promise<{ default: Component }>>

const loadingComponent = { setup: () => () => h('div', { class: 'boot-state', role: 'status' }, '正在加载页面…') }
const errorComponent = { setup: () => () => h('div', { class: 'boot-state', role: 'alert' }, '页面加载失败，请重新打开设置。') }
const page = <T extends Component>(loader: AsyncComponentLoader<T>) => defineAsyncComponent({ loader, loadingComponent, errorComponent, delay: 0 })

export const PluginManager = page(loaders.plugins)
export const SettingsPanel = page(loaders.settings)
export const LocalLaunchSettings = page(loaders.apps)
export const CommandManager = page(loaders.functions)
export const UpdatePanel = page(loaders.updates)
export const RunningSessions = page(loaders.running)
export const SuperPanelSettings = page(loaders['panel-settings'])
export const ExtensionServices = page(loaders.schedules)
export const DataManager = page(loaders.data)
