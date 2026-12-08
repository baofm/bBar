import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { reviewBuild } from './lib/test-host.mjs'
import { cp, mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { parseArgs } from 'node:util'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

// A running launcher may own Alt+Space; opt into an extra modifier without changing its settings.
const { values } = parseArgs({ options: { 'modified-alt-space': { type: 'boolean', default: false } } })
const recordingKeys = values['modified-alt-space'] ? 'CTRL+ALT+SPACE' : 'ALT+SPACE'
const recordingShortcut = values['modified-alt-space'] ? 'Ctrl+Alt+Space' : 'Alt+Space'
const { build, executable } = await reviewBuild()
const root = resolve(`artifacts/settings-plugin/${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const report = { build, recordingShortcut, checks: [], startedAt: new Date().toISOString() }
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');CREATE TABLE plugin_development(plugin_id TEXT PRIMARY KEY,source_path TEXT NOT NULL);CREATE TABLE plugin_auto_reload(plugin_id TEXT PRIMARY KEY)")
const development = join(root, 'development'), installed = join(root, 'installed')
await cp('tests/fixtures/ui-probe', development, { recursive: true })
await cp(development, installed, { recursive: true })
for (const directory of [installed, ...['encoding-time-tools', 'platform-lab', 'window-lab', 'browser-lab'].map(name => resolve('bbar-plugin-dev/examples', name))]) {
  const manifest = JSON.parse(await readFile(join(directory, 'bbar.json'), 'utf8'))
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), directory, 1, directory === installed ? 'directory' : 'package')
}
db.prepare('INSERT INTO plugin_development VALUES(?,?)').run('test.bbar.ui-probe', development)
db.prepare('INSERT INTO plugin_auto_reload VALUES(?)').run('test.bbar.ui-probe')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const directories = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const clients = []
let host, main, settings, output = ''
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const rpc = (command, args = {}) => settings.invoke('management_request', { command, args })
function native(file, args) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', file), '-ProcessId', String(host.pid), ...args], { encoding: 'utf8', windowsHide: true })
  assert.equal(result.status, 0, result.stderr)
  return result.stdout
}
async function recordDetach(windowHandle, keys = recordingKeys, expected = recordingShortcut) {
  native('window-input-native.ps1', ['-WindowHandle', String(windowHandle), '-Action', 'focus'])
  const point = await settings.evaluate(`(() => { const input = document.querySelector('#detach-shortcut'); input.scrollIntoView({block:'center'}); const rect = input.getBoundingClientRect(); return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 }; })()`)
  const inset = await settings.evaluate('window.__BBAR_WINDOW_TYPE__ === "main"')
    ? await main.evaluate('document.querySelector(".plugin-viewport").getBoundingClientRect().top')
    : 56
  native('window-input-native.ps1', ['-WindowHandle', String(windowHandle), '-Action', 'click', '-X', String(point.x), '-Y', String(point.y + inset)])
  await until(() => settings.evaluate('document.hasFocus() && document.activeElement?.id === "detach-shortcut"'), '原生点击聚焦录入框')
  await settings.evaluate('window.__recordingTrace=[];window.addEventListener("bbar-management",e=>{if(e.detail.event==="shortcut-recorded")window.__recordingTrace.push(e.detail)});document.addEventListener("keydown",e=>window.__recordingTrace.push({key:e.key,code:e.code,alt:e.altKey}),true)')
  await pause(100)
  report.recordingBefore = await settings.evaluate('({focus:document.hasFocus(),active:document.activeElement?.id})')
  native('window-input-native.ps1', ['-WindowHandle', String(windowHandle), '-Action', 'keys', '-Keys', keys])
  report.recordingNative = JSON.parse(native('window-input-native.ps1', ['-WindowHandle', String(windowHandle), '-Action', 'status']))
  try { await until(async () => (await main.invoke('get_snapshot')).settings.detachShortcut === expected, `原生 ${expected} 录入`) }
  catch (error) { report.recording = await settings.evaluate('({focus:document.hasFocus(),active:document.activeElement?.outerHTML,trace:window.__recordingTrace,errors:window.__uiErrors})'); throw error }
  await rpc('patch_settings', { change: { detachShortcut: 'Ctrl+D' } })
}
const nav = label => settings.evaluate(`Array.from(document.querySelectorAll('.sidebar nav button')).find(button=>button.textContent.includes(${JSON.stringify(label)})).click()`)
async function pluginClient(token) {
  return until(async () => {
    for (const target of await targets(directories)) {
      if (!target.url.includes('bbar-plugin.')) continue
      const client = await connect(target)
      const label = await client.evaluate('window.__TAURI_INTERNALS__?.metadata?.currentWebview?.label')
      if (label === token) { clients.push(client); return client }
      client.socket.close()
    }
  }, `插件页面 ${token}`)
}
async function settingsReady() {
  const entry = await until(async () => (await main.invoke('get_sessions')).find(entry => entry.session.id === 'bbar.settings'), '设置会话')
  settings = await pluginClient(entry.session.token)
  await until(() => settings.evaluate('!!document.querySelector(".sidebar")'), '独立设置前端就绪')
  await settings.evaluate('window.__uiErrors=[];window.addEventListener("error",event=>window.__uiErrors.push(event.message));window.addEventListener("unhandledrejection",event=>window.__uiErrors.push(String(event.reason)))')
  return entry.session.token
}
async function shot(name) {
  await pause(240)
  const image = await settings.send('Page.captureScreenshot', { format: 'png' })
  await writeFile(join(root, `${name}.png`), Buffer.from(image.data, 'base64'))
}
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => output += bytes); host.stderr.on('data', bytes => output += bytes)
  main = await connect(await until(async () => (await targets(directories)).find(t => t.type === 'page' && !t.url.includes('window=') && !t.url.includes('bbar-plugin.')), '隔离宿主页面'))
  clients.push(main)
  await until(() => main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'), '启动器就绪')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.evaluate('document.querySelector(".brand-button").click()')
  const token = await settingsReady()
  assert.equal(await main.evaluate('!!document.querySelector(".sidebar")'), false)
  assert.equal(await settings.evaluate('window.__BBAR_SYSTEM_SETTINGS__'), true)
  assert.equal((await rpc('get_snapshot')).plugins.filter(p => p.sourceType === 'system').length, 1)
  check('设置独立 WebView，基座不再渲染管理界面')
  await shot('dark-settings')
  for (const [label, selector] of [['我的插件', '.plugins-page'], ['本地应用', '.applications-page'], ['所有功能', '.command-manager'], ['快捷方式', '.command-manager'], ['运行中', '.running-page'], ['扩展服务', '.extension-services'], ['超级面板', '.super-panel-settings'], ['数据', '.data-page'], ['应用更新', '.update-page'], ['通用设置', '.settings-page']]) {
    await nav(label)
    await until(() => settings.evaluate(`!!document.querySelector(${JSON.stringify(selector)})`), `${label} 页面加载`)
    const state = await settings.evaluate(`({page:document.querySelector('.manager-content')?.dataset.page,heading:document.querySelector('.manager-content h1')?.textContent,errors:[...document.querySelectorAll('[role="alert"]')].map(el=>el.textContent),overflow:document.body.scrollWidth>innerWidth})`)
    assert.ok(state.heading, `${label}: ${JSON.stringify(state)}`)
    assert.equal(state.overflow, false, label)
    assert.deepEqual(state.errors, [], label)
    if (label === '我的插件') {
      assert.equal(await settings.evaluate('document.querySelectorAll(".plugin-card").length'), 5)
      assert.equal(await settings.evaluate('[...document.querySelectorAll(".plugin-card h2")].some(el=>el.textContent==="bBar 设置")'), false)
      assert.equal(await settings.evaluate('document.querySelector(".plugin-filter-tabs button span").textContent'), '5')
      assert.equal(await settings.evaluate('document.querySelector(".nav-count").textContent'), '5')
    }
    if (label === '运行中') assert.equal(await settings.evaluate('document.querySelectorAll(".session-row").length'), 0)
    check(`管理页面：${label}`, state)
  }
  await nav('扩展服务'); await pause(250)
  for (const index of [1, 2, 3, 4, 0]) {
    await settings.evaluate(`document.querySelectorAll('.service-tabs button')[${index}].click()`)
    await pause(300)
    assert.deepEqual(await settings.evaluate('[...document.querySelectorAll("[role=alert]")].map(el=>el.textContent)'), [])
  }
  check('扩展服务五个栏目均可加载')
  await main.invoke('open_settings', { destination: { page: 'plugins', pluginId: 'bbar.settings', tab: 'details' } })
  await until(() => settings.evaluate('!!document.querySelector(".plugin-details-page")'), '系统插件详情')
  assert.equal(await settings.evaluate('[...document.querySelectorAll(".plugin-details-page button")].some(b=>/卸载|停用/.test(b.textContent))'), false)
  for (const [command, args] of [
    ['set_plugin_enabled', { id: 'bbar.settings', enabled: false }], ['uninstall_plugin', { id: 'BBAR.SETTINGS', removeData: true }],
    ['set_plugin_auto_reload', { id: 'bbar.settings', enabled: true }], ['clear_plugin_data', { id: 'bbar.settings', scope: 'all' }],
    ['set_instruction_preferences', { id: 'bbar.settings', commandId: 'plugin:bbar.settings:settings:open', enabled: false }],
    ['session_action', { token, action: 'closePlugin' }], ['save_settings', {}],
  ]) await assert.rejects(() => rpc(command, args), undefined, command)
  assert.equal((await rpc('get_snapshot')).plugins.find(p => p.id === 'bbar.settings').enabled, true)
  check('系统插件界面和后端禁止停用、卸载、清理、指令停用与自我终止')
  await main.invoke('open_settings', { destination: { page: 'settings' } })
  assert.equal((await main.invoke('get_sessions')).filter(s => s.session.id === 'bbar.settings').length, 1)
  await until(() => settings.evaluate('!!document.querySelector(".settings-page")'), '复用设置实例')
  await settings.evaluate('document.querySelectorAll(".theme-choice")[1].click()')
  await until(async () => (await main.invoke('get_snapshot')).settings.theme === 'light', '主题保存')
  await until(() => main.evaluate('document.documentElement.dataset.theme === "light"'), '宿主主题同步')
  assert.equal(await settings.evaluate('document.documentElement.dataset.theme'), 'light')
  await rpc('preview_transparency', { value: 42 })
  await until(() => main.evaluate('document.documentElement.style.getPropertyValue("--acrylic-opacity")==="0.5800000000000001"'), '透明度预览同步')
  await shot('light-settings')
  check('单例复用、主题保存与跨 WebView 透明度预览')
  const hostSnapshot = await main.invoke('get_snapshot')
  const settingsSnapshot = await rpc('get_snapshot')
  assert.ok(hostSnapshot.commands.some(command => command.icon), '宿主快照保留命令图标')
  assert.ok(settingsSnapshot.commands.every(command => command.icon === null), '设置快照省略命令图标')
  assert.deepEqual(settingsSnapshot.plugins.map(plugin => [plugin.id, plugin.icon]), hostSnapshot.plugins.map(plugin => [plugin.id, plugin.icon]))
  const apps = await rpc('search_commands', { query: '', scope: 'apps' })
  assert.ok(apps.some(command => command.icon), '本地应用搜索仍返回图标')
  assert.ok((await rpc('get_host_catalog')).some(item => item.command.icon), '功能目录仍返回图标')
  assert.ok((await rpc('get_super_panel_catalog')).some(command => command.icon), '超级面板目录仍返回图标')
  await nav('本地应用')
  await until(() => settings.evaluate('[...document.querySelectorAll(".application-open .command-icon img")].some(image => image.complete && image.naturalWidth > 0)'), '本地应用图标加载')
  check('设置快照移除命令图标，插件图标、搜索与目录图标保持有效', {
    hostCommandBytes: Buffer.byteLength(JSON.stringify(hostSnapshot.commands)),
    settingsCommandBytes: Buffer.byteLength(JSON.stringify(settingsSnapshot.commands)),
  })
  await nav('通用设置')
  await until(() => settings.evaluate('!!document.querySelector(".settings-page")'), '通用设置就绪')
  await pause(300)
  await settings.evaluate(`(() => {
    const original = window.fetch, trace = { commands: [], events: [] };
    const receive = event => { if (['settings-changed', 'catalog-changed'].includes(event.detail.event)) trace.events.push(event.detail.event) };
    window.__settingsRefreshTrace = trace;
    window.fetch = function(url, options) {
      if (String(url).endsWith('/management_request')) trace.commands.push(JSON.parse(options.body).command);
      return original.call(this, url, options);
    };
    window.addEventListener('bbar-management', receive);
    window.__stopSettingsRefreshTrace = () => { window.fetch = original; window.removeEventListener('bbar-management', receive) };
  })()`)
  let refreshTrace
  try {
    await settings.evaluate('document.querySelector("[aria-label=显示最近使用]").click()')
    await until(async () => (await main.invoke('get_snapshot')).settings.showRecent === false, '设置开关保存')
    await until(() => settings.evaluate('window.__settingsRefreshTrace.events.includes("settings-changed") && window.__settingsRefreshTrace.events.includes("catalog-changed") && window.__settingsRefreshTrace.commands.includes("get_snapshot")'), '设置和目录事件合并刷新')
    await pause(300)
    refreshTrace = await settings.evaluate('window.__settingsRefreshTrace')
  } finally {
    await settings.evaluate('window.__stopSettingsRefreshTrace()')
  }
  assert.equal(refreshTrace.commands.filter(command => command === 'patch_settings').length, 1)
  assert.equal(refreshTrace.commands.filter(command => command === 'get_snapshot').length, 1)
  assert.equal(await settings.evaluate('document.querySelector("[aria-label=显示最近使用]").getAttribute("aria-checked")'), 'false')
  check('修改设置后两个变更事件仅触发一次快照刷新', refreshTrace)
  const mainWindow = [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat().find(w => w.Title === 'bBar').Handle
  await recordDetach(mainWindow)
  check(`附着设置页可录入原生 ${recordingShortcut}，不触发窗口分离`)
  await rpc('patch_settings', { change: { detachShortcut: 'Ctrl+Shift+D' } })
  await recordDetach(mainWindow, 'CTRL+D', 'Ctrl+D')
  assert.equal((await main.invoke('get_sessions')).find(s => s.session.token === token).lifecycle, 'foreground')
  check('附着设置页录入 Ctrl+D 时原生分离处理不会抢占按键')
  await Promise.all([rpc('patch_settings', { change: { showRecent: false } }), rpc('patch_settings', { change: { autoClearSeconds: 60 } })])
  assert.equal((await main.invoke('get_snapshot')).settings.showRecent, false)
  assert.equal((await main.invoke('get_snapshot')).settings.autoClearSeconds, 60)
  check('并发设置补丁合并保留各自字段')
  const snapshot = await main.invoke('get_snapshot')
  const command = snapshot.commands.find(c => c.kind === 'plugin' && !c.id.includes('bbar.settings'))
  const executed = await rpc('execute_command', { id: command.id, query: '' })
  assert.ok(executed.plugin?.token)
  const ordinary = await pluginClient(executed.plugin.token)
  await ordinary.evaluate('window.__BBAR_SYSTEM_SETTINGS__=true')
  await assert.rejects(() => ordinary.invoke('management_request', { command: 'get_snapshot', args: {} }))
  await assert.rejects(() => ordinary.invoke('open_settings', { destination: { page: 'settings' } }))
  check('普通插件伪造标记后仍无法访问管理接口')
  await main.invoke('open_settings', { destination: { page: 'running' } })
  await until(() => settings.evaluate('document.querySelectorAll(".session-row").length===1'), '会话实时列表隐藏设置自身')
  await rpc('session_action', { token: executed.plugin.token, action: 'close' })
  await until(() => settings.evaluate('document.querySelectorAll(".session-row").length===0'), '关闭普通插件后显示空列表')
  check('设置可管理其他插件，会话事件实时同步')
  assert.deepEqual(await settings.evaluate('window.__uiErrors'), [])
  await main.invoke('session_action', { token, action: 'close' })
  await until(async () => !(await main.invoke('get_sessions')).some(s => s.session.id === 'bbar.settings'), '关闭设置')
  await writeFile(join(development, 'auto-reload-marker.txt'), 'settings closed')
  await until(async () => (await main.invoke('get_plugin_history', { id: 'test.bbar.ui-probe' })).some(entry => entry.reason === 'automatic'), '设置关闭后宿主继续自动重载', 30000)
  const updated = JSON.parse(await readFile(join(development, 'bbar.json'), 'utf8'))
  updated.permissions.push('clipboard:read')
  await writeFile(join(development, 'bbar.json'), JSON.stringify(updated))
  await until(async () => !(await main.invoke('get_snapshot')).plugins.find(p => p.id === updated.id).autoReload, '权限增加暂停自动重载', 30000)
  check('设置关闭后自动重载继续，权限增加仍要求审核')
  await main.invoke('open_settings', { destination: { page: 'data' } })
  const reopened = await settingsReady()
  assert.notEqual(reopened, token)
  await until(() => settings.evaluate('document.querySelector(".manager-content")?.dataset.page === "data"'), '重开后深链接')
  assert.equal((await rpc('get_snapshot')).settings.theme, 'light')
  assert.ok((await rpc('get_development_status'))['test.bbar.ui-probe']?.message.includes('权限'))
  check('关闭后可重新创建设置，深链接和配置保持有效')
  await main.invoke('detach_session', { token: reopened })
  await until(async () => (await main.invoke('get_sessions')).find(s => s.session.token === reopened)?.lifecycle === 'detached', '分离设置窗口')
  assert.equal((await rpc('get_snapshot')).plugins.find(p => p.id === 'bbar.settings').enabled, true)
  await rpc('patch_settings', { change: { theme: 'dark' } })
  await until(() => main.evaluate('document.documentElement.dataset.theme === "dark"'), '独立窗口修改主题同步')
  await shot('detached-settings')
  check('设置窗口可分离且保留管理身份和配置同步')
  await main.invoke('open_settings', { destination: { page: 'settings' } })
  await until(() => settings.evaluate('!!document.querySelector("#detach-shortcut")'), '独立窗口通用设置')
  const detachedWindow = [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat().find(w => w.Title.includes('bBar 设置')).Handle
  await recordDetach(detachedWindow)
  check('分离设置窗口同样支持原生快捷键录入')
  await main.invoke('session_action', { token: reopened, action: 'close' })
  const rejected = await main.invoke('execute_command', { id: 'builtin:settings', query: '' })
  assert.equal(rejected.kind, 'navigate'); assert.equal(rejected.view, 'settings')
  check('原有 builtin:settings 命令保持兼容')
  report.passed = true
} catch (error) {
  report.error = error.stack
  report.passed = false
  if (settings) report.dom = await settings.evaluate('document.body.innerText').catch(String)
  console.error(error)
  process.exitCode = 1
} finally {
  for (const client of clients) client.socket.close()
  host?.kill()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`验收报告：${join(root, 'report.json')}`)
}
