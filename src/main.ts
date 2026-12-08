import { createApp, type Component } from 'vue'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import './styles.css'
import { applyAcrylicTransparency, applyMacosTransparency, initializeAppearance } from './appearance'

const windowKind = new URLSearchParams(window.location.search).get('window')
const windowPages: Record<string, () => Promise<{ default: Component }>> = {
  'floating-ball': () => import('./FloatingBall.vue'),
  screen: () => import('./ScreenSelection.vue'),
  plugin: () => import('./PluginWindow.vue'),
  image: () => import('./ImagePreview.vue'),
  'super-panel': () => import('./SuperPanelWindow.vue'),
  'tray-menu': () => import('./TrayMenu.vue'),
  'floating-ball-menu': () => import('./TrayMenu.vue'),
}
async function mount() {
  const load = windowPages[windowKind ?? ''] ?? (() => import('./App.vue'))
  if (isTauri() && windowKind && windowKind !== 'screen' && windowKind !== 'image') {
    await listen<number | null>('acrylic-transparency-changed', event => applyAcrylicTransparency(event.payload))
    await listen<number | null>('macos-transparency-changed', event => applyMacosTransparency(event.payload))
  }
  const [page] = await Promise.all([load(), windowKind !== 'screen' && windowKind !== 'image' ? initializeAppearance() : Promise.resolve()])
  createApp(page.default).mount('#app')
}
void mount()
