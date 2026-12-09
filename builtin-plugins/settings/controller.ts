import { acceptPlatform, isMac } from '../../src/platform'
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { invoke, listen, type UnlistenFn } from '../../src/management'
import { applyTheme, applyThemeColor, applyTopbarAccentLine, applyAcrylicTransparency, applyMacosTransparency, applyWindowAppearance, type WindowAppearance } from '../../src/appearance'
import { initializeShortcutRecorder } from '../../src/shortcutRecorder'
import type { CommandItem, CommandMenuItem, CommandMenuSource, DevelopmentStatus, ExecuteResult, PluginDetailsTab, PluginHistoryEntry, PluginInfo, PluginInspection, PluginReloadResult, SearchResult, Settings, Snapshot } from '../../src/types'
import type { PanelSettings } from '../../src/superPanelTypes'
import type { EnterContext } from '../../bbar-plugin-dev/sdk'

export type Page = 'plugins' | 'apps' | 'running' | 'schedules' | 'settings' | 'panel-settings' | 'data' | 'functions' | 'shortcuts' | 'updates'
type Destination = { page: Page; pluginId?: string; tab?: PluginDetailsTab; action?: string }
declare global { interface Window { __BBAR_CONTEXT__?: EnterContext } }
function destination(context?: EnterContext): Destination {
  if (typeof context?.payload === 'string') {
    try {
      const route = JSON.parse(context.payload)
      return { ...route, page: route.page ?? 'settings' }
    } catch { /* Fall back to the default entry. */ }
  }
  return { page: 'settings' }
}
type Change = Omit<Partial<Settings>, 'superPanel'> & { superPanel?: Partial<PanelSettings> }
const merge = (settings: Settings, change: Change): Settings => ({ ...settings, ...change, superPanel: { ...settings.superPanel, ...change.superPanel } })
const message = (error: unknown) => error instanceof Error ? error.message : typeof error === 'object' && error && 'message' in error ? String(error.message) : String(error)

export function useSettings(waitForPage: () => Promise<void>) {
  const initialRoute = destination(window.__BBAR_CONTEXT__)
  const snapshot = ref<Snapshot>(), view = ref<Page>(initialRoute.page), managerQuery = ref(''), busy = ref<string | null>(null), bootError = ref('')
  const selectedPluginId = ref<string | null>(initialRoute.pluginId ?? null), pluginDetailsTab = ref<PluginDetailsTab>(initialRoute.tab ?? 'details')
  const sidebarEntry = ref(0)
  const updateCheckRequested = ref(false)
  const developmentStatus = ref<Record<string, DevelopmentStatus>>({})
  const changes = ref<Change[]>([]), transparencyPreview = ref<number>(), panelError = ref<string | null>(null)
  const displayedSettings = computed(() => snapshot.value ? changes.value.reduce(merge, snapshot.value.settings) : undefined)
  const inspection = ref<PluginInspection>(), inspectionMode = ref<'install' | 'reload'>('install'), reloadApproval = ref<{ id: string; grantedPermissions: string[] }>()
  const removal = ref<PluginInfo>(), removeData = ref(false), stoppingNative = ref<PluginInfo>(), stopNativeError = ref('')
  const rollback = ref<{ plugin: PluginInfo; entry: PluginHistoryEntry }>(), rollbackError = ref(''), restoreRollbackData = ref(false)
  const rollbackHasNewPermissions = computed(() => !!rollback.value?.entry.permissions.some(permission => !rollback.value?.plugin.permissions.includes(permission)))
  const inspectionBusy = computed(() => !!busy.value)
  const toast = ref<{ text: string; tone: 'success' | 'error' }>(), selectedIndex = ref(0)
  const matchingApps = ref<CommandItem[]>([]), searchPending = ref(false), displayQuery = ref('')
  const commandMenu = ref<{ id: string; title: string; source: CommandMenuSource; items: CommandMenuItem[]; x: number; y: number }>()
  const pinned = computed(() => new Set(snapshot.value?.pinnedIds ?? [])), pluginCount = computed(() => snapshot.value?.plugins.filter(plugin => plugin.id !== 'bbar.settings').length ?? 0)
  const unlisteners: UnlistenFn[] = []
  let disposed = false, revision = 0, searchRevision = 0, toastTimer: ReturnType<typeof setTimeout> | undefined, changeTimer: ReturnType<typeof setTimeout> | undefined
  function notify(text: string, tone: 'success' | 'error' = 'success') { toast.value = { text, tone }; clearTimeout(toastTimer); toastTimer = setTimeout(() => { toast.value = undefined }, 4500) }
  function acceptSnapshot(value: Snapshot) { revision++; acceptPlatform(value.platform); snapshot.value = value }
  // Returns a function that applies the snapshot unless a newer request or snapshot superseded it.
  async function requestSnapshot() {
    const request = ++revision
    const value = await invoke<Snapshot>('get_snapshot')
    return () => { if (!disposed && request === revision) { acceptPlatform(value.platform); snapshot.value = value; bootError.value = '' } }
  }
  async function refreshSnapshot() { (await requestSnapshot())() }
  // A settings change emits both settings-changed and catalog-changed; fetch one snapshot for both.
  function refreshAfterChange() {
    if (changeTimer) return
    changeTimer = setTimeout(() => { changeTimer = undefined; void refreshSnapshot().catch(error => notify(message(error), 'error')) }, 100)
  }
  async function action(name: string, run: () => Promise<void>) {
    if (busy.value) return
    busy.value = name
    try { await run() } catch (error) { notify(message(error), 'error') } finally { busy.value = null }
  }
  function navigate(page: Page) { if (busy.value || inspection.value || removal.value || rollback.value || stoppingNative.value) return; view.value = page; selectedPluginId.value = null; managerQuery.value = ''; commandMenu.value = undefined }
  function selectPlugin(id: string | null) { selectedPluginId.value = id; pluginDetailsTab.value = 'details' }
  const focusSearch = () => window.bbar.focusSubInput().catch(error => notify(message(error), 'error'))
  async function execute(command: CommandItem) {
    await action('execute', async () => {
      const result = await invoke<ExecuteResult>('execute_command', { id: command.id, query: managerQuery.value })
      if (result.kind === 'navigate' && result.view) { view.value = result.view as Page; selectedPluginId.value = null }
      if (result.message) notify(result.message)
    })
  }
  async function runPlugin(plugin: PluginInfo, code?: string) {
    if (plugin.sourceType === 'system') { navigate('settings'); return }
    const featureCode = code?.split(':')[0]
    const features = featureCode ? plugin.features.filter(item => item.code === featureCode) : plugin.features
    for (const feature of features) {
      const prefix = `plugin:${plugin.id}:${feature.code}`
      const ids = code?.includes(':') ? [`plugin:${plugin.id}:${code}`]
        : feature.instructions?.length ? feature.instructions.filter(item => item.trigger.type === 'command')
          .sort((a, b) => Number(b.id === 'open') - Number(a.id === 'open')).map(item => `${prefix}:${item.id}`) : [prefix]
      const command = ids.map(id => snapshot.value?.commands.find(item => item.id === id)).find(item => item)
      if (command) { await execute(command); return }
    }
    notify('此插件没有可直接打开的已启用普通功能，请在主搜索中提供匹配内容后使用。', 'error')
  }
  async function choosePlugin(kind: 'package' | 'directory') { await action('choose-plugin', async () => { inspectionMode.value = 'install'; reloadApproval.value = undefined; inspection.value = await invoke<PluginInspection | null>('choose_plugin', { kind }) || undefined }) }
  async function cancelInspection() { await action('cancel-install', async () => { if (inspection.value?.token) await invoke('cancel_plugin_install', { token: inspection.value.token }); inspection.value = undefined; reloadApproval.value = undefined }) }
  async function installPlugin() {
    const candidate = inspection.value
    if (!candidate) return
    await action('install', async () => {
      if (inspectionMode.value === 'reload' && reloadApproval.value) {
        const result = await invoke<PluginReloadResult>('reload_plugin', { id: reloadApproval.value.id, approvedPermissions: candidate.plugin.permissions, previewToken: candidate.token })
        acceptSnapshot(result.snapshot)
      } else acceptSnapshot(await invoke<Snapshot>('install_plugin', { token: candidate.token, approvedPermissions: candidate.plugin.permissions }))
      inspection.value = undefined; reloadApproval.value = undefined; notify('插件已更新')
    })
  }
  async function requestPluginReload(plugin: PluginInfo) {
    await action('inspect-reload', async () => {
      const candidate = await invoke<PluginInspection>('inspect_development_plugin', { id: plugin.id })
      if (!candidate.plugin.permissions.some(permission => !plugin.permissions.includes(permission)) && candidate.plugin.dataVersion === plugin.dataVersion) {
        try { const result = await invoke<PluginReloadResult>('reload_plugin', { id: plugin.id, previewToken: candidate.token }); acceptSnapshot(result.snapshot); notify('插件已重载') }
        finally { if (candidate.token) await invoke('cancel_plugin_install', { token: candidate.token }) }
        return
      }
      inspectionMode.value = 'reload'; reloadApproval.value = { id: plugin.id, grantedPermissions: plugin.permissions }; inspection.value = candidate
    })
  }
  async function togglePlugin(plugin: PluginInfo) { await action('toggle', async () => acceptSnapshot(await invoke<Snapshot>('set_plugin_enabled', { id: plugin.id, enabled: !plugin.enabled }))) }
  async function toggleAutoReload(plugin: PluginInfo) { await action('watch', async () => acceptSnapshot(await invoke<Snapshot>('set_plugin_auto_reload', { id: plugin.id, enabled: !plugin.autoReload }))) }
  function requestRemoval(plugin: PluginInfo) { if (!busy.value) { removal.value = plugin; removeData.value = false } }
  async function uninstallPlugin() {
    const plugin = removal.value
    if (!plugin) return
    await action('uninstall', async () => {
      try { acceptSnapshot(await invoke<Snapshot>('uninstall_plugin', { id: plugin.id, removeData: removeData.value })) }
      catch (error) {
        await refreshSnapshot()
        if (snapshot.value?.plugins.some(item => item.id === plugin.id)) throw error
        notify(message(error), 'error'); removal.value = undefined; view.value = 'data'; return
      }
      removal.value = undefined; notify(`${plugin.name} 已卸载`)
    })
  }
  function stopPluginNative(plugin: PluginInfo) { stoppingNative.value = plugin; stopNativeError.value = '' }
  async function confirmStopNative() { if (stoppingNative.value) await action('stop', async () => { try { acceptSnapshot(await invoke<Snapshot>('stop_plugin_native', { id: stoppingNative.value!.id })); stoppingNative.value = undefined } catch (error) { stopNativeError.value = message(error) } }) }
  function requestRollback(plugin: PluginInfo, entry: PluginHistoryEntry) { rollback.value = { plugin, entry }; rollbackError.value = ''; restoreRollbackData.value = false }
  async function rollbackPlugin() {
    const candidate = rollback.value
    if (!candidate) return
    await action(`rollback:${candidate.plugin.id}`, async () => {
      try {
        acceptSnapshot(await invoke<Snapshot>('rollback_plugin', { id: candidate.plugin.id, historyId: candidate.entry.id, restoreData: restoreRollbackData.value, approvedPermissions: candidate.entry.permissions }))
        selectedPluginId.value = candidate.plugin.id; pluginDetailsTab.value = 'history'; rollback.value = undefined; notify('插件版本已回退')
      } catch (error) { rollbackError.value = message(error) }
    })
  }
  async function saveSettings(change: Change) {
    if (!snapshot.value || busy.value && busy.value !== 'settings') return
    changes.value.push(change)
    if (busy.value === 'settings') return
    await action('settings', async () => {
      while (changes.value.length) {
        const next = changes.value[0]!
        try {
          acceptSnapshot(await invoke<Snapshot>('patch_settings', { change: next }))
          panelError.value = await invoke<string | null>('get_super_panel_error')
        } catch (error) { notify(message(error), 'error') }
        finally { changes.value.shift() }
      }
    })
  }
  async function pinCommand(command: CommandItem, value: boolean) { await action('pin', async () => { await invoke('set_pinned', { id: command.id, pinned: value }) }) }
  async function refreshApps() { await action('refresh', async () => acceptSnapshot(await invoke<Snapshot>('refresh_apps'))) }
  async function previewSuperPanel() { await invoke('show_super_panel') }
  function closeCommandMenu() { commandMenu.value = undefined }
  async function openCommandMenu(command: CommandItem, index: number, event: MouseEvent) {
    selectedIndex.value = index
    const source: CommandMenuSource = 'other'
    try { commandMenu.value = { id: command.id, title: command.title, source, x: event.clientX, y: event.clientY, items: await invoke<CommandMenuItem[]>('get_command_menu', { id: command.id, source }) } }
    catch (error) { notify(message(error), 'error') }
  }
  async function executeCommandMenu(item: CommandMenuItem) {
    const menu = commandMenu.value; closeCommandMenu()
    if (menu) await action('menu', async () => { await invoke('execute_command_menu', { id: menu.id, source: menu.source, action: item.action }); await refreshSnapshot() })
  }
  watch([managerQuery, view, () => snapshot.value?.commands], async () => {
    if (view.value !== 'apps') return
    const request = ++searchRevision; searchPending.value = true
    try {
      const results = await invoke<SearchResult[]>('search_commands', { query: managerQuery.value, scope: 'apps' })
      if (request === searchRevision && !disposed) { matchingApps.value = results; displayQuery.value = managerQuery.value; selectedIndex.value = 0 }
    } catch (error) { notify(message(error), 'error') }
    finally { if (request === searchRevision) searchPending.value = false }
  })
  watch([view, selectedPluginId], () => {
    managerQuery.value = ''
    void window.bbar.setSubInput('').catch(error => notify(message(error), 'error'))
    void window.bbar.configureSubInput({ visible: view.value === 'apps' || view.value === 'plugins' && !selectedPluginId.value, placeholder: view.value === 'apps' ? '搜索本地应用…' : '搜索已安装的插件…' }).catch(error => notify(message(error), 'error'))
  }, { immediate: true })
  watch(() => displayedSettings.value?.theme, theme => { if (theme) applyTheme(theme) })
  watch(() => displayedSettings.value?.themeColor, color => { if (color) applyThemeColor(color) })
  watch(() => displayedSettings.value?.topbarAccentLine, enabled => { if (enabled !== undefined) applyTopbarAccentLine(enabled) })
  watch([() => isMac.value ? displayedSettings.value?.macosTransparency : displayedSettings.value?.acrylicTransparency, transparencyPreview], ([saved, preview]) => {
    if (saved !== undefined) { (isMac.value ? applyMacosTransparency : applyAcrylicTransparency)(preview ?? saved); void invoke('preview_transparency', { value: preview ?? saved }).catch(error => notify(message(error), 'error')) }
  })
  const modalOpen = ref(false)
  const pendingRoute = ref<Destination & { requestId?: string }>()
  function queueRoute(route: Destination & { requestId?: string }) {
    if (pendingRoute.value?.requestId) void invoke('settings_entry_ready', { requestId: pendingRoute.value.requestId, accepted: false }).catch(() => {})
    pendingRoute.value = route
  }
  watch([pendingRoute, busy, modalOpen, snapshot], async () => {
    const route = pendingRoute.value
    if (!route || !snapshot.value || busy.value || modalOpen.value) return
    pendingRoute.value = undefined
    // External entry selects its destination immediately. Recreate only the
    // sidebar so its highlight never animates from a previously visited page.
    sidebarEntry.value++
    view.value = route.page ?? 'settings'; selectedPluginId.value = route.pluginId ?? null; pluginDetailsTab.value = route.tab ?? 'details'
    if (route.requestId) {
      await waitForPage()
      // Flush the new sidebar's style before the host reveals a resident view.
      document.querySelector('.sidebar')?.getBoundingClientRect()
      if (!disposed) await invoke('settings_entry_ready', { requestId: route.requestId, accepted: true }).catch(error => notify(message(error), 'error'))
    } else if (route.page === 'updates' && route.action === 'check') {
      updateCheckRequested.value = true
    } else if (route.action === 'reload') {
      const plugin = snapshot.value.plugins.find(plugin => plugin.id === route.pluginId)
      if (plugin?.sourceType === 'directory') void requestPluginReload(plugin)
    }
  })
  watch(() => modalOpen.value || !!busy.value, enabled => { void invoke('set_window_hold', { enabled }).catch(() => {}) })
  const observeDialogs = new MutationObserver(() => { modalOpen.value = !!document.querySelector('dialog[open]') })
  function inputKey(event: Event) {
    if (view.value !== 'apps' || busy.value || searchPending.value || modalOpen.value) return
    const { key } = (event as CustomEvent<{ key: string }>).detail
    const count = matchingApps.value.length
    if (key === 'Enter' && matchingApps.value[selectedIndex.value]) void execute(matchingApps.value[selectedIndex.value]!)
    else if (['ArrowDown', 'ArrowUp', 'PageDown', 'PageUp'].includes(key) && count) {
      const step = key.startsWith('Page') ? 6 : 1
      selectedIndex.value = Math.max(0, Math.min(count - 1, selectedIndex.value + (key.endsWith('Down') ? step : -step)))
      document.getElementById(`application-${selectedIndex.value}`)?.scrollIntoView({ block: 'nearest' })
    }
  }
  async function initialize() {
    observeDialogs.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['open'] })
    document.addEventListener('bbar-sub-input-key', inputKey)
    try {
      unlisteners.push(window.bbar.onEnter(context => {
        // The SDK's first onEnter can arrive while a newer host entry waits for
        // the initial snapshot. Keep that newer destination until it is ready.
        if (!pendingRoute.value?.requestId) queueRoute(destination(context))
      }), window.bbar.onSubInputChange(value => { managerQuery.value = value }), window.bbar.onThemeChanged(applyTheme), window.bbar.onShow(() => { void refreshSnapshot().catch(error => notify(message(error), 'error')) }))
      unlisteners.push(...await Promise.all([
        listen<{ destination: Destination; requestId: string }>('settings-entry', event => { queueRoute({ ...event.payload.destination, requestId: event.payload.requestId }) }),
        listen<{ requestId: string }>('settings-entry-cancelled', event => { if (pendingRoute.value?.requestId === event.payload.requestId) pendingRoute.value = undefined }),
        initializeShortcutRecorder(error => notify(message(error), 'error')),
        listen('catalog-changed', refreshAfterChange),
        listen('settings-changed', refreshAfterChange),
        listen<string>('theme-color-changed', event => applyThemeColor(event.payload)),
        listen<boolean>('topbar-accent-line-changed', event => applyTopbarAccentLine(event.payload)),
        listen<number | null>('acrylic-transparency-changed', event => applyAcrylicTransparency(event.payload)),
        listen<number | null>('macos-transparency-changed', event => applyMacosTransparency(event.payload)),
        listen<Record<string, DevelopmentStatus>>('development-status', event => { developmentStatus.value = event.payload }),
      ]))
      // Request in parallel, but apply in the original order and only once all succeed.
      const [appearance, status, applySnapshot] = await Promise.all([
        invoke<WindowAppearance>('get_window_appearance'),
        invoke<Record<string, DevelopmentStatus>>('get_development_status'),
        requestSnapshot(),
      ])
      applyWindowAppearance(appearance)
      developmentStatus.value = status
      applySnapshot(); bootError.value = ''
      await waitForPage()
    } catch (error) { bootError.value = message(error) }
    // Keep the content hidden until the destination (or an actionable error)
    // has rendered, then let the SDK acknowledge initialization to the host.
    await nextTick()
    document.querySelector('.settings-plugin')?.getBoundingClientRect()
  }
  onBeforeUnmount(() => { disposed = true; revision++; searchRevision++; clearTimeout(toastTimer); clearTimeout(changeTimer); observeDialogs.disconnect(); document.removeEventListener('bbar-sub-input-key', inputKey); unlisteners.forEach(stop => stop()) })
  return { initialize, snapshot, view, sidebarEntry, updateCheckRequested, managerQuery, busy, bootError, selectedPluginId, pluginDetailsTab, developmentStatus, displayedSettings, transparencyPreview, panelError, inspection, inspectionMode, reloadApproval, removal, removeData, stoppingNative, stopNativeError, rollback, rollbackError, restoreRollbackData, rollbackHasNewPermissions, inspectionBusy, toast, selectedIndex, matchingApps, searchPending, displayQuery, commandMenu, pinned, pluginCount, notify, acceptSnapshot, refreshSnapshot, navigate, selectPlugin, focusSearch, execute, runPlugin, choosePlugin, cancelInspection, installPlugin, requestPluginReload, togglePlugin, toggleAutoReload, requestRemoval, uninstallPlugin, stopPluginNative, confirmStopNative, requestRollback, rollbackPlugin, saveSettings, pinCommand, refreshApps, previewSuperPanel, closeCommandMenu, openCommandMenu, executeCommandMenu }
}
