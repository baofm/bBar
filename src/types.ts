import type { PanelSettings } from './superPanelTypes'

export type Theme = 'dark' | 'light' | 'system'
export type ThemeColor = 'ocean' | 'neutral' | 'emerald' | 'amber'
export type PluginLoadingAnimation = 'orbit' | 'pulse' | 'sweep' | 'line'

export interface Settings {
  sharePluginBrowser: boolean
  nodePath: string | null
  theme: Theme
  themeColor: ThemeColor
  topbarAccentLine: boolean
  showSearchIcon: boolean
  showSelectedIndicator: boolean
  pluginLoadingAnimation: PluginLoadingAnimation
  acrylicTransparency: number | null
  macosTransparency: number | null
  shortcut: string
  launchAtLogin: boolean
  hideOnBlur: boolean
  localLaunchEnabled: boolean
  customLaunches: CustomLaunch[]
  commandPreferences: Record<string, CommandPreference>
  autoPasteSeconds: number
  autoClearSeconds: number
  showRecent: boolean
  searchMode: 'aggregate' | 'list'
  spaceToOpen: boolean
  detachShortcut: string
  doubleCtrl: boolean
  floatingBall: boolean
  superPanel: PanelSettings
}

export interface CustomLaunch { id: string; name: string; path: string; icon: string | null }
export interface CommandPreference { enabled: boolean; aliases: string[]; shortcut: string | null; panel: boolean; order: number; inputMode: 'clipboard' | 'selection' | 'none' }
export interface ManagedCommand { command: CommandItem; source: string; pluginId: string | null; available: boolean; trigger: InstructionTrigger; preference: CommandPreference }

export interface CommandItem {
  id: string
  title: string
  subtitle: string
  kind: 'app' | 'plugin' | 'builtin' | 'calculator' | 'file' | 'directory'
  icon: string | null
  keywords: string[]
  matchedRanges?: [number, number][]
  source?: string
}

export interface SearchResult extends CommandItem {
  source: string
  group: 'direct' | 'action' | 'dynamic'
  value: string | null
}

export type CommandMenuSource = 'recent' | 'other'
export type CommandMenuAction = 'remove-recent' | 'pin' | 'unpin' | 'panel-pin' | 'panel-unpin' | 'reveal' | 'run-as-admin'
export type CommandMenuClose = 'dismiss' | 'restore' | 'tab-forward' | 'tab-backward'

export interface CommandMenuItem {
  action: CommandMenuAction
  label: string
}

export interface PluginFeature {
  code: string
  title: string
  commands?: string[]
  matches?: PluginMatchRule[]
  instructions?: PluginInstruction[]
}

export type PluginMatchRule = { type: 'text'; format: string | null } | { type: 'regex'; pattern: string } | { type: 'files'; extensions?: string[] | null } | { type: 'image' }

export type InstructionTrigger =
  | { type: 'command' }
  | { type: 'text'; format?: string | null; minLength?: number | null; maxLength?: number | null; exclude?: string | null }
  | { type: 'regex'; pattern: string; minLength?: number | null; maxLength?: number | null }
  | { type: 'files'; fileType?: 'file' | 'directory' | null; extensions: string[]; pattern?: string | null; minLength?: number | null; maxLength?: number | null }
  | { type: 'image' }
  | { type: 'window'; apps: string[]; classes: string[]; titlePattern?: string | null }

export interface PluginInstruction { id: string; label: string; trigger: InstructionTrigger }
export interface InstructionView extends PluginInstruction {
  commandId: string
  featureCode: string
  featureTitle: string
  enabled: boolean
  aliases: string[]
  pinned: boolean
  shortcut: string | null
  panel: boolean
  order: number
  inputMode: 'clipboard' | 'selection' | 'none'
}

export interface PluginFile { id: string; name: string; size: number; mime: string }
export interface ImageInput { width: number; height: number; thumbnail: string }
export interface InputSelection { id: string; type: 'files' | 'image'; files: PluginFile[]; label: string; image?: ImageInput }
export type LauncherClipboard = { type: 'text'; text: string; path: string | null } | { type: 'selection'; selection: InputSelection }
export interface ImagePreviewInfo { width: number; height: number }

export interface PluginNativeExtension {
  runtime?: 'executable' | 'node'
  executable: string
  platform: 'windows-x86_64'
  background: boolean
}

export interface PluginInfo {
  id: string
  name: string
  version: string
  description: string
  author: string
  enabled: boolean
  permissions: string[]
  features: PluginFeature[]
  icon: string | null
  sourceType: 'package' | 'directory' | 'bundled' | 'system'
  developmentPath: string | null
  autoReload: boolean
  native?: PluginNativeExtension | null
  nativeRunning: boolean
  issue: string | null
  dataVersion: number
}

export interface DevelopmentChange { id: string; error: string | null }
export interface DevelopmentStatus { kind: 'error' | 'permissions'; message: string }

export interface PluginDetails {
  browserRuntime: BrowserRuntimeStatus
  runtimeSettings: PluginRuntimeSettings
  runtimeCapabilities: { searchPush: boolean; startup: boolean }
  plugin: PluginInfo
  main: string
  engineRange: string
  apiVersion: string
  installedPath: string
}

export interface PluginRuntimeSettings {
  browserProcessMode: 'inherit' | 'shared' | 'isolated'
  nodePath: string | null
  autoDetach: boolean
  terminateOnExit: boolean
  runAtStartup: boolean
  allowSearchPush: boolean
}

export interface BrowserRuntimeStatus {
  global: boolean
  desiredShared: boolean
  actualShared: boolean | null
  pending: boolean
  supported: boolean
  reason: string | null
  cleanupPending: number
  cleanupError: string | null
}

export interface PluginLogEntry {
  id: number
  timestamp: number
  level: 'info' | 'warn' | 'error'
  source: string
  message: string
}

export type PluginDetailsTab = 'details' | 'logs' | 'history'

export interface PluginHistoryEntry {
  id: string
  version: string
  name: string
  createdAt: number
  reason: 'install' | 'reload' | 'automatic' | 'rollback'
  sourceType: PluginInfo['sourceType']
  permissions: string[]
  available: boolean
  issue: string | null
  dataVersion: number | null
  dataKeys: number | null
}

export interface PluginDataInfo {
  platformKeys: number
  platformBytes: number
  id: string
  name: string
  installed: boolean
  dataVersion: number
  targetVersion: number | null
  keys: number
  bytes: number
  oversized: boolean
  issue: string | null
  historySnapshots: number
  nativeDataPath: string
  nativeDataPresent: boolean
  cachePresent: boolean
}

export interface BackupPreview {
  token: string
  formatVersion: number
  hasSettings: boolean
  hasPins: boolean
  items: { id: string; dataVersion: number; targetVersion: number | null; keys: number; bytes: number; eligible: boolean; reason: string | null }[]
}

export interface RestorePoint {
  id: string
  createdAt: number
  settings: boolean
  pins: boolean
  pluginIds: string[]
  removedPluginIds: string[]
}

export interface RestoreResult {
  snapshot: Snapshot
  checkpointId: string
  warnings: string[]
}

export interface HostPlatform { os: string; arch: string; label: string; features: string[]; doubleCtrl: boolean; mouseGestures: boolean; selectionCapture: boolean; updater: boolean }

export interface Snapshot {
  hasSearchProviders?: boolean
  platform: HostPlatform
  version: string
  settings: Settings
  shortcutError: string | null
  autostartError: string | null
  commands: CommandItem[]
  plugins: PluginInfo[]
  pinnedIds: string[]
  recentIds: string[]
  dataDir: string
}

export interface PluginSession {
  id: string
  token: string
  name: string
  featureTitle: string
  windowLabel: string
}

export interface SessionView {
  session: PluginSession
  instructionLabel: string
  icon: string | null
  runtime: PluginRuntimeState
  subInput: string
  theme: string
  themeColor: ThemeColor
  development: boolean
  acceptsFiles: boolean
  visible: boolean
  minimized: boolean
  pinned: boolean
  lifecycle: 'loading' | 'initializing' | 'foreground' | 'background' | 'detached' | 'custom' | 'failed'
  apiVersion: number
  subInputVisible: boolean
  subInputPlaceholder: string
  subInputForwardKeys: string[]
  toolbarVisible: boolean
  toolbarTitle: string
}

export interface PluginRuntimeState {
  id: string
  token: string
  state: 'loading' | 'ready' | 'failed'
  pageReady: boolean
  kind: 'load' | 'initialization' | 'runtime' | 'unresponsive' | 'crash' | 'migration' | 'node' | null
  message: string
  autoReloadStopped: boolean
  debugging: boolean
}

export interface NativeTask {
  id: string
  revision: number
  generation: string
  cancelOverdue: boolean
  cancelWaitMs: number
  method: string
  state: 'running' | 'cancelling' | 'completed' | 'cancelled' | 'failed'
  progress: number | null
  message: string
  error?: string
}

export interface NativeStatus {
  id: string
  running: boolean
  background: boolean
  startedAt: number
  pid: number
  generation: string
  capabilities: { state: 'legacy' | 'unverified' | 'ready'; protocolVersion: number | null; features: string[] | null }
  tasks: NativeTask[]
}

export interface PluginReloadResult {
  snapshot: Snapshot
  session: PluginSession | null
}

export interface ExecuteResult {
  kind: 'launched' | 'copied' | 'navigate' | 'plugin' | 'updated'
  message?: string
  view?: 'plugins' | 'settings' | 'home' | 'functions' | 'shortcuts' | 'apps' | 'updates'
  plugin?: PluginSession
}

export interface PluginInspection {
  token: string | null
  path: string
  plugin: PluginInfo
  existingVersion: string | null
}
