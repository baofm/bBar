import type { CommandItem, Theme, ThemeColor } from './types'

export type PanelTrigger = 'middle-click' | 'middle-hold' | 'right-hold' | 'back-click' | 'back-hold' | 'forward-click' | 'forward-hold'

export interface PanelSettings {
  masterEnabled: boolean
  enabled: boolean
  trigger: PanelTrigger
  holdDelayMs: number
  shortcut: string
  captureSelection: boolean
  blockedApps: string[]
  pins: string[]
}

export interface PanelContext {
  kind: 'none' | 'text' | 'files' | 'image'
  label: string
  text: string
  preview: string | null
  thumbnail: string | null
  sourceApp: string
}

export interface PanelView {
  mouseGestures: boolean
  revision: number
  context: PanelContext
  pinned: CommandItem[]
  matches: CommandItem[]
  windowMatches: CommandItem[]
  window: { title: string; icon: string | null; directory: string | null } | null
  notice: string | null
  theme: Theme
  themeColor: ThemeColor
}

export type PanelAction = 'close' | 'search' | 'manage' | 'settings' | 'block'
export type PanelPinMove = 'up' | 'down'
