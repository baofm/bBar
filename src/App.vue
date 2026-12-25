<script setup lang="ts">
import { acceptPlatform, isMac } from './platform'
import { isSubInputKey, subInputKey } from './subInputKeys'
import { applyAcrylicTransparency, applyMacosTransparency, applyTheme, applyThemeColor, applyTopbarAccentLine } from './appearance'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  AppWindow, ArrowLeft, ArrowUpRight, Check, ChevronRight, Code2,
  FileText, Image, Info, LoaderCircle, Paperclip, Pencil, Pin,
  RotateCw, Search, X, ExternalLink,
} from '@lucide/vue'
import BrandMark from './components/BrandMark.vue'
import CommandIcon from './components/CommandIcon.vue'
import CommandTile from './components/CommandTile.vue'
import CommandContextMenu from './components/CommandContextMenu.vue'
import TitleHighlight from './components/TitleHighlight.vue'
import PluginRuntimePanel from './components/PluginRuntimePanel.vue'
import PluginStatusIcon from './components/PluginStatusIcon.vue'
import { matchesShortcut, formatShortcut } from './shortcutKeys'
import type {
  CommandItem, CommandMenuClose, CommandMenuItem, CommandMenuSource, ExecuteResult, PluginDetailsTab, PluginRuntimeState, PluginSession,
  InputSelection, LauncherClipboard, SearchResult, Snapshot, SessionView,
} from './types'

type View = 'home' | 'plugin'
type Destination = 'home' | 'plugins' | 'apps' | 'settings' | 'data' | 'running' | 'schedules' | 'panel-settings' | 'functions' | 'shortcuts' | 'updates'
type CommandSection = { id: string; title: string; commands: CommandItem[]; collapsedLimit?: number }
type PathPaste = { expectedValue: string; applied: boolean; contextPath: string | null }
type CommandMenu = { id: string; title: string; source: CommandMenuSource; origin: HTMLElement; x: number; y: number; items: CommandMenuItem[] }

const desktop = isTauri()
const snapshot = shallowRef<Snapshot>()
const hydratedAppIcons = new Map<string, string>()
const view = ref<View>('home')
const query = ref('')
const contextPath = ref<string | null>(null)
const contextText = ref<string | null>(null)
const inputSelection = ref<InputSelection>()
const displayInputId = ref<string | null>(null)
const capturingInput = ref(false)
const pluginQuery = ref('')
const pluginSession = ref<PluginSession>()
const pluginRuntime = ref<PluginRuntimeState>()
const pluginState = ref<SessionView>()
const pendingPluginSession = shallowRef<{ session: PluginSession; restoreInput: boolean }>()
const searchResults = shallowRef<SearchResult[]>([])
const displayQuery = ref('')
const displayContextPath = ref<string | null>(null)
const displayContextText = ref<string | null>(null)
const selectedIndex = ref(0)
const expandedSections = ref(new Set<string>())
const viewportWidth = ref(window.innerWidth)
const availableWindowHeight = ref(window.screen.availHeight - 32)
const isComposing = ref(false)
const loading = ref(desktop)
const searching = ref(false)
const resolvingPath = ref(false)
const busy = ref<string | null>(null)
const commandMenu = shallowRef<CommandMenu>()
const bootError = ref('')
const searchInput = ref<HTMLInputElement>()
const topbar = ref<HTMLElement>()
const launcherBody = ref<HTMLElement>()
const windowHeight = ref(356)
const toast = ref<{ text: string; tone: 'success' | 'error' }>()
const settingsDiagnostics = ref<string[]>()
const systemTheme = window.matchMedia('(prefers-color-scheme: dark)')
const systemDark = ref(systemTheme.matches)
let searchRevision = 0
let inputRevision = 0
let captureRevision = 0
let launcherClipboardRevision: number | undefined
let launcherResetRevision = 0
let pendingCapturedInput: { selection: InputSelection; revision: number } | undefined
let snapshotRevision = 0
let runtimeRevision = 0
let sessionRequestRevision = 0
let pluginInputRevision = 0
let homeDisplay: { query: string; contextPath: string | null; contextText: string | null; inputId: string | null; results: SearchResult[]; expanded: Set<string> } = { query: '', contextPath: null, contextText: null, inputId: null, results: [], expanded: new Set() }
let pendingPathPaste: PathPaste | undefined
let searchDragMenuPending = false
let hiddenAt = 0
let pathResolution: Promise<boolean> | undefined
let toastTimeout: ReturnType<typeof setTimeout> | undefined
let queryTimeout: ReturnType<typeof setTimeout> | undefined
let pluginInputTimeout: ReturnType<typeof setTimeout> | undefined
const unlisteners: UnlistenFn[] = []
const launcherObserver = new ResizeObserver(([entry]) => {
  measureLauncher(entry.target)
})

const inputVisible = computed(() => view.value === 'home' || pluginRuntime.value?.state === 'ready' && pluginState.value?.runtime.state === 'ready' && pluginState.value.subInputVisible)
const pluginTransitionBusy = computed(() => busy.value?.startsWith('reload:') ?? false)
const showPluginIcon = computed(() => pluginRuntime.value?.state === 'ready' && busy.value !== `reload:${pluginSession.value?.token}`)
const activePlugin = computed(() => snapshot.value?.plugins.find(plugin => plugin.id === pluginSession.value?.id))
const pluginInstructionLabel = computed(() => pluginState.value?.instructionLabel || pluginSession.value?.featureTitle || '')
const pinned = computed(() => new Set(snapshot.value?.pinnedIds || []))
const searchQuery = computed(() => view.value === 'home' ? query.value : '')
const searchContextPath = computed(() => view.value === 'home' ? contextPath.value : null)
const searchContextText = computed(() => view.value === 'home' ? contextText.value : null)
const searchInputId = computed(() => view.value === 'home' ? inputSelection.value?.id ?? null : null)
const imageInput = computed(() => inputSelection.value?.type === 'image' ? inputSelection.value : undefined)
const searchPending = computed(() => searching.value || isComposing.value || resolvingPath.value || capturingInput.value)
const hasDisplayedSearch = computed(() => !!displayQuery.value.trim() || !!displayContextPath.value || displayContextText.value !== null || !!displayInputId.value)
const listMode = computed(() => snapshot.value?.settings.searchMode === 'list')
const gridColumns = computed(() => listMode.value ? 1 : viewportWidth.value <= 720 ? 7 : 8)
const placeholder = computed(() => ({
  home: inputSelection.value || contextPath.value || contextText.value !== null ? '筛选结果' : '搜索应用、插件，或粘贴内容…',
  plugin: pluginState.value?.subInputPlaceholder ?? '输入内容，交给当前工具…',
})[view.value])

const inputValue = computed({
  get: () => view.value === 'home' ? query.value : pluginQuery.value,
  set: (value: string) => {
    if (capturingInput.value) return
    if (pendingPathPaste) {
      if (!pendingPathPaste.applied && value === pendingPathPaste.expectedValue) pendingPathPaste.applied = true
      else cancelPathPaste()
    }
    if (view.value === 'home') query.value = value
    else if (view.value === 'plugin') {
      pluginQuery.value = value
      schedulePluginInput(value)
    }
  },
})

const sections = computed<CommandSection[]>(() => {
  if (!snapshot.value) return []
  if (listMode.value) return hasDisplayedSearch.value && searchResults.value.length
    ? [{ id: 'list', title: '搜索结果', commands: searchResults.value }]
    : []
  if (hasDisplayedSearch.value) {
    return [
      { id: 'direct', title: (displayInputId.value && imageInput.value) || displayContextPath.value || displayContextText.value !== null || searchResults.value.some(result => result.kind === 'file' || result.kind === 'directory') ? '匹配结果' : '搜索结果', commands: searchResults.value.filter(result => result.group === 'direct') },
      { id: 'action', title: displayContextText.value !== null || searchResults.value.some(result => result.id === 'builtin:open-url') ? '匹配结果' : displayInputId.value ? '可处理此内容的插件' : '用内容执行', commands: searchResults.value.filter(result => result.group === 'action') },
      { id: 'dynamic', title: '插件搜索结果', commands: searchResults.value.filter(result => result.group === 'dynamic') },
    ].filter(section => section.commands.length)
  }
  const byId = new Map(snapshot.value.commands.map(command => [command.id, command]))
  const recent = snapshot.value.recentIds.map(id => byId.get(id)).filter((command): command is CommandItem => !!command)
  const fixed = snapshot.value.pinnedIds.map(id => byId.get(id)).filter((command): command is CommandItem => !!command)
  const pluginCommands = new Set(snapshot.value.plugins.flatMap(plugin => plugin.features.flatMap(feature => {
    const base = `plugin:${plugin.id}:${feature.code}`
    return feature.instructions?.length
      ? feature.instructions.filter(item => item.trigger.type === 'command').map(item => item.id ? `${base}:${item.id}` : base)
      : [base]
  })))
  const quick = snapshot.value.commands.filter(command => command.kind !== 'plugin' || pluginCommands.has(command.id)).sort((a, b) => {
    const order = { plugin: 0, builtin: 1, app: 2, calculator: 3, file: 4, directory: 5 }
    return order[a.kind] - order[b.kind]
  }).slice(0, 8)
  return [
    {
      id: 'recent',
      title: recent.length ? '最近使用' : '开始使用',
      commands: snapshot.value.settings.showRecent ? (recent.length ? recent : quick) : [],
      collapsedLimit: recent.length ? gridColumns.value * 2 : gridColumns.value,
    },
    { id: 'pinned', title: '已固定', commands: fixed },
  ].filter(section => section.commands.length)
})

const displayedSections = computed(() => {
  let offset = 0
  return sections.value.map(section => {
    const total = section.commands.length
    const limit = section.collapsedLimit ?? gridColumns.value * 2
    const expandable = !listMode.value && (section.id === 'recent' || hasDisplayedSearch.value) && total > limit
    const expanded = expandable && expandedSections.value.has(section.id)
    const commands = expandable && !expanded ? section.commands.slice(0, limit) : section.commands
    const items = commands.map((command, index) => ({ command, index: offset + index }))
    offset += items.length
    return { ...section, items, total, expandable, expanded }
  })
})
const displayedCommands = computed(() => displayedSections.value.flatMap(section => section.items.map(item => item.command)))
const selectableCommands = displayedCommands
const selectedCommandId = computed(() => `command-${selectedIndex.value}`)
const launcherMaxHeight = computed(() => Math.min(listMode.value ? 64 + 48 * 10 : displayedSections.value.some(section => section.expanded) ? 660 : 520, availableWindowHeight.value))
function measureLauncher(element: Element) {
  if (view.value !== 'home' || pendingPluginSession.value) return
  windowHeight.value = Math.min(launcherMaxHeight.value, Math.max(listMode.value ? 64 : 200, 64 + Math.ceil(element.getBoundingClientRect().height)))
}

function notify(text: string, tone: 'success' | 'error' = 'success') {
  clearTimeout(toastTimeout)
  toast.value = { text, tone }
  toastTimeout = setTimeout(() => { toast.value = undefined }, tone === 'error' ? 7000 : 4000)
}

function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error)
}

function acceptSnapshot(value: Snapshot) {
  snapshotRevision += 1
  applyAppIcons(value.commands)
  acceptPlatform(value.platform)
  snapshot.value = value
}

async function refreshSnapshot() {
  const revision = ++snapshotRevision
  const next = await invoke<Snapshot>('get_snapshot')
  if (revision === snapshotRevision) {
    applyAppIcons(next.commands)
    acceptPlatform(next.platform)
    snapshot.value = next
  }
}

let snapshotRefreshTimer: ReturnType<typeof setTimeout> | undefined
function scheduleSnapshotRefresh() {
  snapshotRevision += 1
  clearTimeout(snapshotRefreshTimer)
  snapshotRefreshTimer = setTimeout(() => {
    snapshotRefreshTimer = undefined
    void refreshSnapshot().catch(error => notify(errorText(error), 'error'))
  }, 100)
}

function applyAppIcons(commands: CommandItem[]) {
  for (const command of commands) {
    const icon = hydratedAppIcons.get(command.id)
    if (icon) command.icon = icon
  }
}

let lastHydratedSnapshot: Snapshot | null = null
let dynamicSearchPending = false

function updateAppIcons(icons: Record<string, string>) {
  // Keep late snapshot/search responses from replacing hydrated icons with placeholders.
  for (const [id, icon] of Object.entries(icons)) hydratedAppIcons.set(id, icon)
  // Child tiles compare command props by identity. Replace changed commands as
  // well as the shallow refs so an already-rendered tile receives its new icon.
  const hydrate = <T extends CommandItem>(commands: T[]): T[] => commands.map(command => {
    const icon = hydratedAppIcons.get(command.id)
    return icon && icon !== command.icon ? { ...command, icon } : command
  })
  if (snapshot.value) {
    const next = { ...snapshot.value, commands: hydrate(snapshot.value.commands) }
    lastHydratedSnapshot = next
    snapshot.value = next
  }
  searchResults.value = hydrate(searchResults.value)
  homeDisplay.results = hydrate(homeDisplay.results)
}

async function action(name: string, perform: () => Promise<void>) {
  if (busy.value) return
  busy.value = name
  try { await perform() }
  catch (error) { notify(errorText(error), 'error') }
  finally { busy.value = null }
}

async function focusSearch() {
  await nextTick()
  if (pendingPluginSession.value || (view.value === 'plugin' && pluginRuntime.value?.state !== 'ready')) return
  if (inputVisible.value && !commandMenu.value) searchInput.value?.focus({ preventScroll: true })
}

async function acceptActivation(result: ExecuteResult) {
  if (result.plugin) await acceptPluginSession(result.plugin)
  if (result.message) notify(result.message)
  await refreshSnapshot()
}

function menuSource(index: number): CommandMenuSource {
  const section = displayedSections.value.find(section => section.items.some(item => item.index === index))
  return view.value === 'home' && !hasDisplayedSearch.value && section?.id === 'recent' && snapshot.value?.recentIds.includes(selectableCommands.value[index].id) ? 'recent' : 'other'
}

async function closeCommandMenu(mode: CommandMenuClose = 'dismiss') {
  const previous = commandMenu.value
  commandMenu.value = undefined
  if (!previous || mode === 'dismiss') return
  await nextTick()
  if (commandMenu.value || busy.value) return
  const origin = previous.origin.isConnected ? previous.origin : searchInput.value
  if (mode === 'tab-forward' || mode === 'tab-backward') {
    const controls = [...document.querySelectorAll<HTMLElement>('.app-shell button:not([disabled]), .app-shell input:not([disabled]), .app-shell a[href]')]
      .filter(element => element.tabIndex >= 0 && element.getClientRects().length)
    const index = origin ? controls.indexOf(origin) : -1
    const next = controls[index + (mode === 'tab-forward' ? 1 : -1)] || searchInput.value
    next?.focus({ preventScroll: true })
  } else origin?.focus({ preventScroll: true })
}

async function openCommandMenu(command: CommandItem, index: number, event?: MouseEvent) {
  if (!desktop || searchPending.value || busy.value) return
  const origin = document.getElementById(`command-${index}`)
  if (!origin || selectableCommands.value[index]?.id !== command.id) return
  const input = searchInput.value
  const bounds = origin.getBoundingClientRect()
  const request: CommandMenu = {
    id: command.id,
    title: command.title,
    source: menuSource(index),
    origin: input && document.activeElement === input ? input : document.getElementById(selectedCommandId.value) ?? origin,
    x: event?.clientX ?? bounds.left + 12,
    y: event?.clientY ?? bounds.bottom - 6,
    items: [],
  }
  commandMenu.value = request
  try {
    const items = await invoke<CommandMenuItem[]>('get_command_menu', { id: request.id, source: request.source })
    if (commandMenu.value !== request) return
    if (items.length) commandMenu.value = { ...request, items }
    else closeCommandMenu('restore')
  } catch (error) {
    if (commandMenu.value === request) {
      closeCommandMenu('restore')
      notify(errorText(error), 'error')
    }
  }
}

async function executeCommandMenu(item: CommandMenuItem) {
  const menu = commandMenu.value
  if (!menu || searchPending.value || busy.value) return
  let launched = false
  await action('command-menu', async () => {
    const result = await invoke<ExecuteResult>('execute_command_menu', { id: menu.id, source: menu.source, action: item.action })
    launched = result.kind === 'launched'
    if (result.message) notify(result.message)
    await refreshSnapshot()
  })
  closeCommandMenu()
  if (!launched && document.hasFocus()) focusSearch()
}

function dismissCommandMenu() { closeCommandMenu() }
function onVisibilityChanged() { if (document.hidden) closeCommandMenu() }
function onContentScroll(event: Event) {
  if (!(event.target instanceof Element) || !event.target.closest('.command-context-menu')) closeCommandMenu()
}

function cancelPathPaste() {
  pendingPathPaste = undefined
  pathResolution = undefined
  resolvingPath.value = false
}

async function resolvePathPaste(candidate: PathPaste) {
  try {
    const path = await invoke<string | null>('resolve_path', { text: candidate.expectedValue })
    if (pendingPathPaste !== candidate || !candidate.applied || view.value !== 'home' || isComposing.value || query.value !== candidate.expectedValue || contextPath.value !== candidate.contextPath) return false
    if (path) {
      contextPath.value = path
      query.value = ''
    }
    return true
  } catch (error) {
    if (pendingPathPaste === candidate) notify(errorText(error), 'error')
    return false
  } finally {
    if (pendingPathPaste === candidate) cancelPathPaste()
  }
}

function handlePaste(event: ClipboardEvent) {
  if (!desktop || !['home', 'plugin'].includes(view.value) || isComposing.value || event.defaultPrevented) return
  if (event.clipboardData && (event.clipboardData.files.length || [...event.clipboardData.types].includes('Files') || [...event.clipboardData.items].some(item => item.type.startsWith('image/')))) {
    event.preventDefault()
    void captureInput('clipboard')
    return
  }
  if (view.value === 'plugin' || inputSelection.value || contextText.value !== null) return
  const text = event.clipboardData?.getData('text/plain')
  if (!text) return
  const input = event.target as HTMLInputElement
  const start = input.selectionStart ?? input.value.length
  const end = input.selectionEnd ?? start
  const candidate = {
    expectedValue: `${input.value.slice(0, start)}${text}${input.value.slice(end)}`.replace(/[\r\n]/g, ''),
    applied: false,
    contextPath: contextPath.value,
  }
  pendingPathPaste = candidate
  resolvingPath.value = true
  pathResolution = resolvePathPaste(candidate)
}

async function editPath(selectAll = false) {
  const path = contextPath.value
  if (!path || busy.value || capturingInput.value) return
  cancelPathPaste()
  query.value = path
  contextPath.value = null
  await focusSearch()
  searchInput.value?.setSelectionRange(selectAll ? 0 : query.value.length, query.value.length)
}

async function editText(selectAll = false) {
  const text = contextText.value
  if (text === null || busy.value || capturingInput.value) return
  cancelPathPaste()
  query.value = text.replace(/[\r\n]/g, '')
  contextText.value = null
  await focusSearch()
  searchInput.value?.setSelectionRange(selectAll ? 0 : query.value.length, query.value.length)
}

async function releaseInput(id: string) {
  try { await invoke('clear_input', { id }) }
  catch (error) { notify(errorText(error), 'error') }
}

async function clearInputSelection() {
  if (busy.value || capturingInput.value) return
  captureRevision += 1
  capturingInput.value = false
  const current = inputSelection.value
  inputSelection.value = undefined
  const pending = pendingCapturedInput
  pendingCapturedInput = undefined
  if (current) await releaseInput(current.id)
  if (pending && pending.selection.id !== current?.id) await releaseInput(pending.selection.id)
  await focusSearch()
}

async function acceptCapturedInput(selection: InputSelection, revision: number) {
  if (revision !== captureRevision) { await releaseInput(selection.id); return }
  if (view.value === 'plugin') await leavePlugin()
  if (revision !== captureRevision) { await releaseInput(selection.id); return }
  const previous = inputSelection.value
  cancelPathPaste()
  contextPath.value = null
  contextText.value = null
  query.value = ''
  inputSelection.value = selection
  view.value = 'home'
  if (previous && previous.id !== selection.id) await releaseInput(previous.id)
  await focusSearch()
}

async function captureInput(source: 'files' | 'clipboard') {
  if (busy.value || capturingInput.value) return
  const revision = ++captureRevision
  capturingInput.value = true
  try {
    if (view.value === 'plugin' && pluginSession.value) {
      const accepted = await invoke<boolean>('capture_session_input', { token: pluginSession.value.token, source })
      if (!accepted && source === 'clipboard') notify('剪贴板中没有可处理的图片或文件')
      return
    }
    const selection = await invoke<InputSelection | null>('capture_input', { source })
    if (selection) await acceptCapturedInput(selection, revision)
    else if (revision === captureRevision && source === 'clipboard') notify('剪贴板中没有可处理的图片或文件')
  } catch (error) {
    if (revision === captureRevision) notify(errorText(error), 'error')
  } finally { if (revision === captureRevision) { capturingInput.value = false; await focusSearch() } }
}

async function captureLauncherClipboard() {
  if (view.value !== 'home' || busy.value || capturingInput.value || isComposing.value) return
  const revision = ++captureRevision
  launcherClipboardRevision = revision
  capturingInput.value = true
  try {
    const captured = await invoke<LauncherClipboard | null>('capture_launcher_clipboard')
    if (!captured) return
    if (captured.type === 'selection') {
      await acceptCapturedInput(captured.selection, revision)
      return
    }
    if (revision !== captureRevision) return
    const previous = inputSelection.value
    cancelPathPaste()
    inputSelection.value = undefined
    contextPath.value = captured.path
    contextText.value = captured.path ? null : captured.text
    query.value = ''
    if (previous) await releaseInput(previous.id)
  } catch (error) {
    if (revision === captureRevision) notify(errorText(error), 'error')
  } finally {
    if (launcherClipboardRevision === revision) launcherClipboardRevision = undefined
    if (revision === captureRevision) {
      capturingInput.value = false
      await focusSearch()
    }
  }
}

async function receivePanelInput(payload: { text: string; selection: InputSelection | null }) {
  if (payload.selection) { await receiveCapturedInput(payload.selection); return }
  if ((pluginSession.value || pendingPluginSession.value) && !await leavePlugin()) return
  const revision = ++captureRevision
  const previous = inputSelection.value
  cancelPathPaste()
  inputSelection.value = undefined
  contextPath.value = null
  contextText.value = payload.text || null
  query.value = ''
  view.value = 'home'
  if (previous) await releaseInput(previous.id)
  if (revision === captureRevision) { capturingInput.value = false; await focusSearch() }
}

async function receiveCapturedInput(selection: InputSelection) {
  const revision = ++captureRevision
  capturingInput.value = true
  const previous = pendingCapturedInput
  pendingCapturedInput = { selection, revision }
  if (previous && previous.selection.id !== selection.id) await releaseInput(previous.selection.id)
  await drainCapturedInput()
}

async function drainCapturedInput() {
  if (busy.value || !pendingCapturedInput) return
  const pending = pendingCapturedInput
  pendingCapturedInput = undefined
  try { await action('capture-drop', () => acceptCapturedInput(pending.selection, pending.revision)) }
  finally { if (pending.revision === captureRevision) { capturingInput.value = false; await focusSearch() } }
}

watch(busy, () => { void drainCapturedInput() })

function commitSearch(nextQuery: string, results: SearchResult[], nextContextPath: string | null = null, nextInputId: string | null = null, nextContextText: string | null = null) {
  closeCommandMenu()
  const hadResultFocus = document.activeElement?.matches('.command-activate, .application-open')
  if (displayQuery.value !== nextQuery || displayContextPath.value !== nextContextPath || displayInputId.value !== nextInputId || displayContextText.value !== nextContextText) expandedSections.value = new Set()
  applyAppIcons(results)
  searchResults.value = results
  displayQuery.value = nextQuery
  displayContextPath.value = nextContextPath
  displayContextText.value = nextContextText
  displayInputId.value = nextInputId
  selectedIndex.value = 0
  if (listMode.value && launcherBody.value) launcherBody.value.scrollTop = 0
  if (hadResultFocus) focusSearch()
}

async function search(revision = ++searchRevision, cancelled = cancelDynamicSearch(revision)) {
  const nextQuery = searchQuery.value
  const nextContextPath = searchContextPath.value
  const nextContextText = searchContextText.value
  const nextInputId = searchInputId.value
  if (isComposing.value) {
    searching.value = false
    return
  }
  if (!desktop || (!nextQuery.trim() && !nextContextPath && !nextInputId && nextContextText === null)) {
    commitSearch('', [])
    searching.value = false
    return
  }
  searching.value = true
  try {
    await cancelled
    if (revision !== searchRevision) return
    const results = await invoke<SearchResult[]>('search_commands', { query: nextQuery, scope: 'all', contextPath: nextContextPath, inputId: nextInputId, contextText: nextContextText })
    if (revision !== searchRevision) return
    commitSearch(nextQuery, results, nextContextPath, nextInputId, nextContextText)
    searching.value = false
    if (view.value === 'home' && snapshot.value?.hasSearchProviders) {
      dynamicSearchPending = true
      const dynamic = await invoke<SearchResult[]>('get_dynamic_results', { query: nextQuery, contextPath: nextContextPath, contextText: nextContextText, inputId: nextInputId, revision })
      if (revision === searchRevision) dynamicSearchPending = false
      if (revision !== searchRevision || view.value !== 'home') return
      const selected = selectableCommands.value[selectedIndex.value]?.id
      searchResults.value = [...results, ...dynamic]
      selectedIndex.value = Math.max(0, selectableCommands.value.findIndex(command => command.id === selected))
    }
  } catch (error) {
    if (revision === searchRevision) {
      commitSearch(nextQuery, [], nextContextPath, nextInputId, nextContextText)
      notify(errorText(error), 'error')
    }
  } finally {
    if (revision === searchRevision) {
      dynamicSearchPending = false
      searching.value = false
    }
  }
}

function cancelDynamicSearch(revision: number) {
  if (!desktop || !dynamicSearchPending) return Promise.resolve()
  dynamicSearchPending = false
  return invoke('cancel_dynamic_search', { revision }).catch(() => {})
}

function scheduleSearch() {
  const revision = ++searchRevision
  const cancelled = cancelDynamicSearch(revision)
  clearTimeout(queryTimeout)
  searching.value = false
  if (displayInputId.value !== searchInputId.value) commitSearch(searchQuery.value, [], searchContextPath.value, searchInputId.value, searchContextText.value)
  if (isComposing.value) return
  if (!desktop || (!searchQuery.value.trim() && !searchContextPath.value && !searchInputId.value && searchContextText.value === null)) {
    commitSearch('', [])
    return
  }
  searching.value = true
  queryTimeout = setTimeout(() => { void search(revision, cancelled) }, 45)
}

watch([searchQuery, view, isComposing, searchContextPath, searchInputId, searchContextText], ([, nextView], [, previousView]) => {
  inputRevision += 1
  closeCommandMenu()
  if (nextView !== previousView) {
    cancelPathPaste()
    if (previousView === 'home') homeDisplay = { query: displayQuery.value, contextPath: displayContextPath.value, contextText: displayContextText.value, inputId: displayInputId.value, results: searchResults.value, expanded: expandedSections.value }
    if (nextView === 'home') {
      commitSearch(homeDisplay.query, homeDisplay.results, homeDisplay.contextPath, homeDisplay.inputId, homeDisplay.contextText)
      expandedSections.value = homeDisplay.expanded
    } else {
      commitSearch('', [])
    }
  }
  scheduleSearch()
}, { flush: 'sync' })
watch(snapshot, next => {
  if (next && next === lastHydratedSnapshot) return
  closeCommandMenu()
  if (searchQuery.value.trim() || searchContextPath.value || searchInputId.value || searchContextText.value !== null) scheduleSearch()
})
watch(selectableCommands, commands => { selectedIndex.value = Math.min(selectedIndex.value, Math.max(0, commands.length - 1)) })
watch(gridColumns, () => {
  selectedIndex.value = 0
  if (document.activeElement?.closest('.command-grid')) focusSearch()
})
watch(launcherBody, element => {
  launcherObserver.disconnect()
  if (!element) return
  measureLauncher(element)
  launcherObserver.observe(element)
}, { flush: 'post' })
watch([windowHeight, view, () => !!pendingPluginSession.value], ([height, currentView, pending]) => {
  if (desktop && currentView !== 'plugin' && !pending) invoke('resize_window', { height }).catch(error => notify(errorText(error), 'error'))
})
watch([() => snapshot.value?.settings.theme, systemDark], ([theme]) => {
  if (theme) applyTheme(theme)
}, { immediate: true })
watch(() => snapshot.value?.settings.themeColor, color => {
  if (color) applyThemeColor(color)
}, { immediate: true })
watch(() => snapshot.value?.settings.topbarAccentLine, enabled => {
  if (enabled !== undefined) applyTopbarAccentLine(enabled)
}, { immediate: true })
function schedulePluginInput(value: string) {
  pluginInputRevision += 1
  clearTimeout(pluginInputTimeout)
  pluginInputTimeout = undefined
  if (view.value !== 'plugin' || isComposing.value) return
  const token = pluginSession.value?.token
  pluginInputTimeout = setTimeout(() => {
    pluginInputTimeout = undefined
    invoke('set_session_input', { token, value }).catch(error => notify(errorText(error), 'error'))
  }, 45)
}

function startComposition() {
  cancelPathPaste()
  isComposing.value = true
}

function finishComposition() {
  isComposing.value = false
  if (view.value === 'plugin') schedulePluginInput(pluginQuery.value)
}

function restoreLauncher(token?: string) {
  const current = pendingPluginSession.value?.session ?? pluginSession.value
  if (token && current?.token !== token) return
  pendingPluginSession.value = undefined
  sessionRequestRevision += 1
  clearTimeout(pluginInputTimeout)
  pluginInputTimeout = undefined
  runtimeRevision += 1
  pluginRuntime.value = undefined
  pluginState.value = undefined
  pluginSession.value = undefined
  settingsDiagnostics.value = undefined
  query.value = ''
  contextPath.value = null
  contextText.value = null
  view.value = 'home'
  pluginQuery.value = ''
  focusSearch()
}

async function leavePlugin() {
  clearTimeout(pluginInputTimeout)
  pluginInputTimeout = undefined
  const previous = pluginSession.value
  const token = pendingPluginSession.value?.session.token ?? previous?.token
  pendingPluginSession.value = undefined
  sessionRequestRevision += 1
  if (token) {
    if (previous?.token === token && pluginRuntime.value?.state === 'ready') await invoke('set_session_input', { token, value: pluginQuery.value })
    await invoke('session_action', { token, action: 'back' })
  }
  const unchanged = !pendingPluginSession.value && (!pluginSession.value || pluginSession.value === previous)
  if (unchanged) restoreLauncher()
  return unchanged
}

async function detachPlugin() {
  const session = pluginSession.value
  if (!session || busy.value || !pluginRuntime.value?.pageReady) return
  await action(`detach:${session.token}`, async () => {
    clearTimeout(pluginInputTimeout)
    await invoke('set_session_input', { token: session.token, value: pluginQuery.value })
    await invoke('detach_session', { token: session.token })
    if (pluginSession.value?.token === session.token) restoreLauncher()
  })
}
async function navigate(destination: Destination, action?: 'check') {
  if (pluginTransitionBusy.value || capturingInput.value || busy.value === 'capture-drop') return
  if (destination !== 'home') {
    try { await acceptPluginSession(await invoke<PluginSession>('open_settings', { destination: { page: destination, action } })) }
    catch (error) { notify(errorText(error), 'error') }
    return
  }
  if (pluginSession.value || pendingPluginSession.value) {
    try { if (!await leavePlugin()) return } catch (error) { notify(errorText(error), 'error'); return }
  }
  view.value = 'home'; selectedIndex.value = 0; focusSearch()
}

async function resetLauncher() {
  if (busy.value || (capturingInput.value && launcherClipboardRevision !== captureRevision) || document.querySelector('dialog[open]')) return
  launcherResetRevision += 1
  if (launcherClipboardRevision === captureRevision) {
    captureRevision += 1
    launcherClipboardRevision = undefined
    capturingInput.value = false
  }
  closeCommandMenu()
  await navigate('home')
  if (view.value !== 'home') return
  cancelPathPaste()
  query.value = ''
  contextPath.value = null
  contextText.value = null
  await clearInputSelection()
}

async function execute(command: CommandItem) {
  if (searchPending.value || commandMenu.value) return
  await action(`execute:${command.id}`, async () => {
    const submittedInputRevision = inputRevision
    const result = await invoke<ExecuteResult>('execute_command', { id: command.id, query: view.value === 'home' ? contextPath.value ?? contextText.value ?? query.value : '', inputId: searchInputId.value })
    if (result.kind === 'navigate' && result.view) await navigate(result.view)
    if (result.kind === 'plugin' && result.plugin) {
      pluginQuery.value = ''
      await acceptPluginSession(result.plugin)
      await focusSearch()
    }
    if (result.kind === 'launched' && inputRevision === submittedInputRevision) {
      query.value = ''
      contextPath.value = null
      contextText.value = null
    }
    if (result.message) notify(result.message)
    await refreshSnapshot()
  })
}

async function openPluginLogs() {
  if (pluginSession.value?.id === 'bbar.settings' && pluginRuntime.value?.state === 'failed') {
    await action('settings-diagnostics', async () => {
      const result = await invoke<{ logs: { level: string; message: string }[] }>('get_session_diagnostics', { token: pluginSession.value!.token })
      settingsDiagnostics.value = result.logs.map(entry => `[${entry.level}] ${entry.message}`)
    })
    return
  }
  await openPluginDetails('logs')
}

async function openPluginDevtools() {
  const plugin = activePlugin.value
  if (!plugin || plugin.sourceType !== 'directory' || pluginRuntime.value?.state === 'failed') return
  await action(`devtools:${plugin.id}`, async () => {
    await invoke('session_action', { token: pluginSession.value?.token, action: 'debug' })
  })
}
async function openPluginDetails(tab: PluginDetailsTab) {
  const plugin = activePlugin.value
  if (!plugin || busy.value) return
  await action('open-settings', async () => {
    await acceptPluginSession(await invoke<PluginSession>('open_settings', { destination: { page: 'plugins', pluginId: plugin.id, tab } }))
  })
}

function acceptPluginRuntime(state: PluginRuntimeState) {
  const pending = pendingPluginSession.value
  if (pending?.session.token === state.token && pending.session.id === state.id) void syncPluginRuntime(state.token, pending.restoreInput)
  const session = pluginSession.value
  if (!session || state.id !== session.id || state.token !== session.token) return
  if (pluginRuntime.value?.state === 'failed' && state.state !== 'failed') return
  if (!pending && state.state === 'ready' && pluginRuntime.value?.state === 'loading') void syncPluginRuntime(state.token, false)
  runtimeRevision += 1
  pluginRuntime.value = state
  if (state.state === 'failed') {
    clearTimeout(pluginInputTimeout)
    pluginInputTimeout = undefined
    if (state.autoReloadStopped) {
      const plugin = snapshot.value?.plugins.find(plugin => plugin.id === state.id)
      if (plugin) plugin.autoReload = false
    }
  }
}

async function syncPluginRuntime(token: string, restoreInput: boolean) {
  // Reload broadcasts sessions-changed between closing the old page and creating its replacement.
  if (busy.value === `reload:${token}`) return
  const pending = pendingPluginSession.value
  if (pending && pending.session.token !== token) return
  const request = ++sessionRequestRevision
  const revision = runtimeRevision
  const inputRevision = pluginInputRevision
  try {
    const state = await invoke<SessionView>('get_session', { token })
    if (request !== sessionRequestRevision || (pending ? pendingPluginSession.value !== pending : pluginSession.value?.token !== token)) return
    if (state.session.windowLabel !== 'main' || state.lifecycle === 'background') {
      restoreLauncher(token)
      return
    }
    if (pending) {
      const replacing = pluginSession.value?.token !== token
      if (replacing) {
        clearTimeout(pluginInputTimeout)
        pluginInputTimeout = undefined
        pluginRuntime.value = undefined
        pluginState.value = undefined
        pluginQuery.value = state.subInput
      }
      pluginSession.value = state.session
      pendingPluginSession.value = undefined
      pluginState.value = state
      if (replacing || revision === runtimeRevision) acceptPluginRuntime(state.runtime)
      view.value = 'plugin'
      return
    }
    pluginState.value = state
    if (restoreInput && inputRevision === pluginInputRevision && !isComposing.value) pluginQuery.value = state.subInput
    if (revision === runtimeRevision) acceptPluginRuntime(state.runtime)
  } catch (error) {
    if (request !== sessionRequestRevision) return
    if (pendingPluginSession.value === pending && pending) pendingPluginSession.value = undefined
    if (pending || pluginSession.value?.token === token) notify(errorText(error), 'error')
  }
}

async function acceptPluginSession(session: PluginSession) {
  if (session.windowLabel !== 'main') return
  const restoreInput = pluginSession.value?.token !== session.token
  pendingPluginSession.value = { session, restoreInput }
  await syncPluginRuntime(session.token, restoreInput)
}

async function recoverPluginRuntime(session: PluginSession) {
  if (pluginSession.value?.token !== session.token) return
  const revision = runtimeRevision
  try {
    const state = await invoke<PluginRuntimeState | null>('get_plugin_runtime')
    if (!state || state.id !== session.id || pluginSession.value?.token !== session.token || revision !== runtimeRevision) return
    pluginSession.value = { ...session, token: state.token }
    pluginRuntime.value = undefined
    acceptPluginRuntime(state)
  } catch (error) {
    if (pluginSession.value?.token === session.token) notify(errorText(error), 'error')
  }
}

async function reloadCurrentPlugin() {
  const session = pluginSession.value
  if (!session) return
  if (activePlugin.value?.sourceType === 'directory') {
    await action('reload-development', async () => {
      await acceptPluginSession(await invoke<PluginSession>('open_settings', { destination: { page: 'plugins', pluginId: activePlugin.value!.id, action: 'reload' } }))
    })
    return
  }
  await reloadPluginSession(session)
}

async function reloadPluginSession(session: PluginSession) {
  await action(`reload:${session.token}`, async () => {
    if (pluginInputTimeout !== undefined) {
      clearTimeout(pluginInputTimeout)
      pluginInputTimeout = undefined
      await invoke('set_session_input', { token: session.token, value: pluginQuery.value })
    }
    sessionRequestRevision += 1
    settingsDiagnostics.value = undefined
    try {
      const replacement = await invoke<PluginSession | null>('session_action', { token: session.token, action: 'reload' })
      if (replacement) await acceptPluginSession(replacement)
      else restoreLauncher()
    } catch (error) {
      await recoverPluginRuntime(session)
      throw error
    }
  })
}

async function pinCommand(command: CommandItem, value: boolean) {
  if (searchPending.value || commandMenu.value || command.kind === 'file' || command.kind === 'directory') return
  await action('pin', async () => {
    await invoke('set_pinned', { id: command.id, pinned: value })
    notify(value ? '已固定到首页' : '已取消固定')
  })
}

async function hideWindow() {
  closeCommandMenu()
  if (!desktop) return
  try { await invoke('hide_window') }
  catch (error) { notify(errorText(error), 'error') }
}

function isOverSearchText(input: HTMLInputElement, clientX: number) {
  if (!input.value) return false
  const style = getComputedStyle(input)
  const text = document.createElement('span')
  Object.assign(text.style, {
    position: 'fixed', visibility: 'hidden', whiteSpace: 'pre',
    font: style.font, letterSpacing: style.letterSpacing, wordSpacing: style.wordSpacing,
  })
  text.textContent = input.value
  document.body.append(text)
  // The input has no padding or border; keep a small margin for its end caret.
  const textRight = input.getBoundingClientRect().left + text.getBoundingClientRect().width - input.scrollLeft
  text.remove()
  return clientX <= textRight + 2
}

function startDrag(event: MouseEvent) {
  if (!desktop || (event.button !== 0 && event.button !== 2)) return
  if (isMac.value && (event.button === 2 || event.ctrlKey)) return
  const target = event.target as Element
  if (target.closest('button, a')) return
  if (target.closest('.search-field')) {
    if (isComposing.value || (target === searchInput.value && isOverSearchText(searchInput.value, event.clientX))) return
    event.preventDefault()
    event.stopPropagation()
    searchInput.value?.focus({ preventScroll: true })
    if (event.button === 2) {
      searchDragMenuPending = true
      invoke('start_right_drag').catch(error => notify(errorText(error), 'error'))
      return
    }
  } else {
    if (event.button !== 0 || target.closest('input')) return
    if (view.value === 'plugin' && !inputVisible.value) {
      event.preventDefault()
      topbar.value?.focus({ preventScroll: true })
    }
  }
  getCurrentWindow().startDragging().catch(error => notify(errorText(error), 'error'))
}

function resetSearchDragMenu() { searchDragMenuPending = false }
function resetSearchDragMenuForKeyboard(event: KeyboardEvent) {
  if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) resetSearchDragMenu()
}
function suppressSearchDragMenu(event: MouseEvent) {
  if (!searchDragMenuPending) return
  searchDragMenuPending = false
  event.preventDefault()
  event.stopPropagation()
}

async function activateSelected() {
  const resolution = pathResolution
  if (resolution && !await resolution) return
  const submittedQuery = searchQuery.value
  const submittedContextPath = searchContextPath.value
  const submittedContextText = searchContextText.value
  const submittedInputId = searchInputId.value
  const submittedView = view.value
  if (searching.value) {
    clearTimeout(queryTimeout)
    await search()
  }
  if (searchPending.value || searchQuery.value !== submittedQuery || searchContextPath.value !== submittedContextPath || searchContextText.value !== submittedContextText || searchInputId.value !== submittedInputId || view.value !== submittedView) return
  const command = selectableCommands.value[selectedIndex.value]
  if (command) await execute(command)
}

function focusSelectedCommand() {
  document.getElementById(selectedCommandId.value)?.focus({ preventScroll: true })
}

function toggleSection(id: string) {
  if (searchPending.value || busy.value || commandMenu.value) return
  const selectedId = displayedCommands.value[selectedIndex.value]?.id
  const expanded = new Set(expandedSections.value)
  const collapsing = expanded.has(id)
  if (collapsing) expanded.delete(id)
  else expanded.add(id)
  expandedSections.value = expanded
  const nextIndex = displayedCommands.value.findIndex(command => command.id === selectedId)
  selectedIndex.value = nextIndex >= 0 ? nextIndex : displayedSections.value.find(section => section.id === id)!.items.at(-1)!.index
  if (collapsing) nextTick(() => document.getElementById(`section-${id}`)?.scrollIntoView({ block: 'nearest' }))
}

function handleKeys(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || isComposing.value || event.keyCode === 229 || document.querySelector('dialog[open]')) return
  if (commandMenu.value) {
    event.preventDefault()
    if (event.key === 'Escape') closeCommandMenu('restore')
    return
  }
  const target = event.target as HTMLElement
  if (view.value === 'plugin' && matchesShortcut(event, snapshot.value?.settings.detachShortcut ?? 'Ctrl+D')) {
    event.preventDefault()
    void detachPlugin()
    return
  }
  if (view.value === 'home' && (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) {
    const row = target.closest('.command-tile, .application-row')
    const button = row?.querySelector<HTMLElement>('.command-activate, .application-open')
    const index = button ? Number(button.id.split('-').at(-1)) : selectedIndex.value
    if (row || target === searchInput.value || target === document.body) {
      event.preventDefault()
      const command = selectableCommands.value[index]
      if (command) openCommandMenu(command, index)
    }
    return
  }
  if (event.key === 'Escape') {
    event.preventDefault()
    if (pluginTransitionBusy.value || capturingInput.value) return
    if (pendingPluginSession.value) leavePlugin().catch(error => notify(errorText(error), 'error'))
    else if (view.value === 'plugin' && pluginRuntime.value?.state !== 'ready') leavePlugin().catch(error => notify(errorText(error), 'error'))
    else if (inputValue.value) {
      inputValue.value = ''
      focusSearch()
    }
    else if (view.value === 'home' && (inputSelection.value || capturingInput.value)) void clearInputSelection()
    else if (view.value === 'home' && contextPath.value) editPath()
    else if (view.value === 'home' && contextText.value !== null) editText()
    else if (view.value === 'plugin') leavePlugin().catch(error => notify(errorText(error), 'error'))
    else hideWindow()
    return
  }
  if (view.value === 'plugin' && event.key === 'Backspace' && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey
    && (inputVisible.value ? target === searchInput.value && !pluginQuery.value : target === topbar.value)) {
    event.preventDefault()
    if (!event.repeat && !pluginTransitionBusy.value && !capturingInput.value && !pendingPluginSession.value) {
      leavePlugin().catch(error => notify(errorText(error), 'error'))
    }
    return
  }
  if (view.value === 'plugin' && target === searchInput.value && pluginRuntime.value?.state === 'ready' && isSubInputKey(event, pluginState.value?.subInputForwardKeys)) {
    event.preventDefault()
    clearTimeout(pluginInputTimeout)
    pluginInputTimeout = undefined
    void invoke('forward_sub_input_key', { token: pluginSession.value?.token, value: pluginQuery.value, event: subInputKey(event) })
      .catch(error => notify(errorText(error), 'error'))
    return
  }
  if (view.value !== 'home' || !snapshot.value || event.altKey || event.ctrlKey || event.metaKey) return
  const fromInput = target === searchInput.value
  if (fromInput && event.key === 'Backspace' && view.value === 'home' && !query.value && inputSelection.value) {
    event.preventDefault()
    void clearInputSelection()
    return
  }
  if (fromInput && event.key === 'Backspace' && view.value === 'home' && contextPath.value && !query.value) {
    event.preventDefault()
    editPath(true)
    return
  }
  if (fromInput && event.key === 'Backspace' && view.value === 'home' && contextText.value !== null && !query.value) {
    event.preventDefault()
    void editText(true)
    return
  }
  const resultButton = target.closest('.command-activate, .application-open')
  if (!fromInput && !resultButton && target !== document.body) return
  const commands = selectableCommands.value
  if (event.key === 'Enter' || (event.key === ' ' && !event.shiftKey && view.value === 'home' && snapshot.value.settings.spaceToOpen && fromInput && !!commands.length)) {
    event.preventDefault()
    activateSelected()
    return
  }
  if (!['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight'].includes(event.key)) return
  if (fromInput && event.shiftKey) return
  if (fromInput && listMode.value && (event.key === 'ArrowLeft' || event.key === 'ArrowRight')) return
  event.preventDefault()
  if (!commands.length || searchPending.value || busy.value) return
  if (view.value === 'home' && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
    const columns = gridColumns.value
    const rows: number[][] = []
    for (const section of displayedSections.value) {
      for (let start = 0; start < section.items.length; start += columns) {
        rows.push(section.items.slice(start, start + columns).map(item => item.index))
      }
    }
    const row = rows.findIndex(items => items.includes(selectedIndex.value))
    if (row < 0) selectedIndex.value = rows[0]?.[0] ?? 0
    else {
      const column = rows[row].indexOf(selectedIndex.value)
      const next = rows[row + (event.key === 'ArrowDown' ? 1 : -1)]
      if (next) selectedIndex.value = next[Math.min(column, next.length - 1)]
    }
  } else {
    selectedIndex.value = Math.min(commands.length - 1, Math.max(0, selectedIndex.value + (['ArrowRight', 'ArrowDown'].includes(event.key) ? 1 : -1)))
  }
  if (resultButton) focusSelectedCommand()
  nextTick(() => document.getElementById(selectedCommandId.value)?.scrollIntoView({ block: 'nearest' }))
}

function onSystemThemeChanged(event: MediaQueryListEvent) { systemDark.value = event.matches }
async function onLauncherShown(clipboard: boolean) {
  const resetRevision = launcherResetRevision
  closeCommandMenu()
  const seconds = snapshot.value?.settings.autoClearSeconds ?? 0
  if (view.value === 'home' && seconds > 0 && hiddenAt && Date.now() - hiddenAt >= seconds * 1000 && !busy.value) {
    cancelPathPaste()
    query.value = ''
    contextPath.value = null
    contextText.value = null
    if (inputSelection.value) await clearInputSelection()
  }
  hiddenAt = 0
  if (clipboard && resetRevision === launcherResetRevision) await captureLauncherClipboard()
  await focusSearch()
}
function onWindowResize() {
  closeCommandMenu()
  viewportWidth.value = window.innerWidth
  availableWindowHeight.value = window.screen.availHeight - 32
}

async function initialize() {
  if (!desktop) return
  loading.value = true
  bootError.value = ''
  try {
    await refreshSnapshot()
  } catch (error) { bootError.value = errorText(error) }
  finally { loading.value = false }
  if (!bootError.value) await focusSearch()
}

onMounted(async () => {
  window.addEventListener('mousedown', resetSearchDragMenu, true)
  window.addEventListener('keydown', resetSearchDragMenuForKeyboard, true)
  window.addEventListener('contextmenu', suppressSearchDragMenu, true)
  window.addEventListener('keydown', handleKeys)
  window.addEventListener('resize', onWindowResize)
  window.addEventListener('blur', dismissCommandMenu)
  document.addEventListener('visibilitychange', onVisibilityChanged)
  document.addEventListener('scroll', onContentScroll, true)
  systemTheme.addEventListener('change', onSystemThemeChanged)
  if (desktop) {
    try {
      unlisteners.push(...await Promise.all([
        listen<{ clipboard: boolean }>('launcher-shown', event => { void onLauncherShown(event.payload.clipboard) }),
        listen('launcher-reset', () => { void resetLauncher().catch(error => notify(errorText(error), 'error')) }),
        listen('launcher-hidden', () => { hiddenAt = Date.now(); dismissCommandMenu(); searchRevision += 1; clearTimeout(queryTimeout); searching.value = false; void invoke('cancel_dynamic_search', { revision: searchRevision }).catch(() => {}) }),
        listen<ExecuteResult>('host-navigate', event => { if (event.payload.view) void navigate(event.payload.view) }),
        listen<string>('host-notice', event => notify(event.payload)),
        listen<InputSelection>('screen-input', event => { void (async () => { await navigate('home'); await receiveCapturedInput(event.payload) })().catch(error => notify(errorText(error), 'error')) }),
        listen<{ page: Destination; action?: 'check' }>('open-settings', event => { void navigate(event.payload.page, event.payload.action) }),
        listen<{ view: Destination }>('super-panel-navigate', event => { void navigate(event.payload.view) }),
        listen<{ text: string; selection: InputSelection | null }>('super-panel-input', event => { void receivePanelInput(event.payload).catch(error => notify(errorText(error), 'error')) }),
        listen<ExecuteResult>('plugin-activated', event => { void acceptActivation(event.payload).catch(error => notify(errorText(error), 'error')) }),
        listen('settings-changed', scheduleSnapshotRefresh),
        listen<number | null>('acrylic-transparency-changed', event => applyAcrylicTransparency(event.payload)),
        listen<number | null>('macos-transparency-changed', event => applyMacosTransparency(event.payload)),
        listen('catalog-changed', scheduleSnapshotRefresh),
        listen<Record<string, string>>('app-icons-changed', event => updateAppIcons(event.payload)),
        listen<InputSelection>('input-captured', event => { void receiveCapturedInput(event.payload).catch(error => notify(errorText(error), 'error')) }),
        listen<string>('theme-color-changed', event => applyThemeColor(event.payload)),
        listen<boolean>('topbar-accent-line-changed', event => applyTopbarAccentLine(event.payload)),
        listen<string>('input-error', event => notify(event.payload, 'error')),
        listen<PluginRuntimeState>('plugin-runtime', event => acceptPluginRuntime(event.payload)),
        listen<{ token: string }>('plugin-closed', event => restoreLauncher(event.payload.token)),
        listen<{ token: string }>('plugin-backgrounded', event => restoreLauncher(event.payload.token)),
        listen<PluginSession>('plugin-focused', event => { void acceptPluginSession(event.payload) }),
        listen('sessions-changed', () => {
          const pending = pendingPluginSession.value
          const token = pending?.session.token ?? pluginSession.value?.token
          if (token) void syncPluginRuntime(token, pending?.restoreInput ?? false)
        }),
        listen<{ token: string }>('plugin-detached', event => restoreLauncher(event.payload.token)),
        listen<PluginSession>('plugin-replaced', event => { if (event.payload.windowLabel === 'main') void acceptPluginSession(event.payload) }),
        listen<{ token: string; value: string; source: string | null }>('plugin-input', event => {
          if (event.payload.source !== 'main' && view.value === 'plugin' && pluginSession.value?.token === event.payload.token) {
            clearTimeout(pluginInputTimeout)
            pluginInputTimeout = undefined
            pluginInputRevision += 1
            pluginQuery.value = event.payload.value
          }
        }),
        listen<{ token: string; action: 'focus' | 'blur' | 'select' }>('plugin-input-action', async event => {
          if (pluginSession.value?.token !== event.payload.token) return
          await syncPluginRuntime(event.payload.token, false)
          await nextTick()
          if (pluginSession.value?.token === event.payload.token && !isComposing.value) searchInput.value?.[event.payload.action]()
        }),
      ]))
    } catch (error) { notify(errorText(error), 'error') }
  }
  await initialize()
})

onBeforeUnmount(() => {
  clearTimeout(snapshotRefreshTimer)
  window.removeEventListener('mousedown', resetSearchDragMenu, true)
  window.removeEventListener('keydown', resetSearchDragMenuForKeyboard, true)
  window.removeEventListener('contextmenu', suppressSearchDragMenu, true)
  launcherObserver.disconnect()
  window.removeEventListener('keydown', handleKeys)
  window.removeEventListener('resize', onWindowResize)
  window.removeEventListener('blur', dismissCommandMenu)
  document.removeEventListener('visibilitychange', onVisibilityChanged)
  document.removeEventListener('scroll', onContentScroll, true)
  systemTheme.removeEventListener('change', onSystemThemeChanged)
  unlisteners.forEach(unlisten => unlisten())
  clearTimeout(toastTimeout)
  clearTimeout(queryTimeout)
  clearTimeout(pluginInputTimeout)
})

watch(() => snapshot.value?.settings.acrylicTransparency, value => { if (value !== undefined) applyAcrylicTransparency(value) })
watch(() => snapshot.value?.settings.macosTransparency, value => { if (value !== undefined) applyMacosTransparency(value) })
</script>

<template>
  <div class="app-shell" :class="{ 'plugin-open': view === 'plugin', 'settings-open': view === 'plugin' && pluginSession?.id === 'bbar.settings' && pluginRuntime?.state === 'ready', 'path-context': view === 'home' && contextPath, 'text-context': view === 'home' && contextText !== null, 'image-context': view === 'home' && imageInput, 'command-executing': busy?.startsWith('execute:') || busy === 'command-menu' || busy === 'pin' }">
    <header ref="topbar" class="topbar" :tabindex="view === 'plugin' && !inputVisible ? -1 : undefined" @mousedown="startDrag">
      <Search v-if="view === 'home' && snapshot?.settings.showSearchIcon !== false && !contextPath && !inputSelection && contextText === null" class="search-symbol" :size="23" :stroke-width="1.6" />
      <button v-if="view === 'home' && imageInput" class="image-input-thumbnail" :title="imageInput.image ? `${imageInput.image.width} × ${imageInput.image.height}` : '图片附件'" aria-label="图片附件，点击筛选结果" @click="focusSearch">
        <img v-if="imageInput.image" :src="imageInput.image.thumbnail" alt="已粘贴的图片" draggable="false" />
        <Image v-else :size="23" aria-label="图片附件" />
      </button>
      <div v-else-if="view === 'home' && inputSelection" class="attachment-tag" :title="inputSelection.files.map(file => file.name).join('\n')"><Paperclip :size="15" /><span>{{ inputSelection.label }}</span><button class="icon-button small" title="清除附件" aria-label="清除附件" :disabled="!!busy || capturingInput" @click="clearInputSelection"><X :size="13" /></button></div>
      <button v-if="view === 'home' && contextPath" class="path-tag" :title="contextPath" aria-label="编辑路径" :disabled="!!busy || capturingInput" @click="editPath()"><span>{{ contextPath }}</span><Pencil :size="13" /></button>
      <button v-else-if="view === 'home' && contextText !== null" class="text-tag" :title="contextText" aria-label="编辑已复制的文字" :disabled="!!busy || capturingInput" @click="editText()"><span>{{ contextText }}</span><Pencil :size="13" /></button>
      <div v-if="view === 'plugin'" class="plugin-capsule">
        <div class="plugin-capsule-identity" :title="pluginSession?.name">
          <CommandIcon kind="plugin" :icon="pluginState?.icon ?? activePlugin?.icon" />
          <span class="plugin-capsule-name">{{ pluginSession?.name }}</span>
        </div>
        <span v-if="pluginInstructionLabel" class="plugin-capsule-feature" :title="pluginInstructionLabel">{{ pluginInstructionLabel }}</span>
        <button class="icon-button plugin-capsule-close" aria-label="返回搜索" title="退出插件，返回搜索" :disabled="pluginTransitionBusy" @click="navigate('home')"><X :size="16" :stroke-width="1.5" /></button>
      </div>
      <div v-if="inputVisible" class="search-field" @contextmenu.prevent.stop>
        <input
          ref="searchInput"
          v-model="inputValue"
          :placeholder="placeholder"
          :disabled="!desktop || loading || !snapshot || pluginTransitionBusy || capturingInput || (view === 'plugin' && pluginRuntime?.state === 'failed')"
          :aria-label="view === 'home' && !contextPath && !inputSelection && contextText === null ? '搜索应用和插件' : placeholder"
          :aria-controls="view === 'home' ? 'command-results' : undefined"
          :aria-activedescendant="view === 'home' && selectableCommands.length ? selectedCommandId : undefined"
          autocomplete="off"
          autocapitalize="off"
          spellcheck="false"
          @paste="handlePaste"
          @compositionstart="startComposition"
          @compositionend="finishComposition"
        />
        <button v-if="inputValue" class="icon-button clear-button" aria-label="清空搜索" :disabled="pluginTransitionBusy || capturingInput || (view === 'plugin' && pluginRuntime?.state === 'failed')" @click="inputValue = ''; focusSearch()"><X :size="15" /></button>
      </div>
      <div v-else class="header-spacer" />
      <div class="header-actions">
        <template v-if="view === 'plugin' && activePlugin">
          <button v-if="activePlugin.permissions.includes('files:binary')" class="icon-button" title="选择文件交给当前页面（图片可直接粘贴）" aria-label="选择文件交给当前页面" :disabled="!!busy || capturingInput || pluginRuntime?.state !== 'ready'" @click="captureInput('files')"><Paperclip :size="16" /></button>
          <button class="icon-button" :title="`分离为独立窗口（${formatShortcut(snapshot?.settings.detachShortcut ?? 'Ctrl+D', isMac)}）`" aria-label="分离为独立窗口" :disabled="!!busy || !pluginRuntime?.pageReady" @click="detachPlugin"><ExternalLink :size="16" /></button>
          <span v-if="pluginRuntime?.debugging" class="plugin-debugging-label" role="status">调试中</span>
          <button v-if="activePlugin.sourceType === 'directory'" class="icon-button" :class="{ active: pluginRuntime?.debugging }" :title="pluginRuntime?.debugging ? '结束调试并恢复故障监测' : '开发调试：暂停失焦隐藏与故障监测'" :aria-label="pluginRuntime?.debugging ? '结束调试并恢复故障监测' : '开发调试：暂停失焦隐藏与故障监测'" :aria-pressed="!!pluginRuntime?.debugging" :disabled="!!busy || pluginRuntime?.state === 'failed'" @click="openPluginDevtools"><Code2 :size="16" /></button>
          <button class="icon-button" title="重新加载当前页面" aria-label="重载当前插件" :disabled="!!busy" @click="reloadCurrentPlugin"><RotateCw :size="16" /></button>
          <button class="icon-button" title="查看当前插件日志" aria-label="查看当前插件日志" :disabled="!!busy" @click="openPluginLogs"><FileText :size="16" /></button>
        </template>
        <span v-if="view === 'plugin' && activePlugin" class="header-divider" />
        <button class="brand-button" :title="view === 'plugin' ? `${pluginSession?.name} · 设置` : 'bBar · 设置'" aria-label="打开 bBar 设置" :disabled="!snapshot || (!!busy && busy !== 'settings') || capturingInput" @click="navigate('settings')">
          <PluginStatusIcon v-if="view === 'plugin'" :loading="pluginRuntime?.state === 'loading'" :animation="snapshot?.settings.pluginLoadingAnimation">
            <Transition name="plugin-icon">
              <CommandIcon v-if="showPluginIcon" kind="plugin" :icon="pluginState?.icon ?? activePlugin?.icon" />
              <BrandMark v-else />
            </Transition>
            <span v-if="pluginRuntime?.state === 'loading'" class="sr-only" role="status">{{ pluginSession?.name }}正在加载</span>
          </PluginStatusIcon>
          <BrandMark v-else />
        </button>
      </div>
    </header>

    <main v-if="!desktop || loading || bootError" class="boot-state">
      <LoaderCircle v-if="loading" class="spin" :size="26" :stroke-width="1.5" />
      <template v-else><BrandMark /><h1>{{ bootError ? '工作空间暂时未能打开' : '在桌面上，随时就绪' }}</h1></template>
      <p>{{ loading ? '正在准备你的工作空间…' : bootError || '请从 bBar 桌面应用打开，使用快捷键随时唤起。' }}</p>
      <button v-if="bootError" class="button secondary" @click="initialize"><RotateCw :size="14" />重新加载</button>
    </main>


    <main v-else-if="view === 'home'" id="command-results" class="launcher-content" :class="{ 'launcher-list': listMode }" :aria-busy="searchPending" :style="{ '--command-columns': gridColumns, '--launcher-max-height': `${launcherMaxHeight}px` }">
      <div ref="launcherBody" class="launcher-body" :class="{ 'hide-selected-indicator': snapshot?.settings.showSelectedIndicator === false }">
        <section v-for="section in displayedSections" :key="section.id" class="command-section">
          <div v-if="!listMode" :id="`section-${section.id}`" class="section-heading">
            <h2 v-if="section.expandable" class="section-toggle-heading">
              <button class="section-toggle" :aria-expanded="section.expanded" :aria-controls="`grid-${section.id}`" :disabled="!!busy" :aria-disabled="!!busy || searchPending" @click="toggleSection(section.id)">
                <span>{{ section.title }}</span>
                <span class="section-action">{{ section.expanded ? '收起' : '展开' }} ({{ section.total }})<ChevronRight :size="13" :class="{ 'section-expanded': section.expanded }" /></span>
              </button>
            </h2>
            <h2 v-else-if="section.id === 'recent'" class="section-toggle-heading">
              <button class="section-toggle" :disabled="!!busy" @click="navigate('apps')">
                <span>{{ section.title }}</span>
                <span class="section-action">全部应用<ChevronRight :size="13" /></span>
              </button>
            </h2>
            <template v-else>
              <h2>{{ section.title }}</h2>
              <span v-if="hasDisplayedSearch" class="section-count">{{ section.total }}</span>
            </template>
          </div>
          <div :id="`grid-${section.id}`" class="command-grid">
            <CommandTile v-for="item in section.items" :key="`${section.id}:${item.command.id}`" :command="item.command" :index="item.index" :selected="selectedIndex === item.index" :busy="!!busy" :pending="searchPending || !!commandMenu" :detailed="listMode" @execute="execute" @menu="openCommandMenu(item.command, item.index, $event)" />
          </div>
        </section>

        <section v-if="!listMode && !hasDisplayedSearch && !pinned.size" class="command-section">
          <div class="section-heading"><h2>已固定</h2></div>
          <div class="empty-pinned"><span class="pin-empty-icon"><Pin :size="17" :stroke-width="1.5" /></span><div><span>常用工具，留在手边</span><p>右键点击工具，选择固定即可。</p></div></div>
        </section>

        <div v-if="hasDisplayedSearch && !displayedCommands.length" class="empty-state search-empty">
          <Search :size="27" :stroke-width="1.3" />
          <h2>{{ displayInputId && imageInput ? '没有找到匹配的图片动作' : displayInputId || displayContextText !== null ? '没有可处理此内容的插件' : displayContextPath ? '没有找到匹配的动作' : '没有找到匹配的工具' }}</h2>
          <p>{{ displayInputId && imageInput ? '清空筛选词，或搜索已安装插件的图片功能。' : displayInputId ? '清空筛选词，或安装支持此文件类型的插件。' : displayContextText !== null ? '清空筛选词，或安装支持此类文字的插件。' : displayContextPath ? '试试“文件”或已安装插件的动作名称。' : '试试应用名称、拼音首字母，或已安装插件的命令。' }}</p>
          <button class="text-button" @click="navigate('plugins')">查看我的插件<ArrowUpRight :size="14" /></button>
        </div>
      </div>
    </main>

    <main v-else-if="view === 'plugin'" class="plugin-viewport" :aria-label="pluginInstructionLabel">
      <section v-if="settingsDiagnostics" class="session-diagnostics"><div class="page-heading"><h1>设置日志</h1><button class="button secondary" @click="settingsDiagnostics = undefined">返回</button></div><pre>{{ settingsDiagnostics.join('\n') || '暂无日志' }}</pre></section>
      <PluginRuntimePanel v-else-if="pluginSession && pluginRuntime?.state === 'failed'" :session="pluginSession" :runtime="pluginRuntime" :busy="!!busy" @restart="reloadPluginSession(pluginSession)" @logs="openPluginLogs" @history="openPluginDetails('history')" @back="navigate('home')" />
      <span v-else-if="pluginRuntime?.state === 'ready'" class="sr-only">{{ pluginInstructionLabel }} 已打开</span>
    </main>

    <CommandContextMenu v-if="commandMenu" :title="commandMenu.title" :items="commandMenu.items" :x="commandMenu.x" :y="commandMenu.y" :busy="busy === 'command-menu'" @close="closeCommandMenu" @execute="executeCommandMenu" />

    <Transition name="toast"><div v-if="toast" class="toast-message" :class="toast.tone" role="status"><Info v-if="toast.tone === 'error'" :size="16" /><Check v-else :size="16" /><span :title="toast.text">{{ toast.text }}</span><button class="icon-button small" aria-label="关闭提示" @click="toast = undefined"><X :size="13" /></button></div></Transition>

  </div>
</template>
