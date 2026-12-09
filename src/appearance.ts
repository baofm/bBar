import { invoke, isTauri } from '@tauri-apps/api/core'
import { shallowRef } from 'vue'
import type { Theme, ThemeColor } from './types'

export type WindowAppearance = { material: 'acrylic' | 'vibrancy' | 'solid'; theme: Theme; themeColor: ThemeColor; topbarAccentLine: boolean; acrylicTransparency: number | null; macosTransparency: number | null }
export const resolvedTheme = shallowRef('dark')

export function applyTheme(theme: string) {
  resolvedTheme.value = theme === 'system'
    ? (window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light')
    : theme
  document.documentElement.dataset.theme = resolvedTheme.value
}

export function applyThemeColor(color: string | null | undefined) {
  if (!color || color === 'ocean') delete document.documentElement.dataset.themeColor
  else document.documentElement.dataset.themeColor = color
}

export function applyTopbarAccentLine(enabled: boolean | null | undefined) {
  if (enabled === false) document.documentElement.dataset.topbarAccentLine = 'off'
  else delete document.documentElement.dataset.topbarAccentLine
}

export function applyAcrylicTransparency(value: number | null) {
  if (value === null) document.documentElement.style.removeProperty('--acrylic-opacity')
  else document.documentElement.style.setProperty('--acrylic-opacity', String(1 - value / 100))
}

export function applyMacosTransparency(value: number | null) {
  if (value === null) document.documentElement.style.removeProperty('--macos-tint-opacity')
  else document.documentElement.style.setProperty('--macos-tint-opacity', String(1 - value / 100))
}

export function applyWindowAppearance(appearance: WindowAppearance) {
  document.documentElement.dataset.material = appearance.material
  applyTheme(appearance.theme)
  applyThemeColor(appearance.themeColor)
  applyTopbarAccentLine(appearance.topbarAccentLine)
  applyAcrylicTransparency(appearance.acrylicTransparency)
  applyMacosTransparency(appearance.macosTransparency)
}

export async function initializeAppearance() {
  if (!isTauri()) return
  try {
    const appearance = await invoke<WindowAppearance>('get_window_appearance')
    applyWindowAppearance(appearance)
  } catch (error) {
    document.documentElement.dataset.material = 'solid'
    console.error('读取窗口外观失败', error)
  }
}
