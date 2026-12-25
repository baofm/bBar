<script setup lang="ts">
import { hostPlatform, isMac } from '../../../src/platform'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { Check, Monitor, Moon, Sun, Keyboard, Info } from '@lucide/vue'
import type { Settings, Theme, ThemeColor, PluginDetails, BrowserRuntimeStatus } from '../../../src/types'
import { invoke, listen, type UnlistenFn } from '../../../src/management'
import { shortcutFromEvent, formatShortcut } from '../../../src/shortcutKeys'
import { resolvedTheme } from '../../../src/appearance'
import SettingSelect from '../../../src/components/SettingSelect.vue'
import PluginStatusIcon from '../../../src/components/PluginStatusIcon.vue'
import BrandMark from '../../../src/components/BrandMark.vue'

const props = defineProps<{ settings: Settings; shortcutError: string | null; autostartError: string | null; busy: boolean }>()
const emit = defineEmits<{ change: [settings: Partial<Settings>]; previewTransparency: [value: number | undefined] }>()
const screenAllowed = ref<boolean>()
const accessibilityAllowed = ref<boolean>()
const notificationLabels = {
  undetermined: '尚未询问', denied: '未允许', authorized: '已允许', provisional: '静默投递',
  ephemeral: '临时允许', unavailable: '请从应用包启动', unknown: '无法读取',
}
const notifications = ref<keyof typeof notificationLabels>()
const permissionError = ref('')
async function refreshPermissions() {
  try {
    const status = await invoke<{ screenCapture: boolean; accessibility: boolean; notifications: keyof typeof notificationLabels }>('get_macos_permissions')
    screenAllowed.value = status.screenCapture
    accessibilityAllowed.value = status.accessibility
    notifications.value = status.notifications
    permissionError.value = ''
  }
  catch (error) { permissionError.value = String(error) }
}
async function openScreenSettings() {
  try { await invoke('open_macos_screen_settings'); permissionError.value = '' }
  catch (error) { permissionError.value = String(error) }
}
async function openAccessibilitySettings() {
  try { await invoke('open_macos_accessibility_settings'); permissionError.value = '' }
  catch (error) { permissionError.value = String(error) }
}
onMounted(() => { if (isMac.value) void refreshPermissions() })
const acrylicAvailable = document.documentElement.dataset.material === 'acrylic'
const vibrancyAvailable = document.documentElement.dataset.material === 'vibrancy'
const translucencyAvailable = acrylicAvailable || vibrancyAvailable
const browser = ref<BrowserRuntimeStatus>()
const browserError = ref('')
const unsubscribers: UnlistenFn[] = []
let disposed = false
async function refreshBrowser() {
  try {
    const result = await invoke<PluginDetails>('get_plugin_details', { id: 'bbar.settings' })
    if (!disposed) { browser.value = result.browserRuntime; browserError.value = '' }
  } catch (cause) { if (!disposed) browserError.value = String(cause) }
}
onMounted(async () => {
  if (isMac.value) return
  await refreshBrowser()
  for (const event of ['catalog-changed', 'settings-changed', 'browser-cleanup-changed']) {
    const unlisten = await listen(event, refreshBrowser)
    if (disposed) unlisten(); else unsubscribers.push(unlisten)
  }
})
onBeforeUnmount(() => { disposed = true; unsubscribers.forEach(unlisten => unlisten()) })
const transparencyPreview = ref<number>()
const savedTransparency = computed(() => isMac.value ? props.settings.macosTransparency : props.settings.acrylicTransparency)
const transparency = computed(() => transparencyPreview.value ?? savedTransparency.value ?? (isMac.value ? (resolvedTheme.value === 'light' ? 88 : 82) : (resolvedTheme.value === 'light' ? 32 : 14)))
function previewTransparency(event: Event) {
  transparencyPreview.value = (event.target as HTMLInputElement).valueAsNumber
  emit('previewTransparency', transparencyPreview.value)
}
function commitTransparency() {
  if (transparencyPreview.value === undefined) return
  emit('change', isMac.value ? { macosTransparency: transparencyPreview.value } : { acrylicTransparency: transparencyPreview.value })
  transparencyPreview.value = undefined
  emit('previewTransparency', undefined)
}
function resetTransparency() {
  emit('change', isMac.value ? { macosTransparency: null } : { acrylicTransparency: null })
  transparencyPreview.value = undefined
  emit('previewTransparency', undefined)
}
onBeforeUnmount(commitTransparency)
const recording = ref(false)
const shortcutHint = ref('点击输入框，按下你想使用的组合键。')
const themes: { value: Theme; title: string; icon: typeof Moon }[] = [
  { value: 'dark', title: '深色', icon: Moon },
  { value: 'light', title: '浅色', icon: Sun },
  { value: 'system', title: '跟随系统', icon: Monitor },
]
const themeColors: { value: ThemeColor; label: string; swatch: string }[] = [
  { value: 'ocean', label: '蓝色', swatch: 'linear-gradient(135deg, #60a5fa, #2563eb)' },
  { value: 'neutral', label: '灰色', swatch: 'linear-gradient(135deg, #404040, #8bcaff)' },
  { value: 'emerald', label: '绿色', swatch: 'linear-gradient(135deg, #34d399, #0f8a6c)' },
  { value: 'amber', label: '橙色', swatch: 'linear-gradient(135deg, #f5b553, #c27814)' },
]
const wakeOptions = [
  { key: 'doubleCtrl', label: '双击 Ctrl 唤起', description: '连续轻按两次 Ctrl，显示或隐藏搜索框。' },
  { key: 'floatingBall', label: '悬浮球', description: '单击显示或隐藏主面板，双击清空搜索并退出设置或插件页，右键打开菜单。支持拖动移位、拖入文件和长按截图。' },
] as const
const searchOptions = [
  { key: 'showRecent', label: '显示最近使用', description: '聚合模式下，搜索框为空时显示最近使用的功能。' },
  { key: 'spaceToOpen', label: '空格键执行打开', description: '在搜索框按空格打开选中结果；Shift+空格仍可输入空格。' },
] as const
const searchModes = [{ value: 'aggregate', label: '聚合模式' }, { value: 'list', label: '列表模式' }] as const
const loadingAnimations = [
  { value: 'orbit', label: '细环追光' },
  { value: 'pulse', label: '柔光呼吸' },
  { value: 'sweep', label: '高光掠过' },
  { value: 'line', label: '底部流光' },
] as const
const pasteIntervals = [
  { value: -1, label: '关闭' }, { value: 0, label: '不限时间' },
  ...[5, 10, 30, 60].map(value => ({ value, label: `${value} 秒内` })),
]
const clearIntervals = [
  { value: 0, label: '不自动清空' }, { value: 30, label: '30 秒' },
  ...[1, 3, 5, 10].map(minutes => ({ value: minutes * 60, label: `${minutes} 分钟` })),
]
function captureDetach(event: KeyboardEvent) {
  if (event.key === 'Tab') return
  event.preventDefault(); event.stopPropagation()
  if (event.key === 'Escape') { (event.target as HTMLInputElement).blur(); return }
  const key = shortcutFromEvent(event)
  if (key && !props.busy) { emit('change', { detachShortcut: key }); (event.target as HTMLInputElement).blur() }
}

function captureShortcut(event: KeyboardEvent) {
  if (event.key === 'Tab') return
  event.preventDefault()
  event.stopPropagation()
  if (event.key === 'Escape') {
    ;(event.target as HTMLInputElement).blur()
    return
  }
  if (props.busy || event.repeat || ['Control', 'Alt', 'Shift', 'Meta'].includes(event.key)) return
  if (!event.ctrlKey && !event.altKey && !event.metaKey) {
    shortcutHint.value = isMac.value ? '请至少搭配 Control、Option 或 Command 键。' : '请至少搭配 Ctrl、Alt 或 Win 键。'
    return
  }
  const modifiers = []
  if (event.ctrlKey) modifiers.push('Ctrl')
  if (event.altKey) modifiers.push('Alt')
  if (event.shiftKey) modifiers.push('Shift')
  if (event.metaKey) modifiers.push('Super')
  const key = event.code === 'Space' ? 'Space' : event.code.startsWith('Key') ? event.code.slice(3) : event.code.startsWith('Digit') ? event.code.slice(5) : event.key
  emit('change', { shortcut: [...modifiers, key].join('+') })
  shortcutHint.value = '输入完整组合键后立即生效。'
  ;(event.target as HTMLInputElement).blur()
}
</script>

<template>
  <section class="settings-page">
    <div class="page-heading"><div><h1>通用设置</h1><p>调整外观、快捷键、窗口行为与插件运行偏好。</p></div></div>

    <div v-if="!isMac" class="settings-section">
      <h2 class="section-label">插件运行</h2>
      <div class="settings-card">
        <div class="setting-row">
          <div class="setting-copy"><span>插件共享主程序浏览器进程</span><p>减少浏览器基础内存占用。普通插件默认跟随此开关，可在插件运行设置中单独开启或关闭；内置设置始终共享。</p></div>
          <button class="switch" :class="{ checked: settings.sharePluginBrowser }" :disabled="busy || (!settings.sharePluginBrowser && !browser?.supported)" role="switch" :aria-checked="settings.sharePluginBrowser" aria-label="插件共享主程序浏览器进程" @click="emit('change', { sharePluginBrowser: !settings.sharePluginBrowser })"><span /></button>
        </div>
        <div class="setting-row"><div class="setting-copy"><p>运行中的插件需关闭全部界面后生效。共享浏览器故障可能同时影响主界面。两种模式分别保存浏览器本地数据，切换后可能需要重新登录或初始化。</p><p v-if="browserError || !browser?.supported" role="status">{{ browserError || browser?.reason || '正在检查运行时支持…' }}</p><p v-if="browser?.cleanupPending" role="status">{{ browser.cleanupPending }} 个插件浏览器数据区待清理，可能需退出 bBar 后完成。{{ browser.cleanupError ? `清理将自动重试：${browser.cleanupError}` : '' }}</p></div></div>
      </div>
    </div>

    <div v-if="isMac" class="settings-section">
      <h2 class="section-label">系统权限</h2>
      <div class="settings-card">
        <div class="setting-row permission-row">
          <div class="setting-copy"><span>屏幕录制权限：{{ screenAllowed === undefined ? '正在读取' : screenAllowed ? '已允许' : '未允许' }}</span><p>截图和取色需要此权限。修改后请退出并重新打开 bBar；取色读取选择界面出现前的屏幕快照。</p></div>
          <div class="permission-actions"><button class="text-button" @click="openScreenSettings">打开系统设置</button><button class="text-button" @click="refreshPermissions">刷新</button></div>
        </div>
        <p v-if="permissionError" role="alert">{{ permissionError }}</p>
        <div class="setting-row permission-row">
          <div class="setting-copy"><span>辅助功能权限：{{ accessibilityAllowed === undefined ? '正在读取' : accessibilityAllowed ? '已允许' : '未允许' }}</span><p>前台窗口、选中文字及模拟输入需要此权限。选区读取仅支持提供辅助功能文本的应用，失败时可手动复制后唤起。</p></div>
          <div class="permission-actions"><button class="text-button" @click="openAccessibilitySettings">打开系统设置</button></div>
        </div>
        <div class="setting-row permission-row">
          <div class="setting-copy"><span>通知权限：{{ notifications ? notificationLabels[notifications] : '正在读取' }}</span><p>首次发送通知时 macOS 会询问是否允许，之后可在系统设置的“通知”中更改。</p></div>
        </div>
      </div>
    </div>

    <div class="settings-section">
      <h2 class="section-label">外观</h2>
      <div class="theme-options">
        <button v-for="theme in themes" :key="theme.value" class="theme-choice" :class="{ active: settings.theme === theme.value }" :aria-pressed="settings.theme === theme.value" :disabled="busy" @click="emit('change', { theme: theme.value })">
          <span class="theme-preview" :data-preview="theme.value" aria-hidden="true">
            <span class="theme-preview-bar" />
            <span class="theme-preview-items"><span v-for="index in 4" :key="index" /></span>
          </span>
          <span class="theme-choice-label"><component :is="theme.icon" :size="14" :stroke-width="1.7" /><span>{{ theme.title }}</span><Check v-if="settings.theme === theme.value" :size="13" class="theme-check" /></span>
        </button>
      </div>
      <div class="settings-card appearance-card">
        <div class="setting-row">
          <div class="setting-copy"><span>主题颜色</span></div>
          <div class="color-scheme-options" role="group" aria-label="主题颜色">
            <button v-for="scheme in themeColors" :key="scheme.value" class="color-scheme-choice" :class="{ active: (settings.themeColor || 'ocean') === scheme.value }" :aria-pressed="(settings.themeColor || 'ocean') === scheme.value" :aria-label="scheme.label" :disabled="busy" @click="emit('change', { themeColor: scheme.value })">
              <span class="color-scheme-swatch" :style="{ background: scheme.swatch }" aria-hidden="true" />
              <Check v-if="(settings.themeColor || 'ocean') === scheme.value" :size="12" :stroke-width="2.6" class="color-scheme-check" aria-hidden="true" />
            </button>
          </div>
        </div>
        <div class="setting-row">
          <div class="setting-copy"><span>标题栏光线</span><p>搜索框聚焦时，显示标题栏与内容之间的光线。默认开启。</p></div>
          <button class="switch" :class="{ checked: settings.topbarAccentLine !== false }" :disabled="busy" role="switch" :aria-checked="settings.topbarAccentLine !== false" aria-label="标题栏光线" @click="emit('change', { topbarAccentLine: settings.topbarAccentLine === false })"><span /></button>
        </div>
        <div class="setting-row">
          <div class="setting-copy"><span>搜索栏图标</span><p>显示搜索面板搜索栏左侧的搜索图标。默认开启。</p></div>
          <button class="switch" :class="{ checked: settings.showSearchIcon !== false }" :disabled="busy" role="switch" :aria-checked="settings.showSearchIcon !== false" aria-label="搜索栏图标" @click="emit('change', { showSearchIcon: settings.showSearchIcon === false })"><span /></button>
        </div>
        <div class="setting-row">
          <div class="setting-copy"><span>选中底部指示条</span><p>在搜索面板网格视图中，选中项底部显示主题色指示条。默认开启。</p></div>
          <button class="switch" :class="{ checked: settings.showSelectedIndicator !== false }" :disabled="busy" role="switch" :aria-checked="settings.showSelectedIndicator !== false" aria-label="选中底部指示条" @click="emit('change', { showSelectedIndicator: settings.showSelectedIndicator === false })"><span /></button>
        </div>
        <div class="setting-row">
          <div class="setting-copy"><label for="plugin-loading-animation">插件加载动画</label><p>右侧图标的加载效果，默认使用细环追光。</p></div>
          <div class="loading-animation-control">
            <PluginStatusIcon :loading="true" :animation="settings.pluginLoadingAnimation || 'orbit'" aria-hidden="true"><BrandMark /></PluginStatusIcon>
            <SettingSelect id="plugin-loading-animation" label="插件加载动画" :model-value="settings.pluginLoadingAnimation || 'orbit'" :options="loadingAnimations" :disabled="busy" @update:model-value="value => emit('change', { pluginLoadingAnimation: value })" />
          </div>
        </div>
        <div class="setting-row transparency-row">
          <div class="setting-copy"><label for="acrylic-transparency">{{ isMac ? '背景通透度' : '亚克力背景透明度' }}</label><p>{{ vibrancyAvailable ? '使用 macOS 原生磨砂背景，数值越高，底色越淡。系统“降低透明度”设置会限制此效果。' : acrylicAvailable ? '数值越高，背景越通透。' : '当前系统使用纯色背景，暂不支持透明度调整。' }}</p></div>
          <div class="transparency-control">
            <div class="transparency-slider">
              <input id="acrylic-transparency" type="range" min="0" max="100" step="1" :value="transparency" :aria-valuetext="`${transparency}%`" :style="{ '--range-progress': `${transparency}%` }" :disabled="busy || !translucencyAvailable" @input="previewTransparency" @change="commitTransparency" @blur="commitTransparency" @pointercancel="commitTransparency" />
              <output for="acrylic-transparency">{{ transparency }}%</output>
            </div>
            <button class="text-button transparency-reset" :disabled="busy || !translucencyAvailable || savedTransparency === null" @click="resetTransparency">恢复默认</button>
          </div>
        </div>
      </div>
    </div>

    <div class="settings-section">
      <h2 class="section-label">唤起与窗口</h2>
      <div class="settings-card">
        <div class="setting-row shortcut-row">
          <div class="setting-copy"><label for="shortcut">唤起快捷键</label><p>{{ recording ? '正在等待组合键…' : shortcutHint }}</p></div>
          <div class="shortcut-field" :class="{ recording }"><Keyboard :size="15" /><input id="shortcut" data-shortcut-recorder :value="formatShortcut(settings.shortcut, isMac)" :disabled="busy" readonly aria-label="录制唤起快捷键" @focus="recording = true" @blur="recording = false" @keydown="captureShortcut" /></div>
        </div>
        <div v-if="shortcutError" class="inline-notice warning"><Info :size="15" /><span>{{ shortcutError }}</span><button class="text-button" :disabled="busy" @click="emit('change', { shortcut: settings.shortcut })">重试注册</button></div>
        <div v-for="option in wakeOptions.filter(option => option.key !== 'doubleCtrl' || hostPlatform?.doubleCtrl)" :key="option.key" class="setting-row"><div class="setting-copy"><span>{{ option.label }}</span><p>{{ option.description }}</p></div><button class="switch" :class="{ checked: settings[option.key] }" :disabled="busy" role="switch" :aria-checked="settings[option.key]" :aria-label="option.label" @click="emit('change', { [option.key]: !settings[option.key] })"><span /></button></div>
        <div class="setting-row">
          <div class="setting-copy"><span>点击其他窗口时隐藏</span><p>切换到其他窗口后，自动收起启动器。</p></div>
          <button class="switch" :class="{ checked: settings.hideOnBlur }" :disabled="busy" role="switch" :aria-checked="settings.hideOnBlur" aria-label="点击其他窗口时隐藏" @click="emit('change', { hideOnBlur: !settings.hideOnBlur })"><span /></button>
        </div>
      </div>
    </div>

    <div class="settings-section">
      <h2 class="section-label">搜索行为</h2>
      <div class="settings-card">
        <div v-for="option in searchOptions" :key="option.key" class="setting-row"><div class="setting-copy"><span>{{ option.label }}</span><p>{{ option.description }}</p></div><button class="switch" :class="{ checked: settings[option.key] }" :disabled="busy" role="switch" :aria-checked="settings[option.key]" :aria-label="option.label" @click="emit('change', { [option.key]: !settings[option.key] })"><span /></button></div>
        <div class="setting-row">
          <div class="setting-copy"><label for="search-mode">搜索框模式</label><p>聚合模式按图标分组；列表模式连续显示搜索结果，空输入时仅显示搜索框。</p></div>
          <SettingSelect id="search-mode" label="搜索框模式" :model-value="settings.searchMode" :options="searchModes" :disabled="busy" @update:model-value="value => emit('change', { searchMode: value })" />
        </div>
        <div class="setting-row">
          <div class="setting-copy"><label for="auto-paste">自动粘贴搜索框</label><p>快捷键唤起时，带入指定时间内新复制的内容。</p></div>
          <SettingSelect id="auto-paste" label="自动粘贴搜索框" :model-value="settings.autoPasteSeconds" :options="pasteIntervals" :disabled="busy" @update:model-value="value => emit('change', { autoPasteSeconds: value })" />
        </div>
        <div class="setting-row">
          <div class="setting-copy"><label for="auto-clear">自动清空搜索框</label><p>收起超过指定时间后，再次唤起时清空旧内容。</p></div>
          <SettingSelect id="auto-clear" label="自动清空搜索框" :model-value="settings.autoClearSeconds" :options="clearIntervals" :disabled="busy" @update:model-value="value => emit('change', { autoClearSeconds: value })" />
        </div>
        <div class="setting-row"><div class="setting-copy"><label for="detach-shortcut">插件分离快捷键</label><p>在主窗口打开插件时，将它分离为独立窗口。</p></div><div class="shortcut-field"><Keyboard :size="15" /><input id="detach-shortcut" data-shortcut-recorder :value="formatShortcut(settings.detachShortcut, isMac)" readonly :disabled="busy" aria-label="录制插件分离快捷键" @keydown="captureDetach" /></div></div>
      </div>
    </div>

    <div class="settings-section">
      <h2 class="section-label">启动</h2>
      <div class="settings-card">
        <div class="setting-row">
          <div class="setting-copy"><span>开机启动</span><p>登录系统后，自动在后台启动 bBar。</p></div>
          <button class="switch" :class="{ checked: settings.launchAtLogin }" :disabled="busy" role="switch" :aria-checked="settings.launchAtLogin" aria-label="开机启动" @click="emit('change', { launchAtLogin: !settings.launchAtLogin })"><span /></button>
        </div>
        <div v-if="autostartError" class="inline-notice warning"><Info :size="15" /><span>{{ autostartError }}</span><button class="text-button" :disabled="busy" @click="emit('change', { launchAtLogin: settings.launchAtLogin })">重试设置</button></div>
      </div>
    </div>
  </section>
</template>

<style scoped>
.loading-animation-control { display: flex; align-items: center; gap: 10px; flex-shrink: 0; }
.permission-row { flex-direction: column; align-items: stretch; gap: 8px; }
.permission-actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 6px 12px; }
.permission-actions > button { flex: 0 0 auto; white-space: nowrap; }
</style>
