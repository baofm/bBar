<script setup lang="ts">
import { nextTick } from 'vue'
import { AppWindow, ArrowUpRight, Check, Info, LoaderCircle, Pin, RotateCw, X } from '@lucide/vue'
import ManagerSidebar from './components/ManagerSidebar.vue'
import PluginPermissions from './components/PluginPermissions.vue'
import PageSurface from '../../src/components/PageSurface.vue'
import CommandIcon from '../../src/components/CommandIcon.vue'
import TitleHighlight from '../../src/components/TitleHighlight.vue'
import ModalDialog from '../../src/components/ModalDialog.vue'
import CommandContextMenu from '../../src/components/CommandContextMenu.vue'
import { PluginManager, SettingsPanel, LocalLaunchSettings, CommandManager, UpdatePanel, RunningSessions, SuperPanelSettings, ExtensionServices, DataManager } from './pages'
import { useSettings } from './controller'
let pageLoading: Promise<void> | undefined
let resolvePage: (() => void) | undefined
function pagePending() { resolvePage?.(); pageLoading = new Promise(resolve => { resolvePage = resolve }) }
function pageResolved() { resolvePage?.(); pageLoading = undefined }
async function waitForPage() {
  await nextTick()
  while (pageLoading) { await pageLoading; await nextTick() }
}
const { initialize, snapshot, view, sidebarEntry, updateCheckRequested, managerQuery, busy, bootError, selectedPluginId, pluginDetailsTab, developmentStatus, displayedSettings, transparencyPreview, panelError, inspection, inspectionMode, reloadApproval, removal, removeData, stoppingNative, stopNativeError, rollback, rollbackError, restoreRollbackData, rollbackHasNewPermissions, inspectionBusy, toast, selectedIndex, matchingApps, searchPending, displayQuery, commandMenu, pinned, pluginCount, notify, acceptSnapshot, refreshSnapshot, navigate, selectPlugin, focusSearch, execute, runPlugin, choosePlugin, cancelInspection, installPlugin, requestPluginReload, togglePlugin, toggleAutoReload, requestRemoval, uninstallPlugin, stopPluginNative, confirmStopNative, requestRollback, rollbackPlugin, saveSettings, pinCommand, refreshApps, previewSuperPanel, closeCommandMenu, openCommandMenu, executeCommandMenu } = useSettings(waitForPage)
defineExpose({ initialize })
</script>
<template>
  <div class="settings-plugin">
    <div v-if="bootError" class="boot-state"><h2>设置暂时无法加载</h2><p>{{ bootError }}</p><button class="button secondary" @click="refreshSnapshot().catch(error => bootError = String(error))">重试</button></div>
    <div v-else-if="!snapshot" class="boot-state" role="status"><LoaderCircle class="spin" :size="24" /><p>正在加载设置…</p></div>
    <main v-if="snapshot" class="manager-layout">
      <ManagerSidebar :key="sidebarEntry" :current="view" :plugin-count="pluginCount" :version="snapshot.version" @navigate="navigate" />
      <Suspense :key="view" @pending="pagePending" @resolve="pageResolved">
      <PageSurface class="manager-content" :page-key="view === 'plugins' && selectedPluginId ? `plugins/${selectedPluginId}` : view" scrollable>
        <PluginManager v-if="view === 'plugins'" :plugins="snapshot.plugins" :filter="managerQuery" :busy="!!busy" :selected-plugin-id="selectedPluginId" :initial-tab="pluginDetailsTab" :development-status="developmentStatus" @select="selectPlugin" @install="choosePlugin" @toggle="togglePlugin" @remove="requestRemoval" @run="runPlugin" @reload="requestPluginReload" @auto-reload="toggleAutoReload" @stop-native="stopPluginNative" @rollback="requestRollback" />
        <SettingsPanel v-else-if="view === 'settings'" :settings="displayedSettings ?? snapshot.settings" :shortcut-error="snapshot.shortcutError" :autostart-error="snapshot.autostartError" :busy="!!busy && busy !== 'settings'" :aria-busy="busy === 'settings'" @change="saveSettings" @preview-transparency="value => transparencyPreview = value" />
        <CommandManager v-else-if="view === 'functions' || view === 'shortcuts'" :mode="view === 'functions' ? 'all' : 'shortcuts'" :pins="snapshot.pinnedIds" @run="execute" @pin="pinCommand" />
        <UpdatePanel v-else-if="view === 'updates'" :check-requested="updateCheckRequested" @check-handled="updateCheckRequested = false" />
        <SuperPanelSettings v-else-if="view === 'panel-settings'" :settings="(displayedSettings ?? snapshot.settings).superPanel" :busy="!!busy && busy !== 'settings'" :error="panelError" @change="change => saveSettings({ superPanel: change })" @preview="previewSuperPanel" />
        <RunningSessions v-else-if="view === 'running'" :plugins="snapshot.plugins" @snapshot="acceptSnapshot" @activity="active => busy = active ? 'runtime-operation' : null" />
        <ExtensionServices v-else-if="view === 'schedules'" :plugins="snapshot.plugins" @activity="active => busy = active ? 'service-operation' : null" />

        <section v-else-if="view === 'apps'" class="applications-page" :aria-busy="searchPending">
          <div class="page-heading"><div><h1>本地应用</h1><p>输入名称或首字母，快速打开常用应用。</p></div><button class="icon-button outlined" title="重新扫描应用" aria-label="重新扫描应用" :disabled="!!busy" @click="refreshApps"><RotateCw :size="16" :class="{ spin: busy === 'refresh' }" /></button></div>
          <LocalLaunchSettings :settings="displayedSettings ?? snapshot.settings" :busy="!!busy && busy !== 'settings'" @change="saveSettings" @changed="refreshSnapshot" />
          <div class="list-summary">{{ matchingApps.length }} 个应用<span v-if="displayQuery.trim()">匹配「{{ displayQuery }}」</span></div>
          <div v-if="!matchingApps.length" class="empty-state"><AppWindow :size="27" :stroke-width="1.4" /><h2>没有找到应用</h2><p>更换关键词，或重新扫描本地应用。</p></div>
          <div v-else id="application-results" class="application-list">
            <article v-for="(command, index) in matchingApps" :key="command.id" class="application-row" :class="{ selected: selectedIndex === index }" @contextmenu.prevent.stop="openCommandMenu(command, index, $event)">
              <button :id="`application-${index}`" class="application-open" :tabindex="selectedIndex === index ? 0 : -1" :title="command.title" :aria-current="selectedIndex === index ? 'true' : undefined" :disabled="!!busy" :aria-disabled="!!busy || searchPending" @mousedown.prevent @click="execute(command)"><CommandIcon :kind="command.kind" :icon="command.icon" /><span class="application-info"><strong><TitleHighlight :title="command.title" :ranges="command.matchedRanges" /></strong><span :title="command.subtitle">{{ command.subtitle }}</span></span></button>
              <button class="icon-button small" :class="{ active: pinned.has(command.id) }" :tabindex="selectedIndex === index ? 0 : -1" :aria-label="`${pinned.has(command.id) ? '取消固定' : '固定'} ${command.title}`" :title="pinned.has(command.id) ? '取消固定' : '固定到首页'" :disabled="!!busy" :aria-disabled="!!busy || searchPending" @click="pinCommand(command, !pinned.has(command.id))"><Pin :size="14" /></button>
              <button class="icon-button small" :tabindex="selectedIndex === index ? 0 : -1" :aria-label="`打开 ${command.title}`" title="打开应用" :disabled="!!busy" :aria-disabled="!!busy || searchPending" @click="execute(command)"><ArrowUpRight :size="16" /></button>
            </article>
          </div>
        </section>

        <DataManager v-else-if="view === 'data'" :data-dir="snapshot.dataDir" @snapshot="acceptSnapshot" @activity="active => busy = active ? 'data-operation' : null" @notice="message => notify(message)" />
      </PageSurface>
      <template #fallback><div class="boot-state" role="status">正在加载页面…</div></template>
      </Suspense>
    </main>


    <CommandContextMenu v-if="commandMenu" :title="commandMenu.title" :items="commandMenu.items" :x="commandMenu.x" :y="commandMenu.y" :busy="busy === 'menu'" @close="closeCommandMenu" @execute="executeCommandMenu" />
    <Transition name="toast"><div v-if="toast" class="toast-message" :class="toast.tone" role="status"><Info v-if="toast.tone === 'error'" :size="16" /><Check v-else :size="16" /><span :title="toast.text">{{ toast.text }}</span><button class="icon-button small" aria-label="关闭提示" @click="toast = undefined"><X :size="13" /></button></div></Transition>
    <ModalDialog v-if="inspection" :title="inspectionMode === 'reload' ? '审核插件重载' : inspection.existingVersion ? '更新插件' : '安装插件'" :busy="inspectionBusy" @close="cancelInspection">
      <div class="installation-identity"><CommandIcon kind="plugin" :icon="inspection.plugin.icon" /><div><h3>{{ inspection.plugin.name }}</h3><p><template v-if="inspection.existingVersion">{{ inspection.existingVersion }} → </template>{{ inspection.plugin.version }}<span v-if="inspection.plugin.author"> · {{ inspection.plugin.author }}</span></p></div></div>
      <p class="modal-description">{{ inspection.plugin.description }}</p>
      <p v-if="inspectionMode === 'reload'" class="modal-description">开发目录的权限或数据版本已变化。确认后使用当前已预览快照重载此插件全部页面；原生任务会停止，未保存的页面内容会丢失。</p>
      <p v-if="inspectionMode === 'reload'" class="modal-note">目标数据版本：{{ inspection.plugin.dataVersion }}。需要迁移时，完成原子提交后才显示插件页面。</p>
      <PluginPermissions :permissions="inspection.plugin.permissions" :granted-permissions="reloadApproval?.grantedPermissions" />
      <div class="install-source"><span>{{ inspectionMode === 'reload' ? '开发目录' : '安装来源' }}</span><code>{{ inspection.path }}</code></div>
      <template #actions><button class="button secondary" :disabled="inspectionBusy" @click="cancelInspection">取消</button><button class="button primary" :disabled="inspectionBusy" @click="installPlugin"><LoaderCircle v-if="inspectionBusy" class="spin" :size="14" />{{ inspectionBusy ? (inspectionMode === 'reload' ? '正在重载…' : '正在安装…') : inspectionMode === 'reload' ? '允许并重载' : inspection.existingVersion ? '确认更新' : '允许并安装' }}</button></template>
    </ModalDialog>

    <ModalDialog v-if="stoppingNative" :title="`停止 ${stoppingNative.name} 的原生进程`" :busy="!!busy" @close="stoppingNative = undefined">
      <p class="modal-description">该插件的所有页面共享此进程。停止会结束全部原生任务与受管子进程，所有页面会收到后台已停止状态。</p>
      <p v-if="stopNativeError" class="plugin-inline-error" role="alert">{{ stopNativeError }}</p>
      <template #actions><button class="button secondary" :disabled="!!busy" @click="stoppingNative = undefined">继续运行</button><button class="button danger" :disabled="!!busy" @click="confirmStopNative">停止整个进程</button></template>
    </ModalDialog>

    <ModalDialog v-if="removal" title="卸载插件" :busy="busy === 'uninstall'" @close="removal = undefined">
      <div class="installation-identity"><CommandIcon kind="plugin" :icon="removal.icon" /><div><h3>{{ removal.name }}</h3><p>{{ removal.version }}</p></div></div>
      <p class="modal-description">卸载后，该插件的功能将从搜索结果中移除。</p>
      <label class="remove-data-option"><input v-model="removeData" type="checkbox" :disabled="busy === 'uninstall'" /><span>同时删除此插件保存的数据</span></label>
      <p class="modal-note">默认保留数据，便于以后重新安装时继续使用。</p>
      <template #actions><button class="button secondary" :disabled="busy === 'uninstall'" @click="removal = undefined">取消</button><button class="button danger" :disabled="busy === 'uninstall'" @click="uninstallPlugin">{{ busy === 'uninstall' ? '正在卸载…' : '确认卸载' }}</button></template>
    </ModalDialog>

    <ModalDialog v-if="rollback" title="回退插件版本" :busy="!!busy?.startsWith('rollback:')" @close="rollback = undefined">
      <div class="installation-identity"><CommandIcon kind="plugin" :icon="rollback.plugin.icon" /><div><h3>{{ rollback.entry.name }}</h3><p>{{ rollback.plugin.version }} → {{ rollback.entry.version }}</p></div></div>
      <p class="modal-description">将恢复 {{ new Date(rollback.entry.createdAt).toLocaleString('zh-CN', { hour12: false }) }} 保存的插件程序，并关闭此插件全部页面和原生任务。</p>
      <label class="data-option"><input v-model="restoreRollbackData" type="radio" :value="false" :disabled="!!busy" /><span>仅回退程序，保留当前 SDK 数据。仅在数据版本兼容时允许。</span></label>
      <label class="data-option"><input v-model="restoreRollbackData" type="radio" :value="true" :disabled="!!busy || rollback.entry.dataVersion === null" /><span>同时恢复关联 SDK 数据（版本 {{ rollback.entry.dataVersion ?? '无快照' }}，{{ rollback.entry.dataKeys ?? 0 }} 项），覆盖该插件当前 SDK 数据。</span></label>
      <p v-if="restoreRollbackData" class="modal-note">当前程序和 SDK 数据会形成新回退点。原生文件和已产生的外部操作不会回退。</p>
      <p class="modal-description">回退后自动重载会关闭，可在详情中重新打开插件。确认下方目标版本的权限后继续。</p>
      <PluginPermissions :permissions="rollback.entry.permissions" :granted-permissions="rollback.plugin.permissions" />
      <div v-if="rollbackError" class="plugin-inline-error rollback-error" role="alert"><Info :size="15" /><span>{{ rollbackError }}</span></div>
      <template #actions><button class="button secondary" :disabled="!!busy?.startsWith('rollback:')" @click="rollback = undefined">取消</button><button class="button primary" :disabled="!!busy?.startsWith('rollback:')" @click="rollbackPlugin"><LoaderCircle v-if="busy?.startsWith('rollback:')" class="spin" :size="14" />{{ busy?.startsWith('rollback:') ? '正在回退…' : rollbackHasNewPermissions ? '允许并回退' : '确认回退' }}</button></template>
    </ModalDialog>

  </div>
</template>
<style>
.settings-plugin { height: 100%; min-height: 0; background: var(--surface); }
:root[data-material='acrylic'] .settings-plugin { background: var(--material-tint); }
:root[data-material='vibrancy'] .settings-plugin { background: var(--material-tint); }
.settings-plugin > .manager-layout { height: 100%; }
.settings-plugin .toast-message { bottom: 14px; }
</style>
