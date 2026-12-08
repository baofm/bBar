import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { cp, mkdir, readFile, writeFile } from 'node:fs/promises'
import { DatabaseSync } from 'node:sqlite'
import { resolve, join } from 'node:path'
import { connect, targets, until, openPluginManager } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/plugin-runtime-settings/run-${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const fixture = join(root, 'probe')
await cp('tests/fixtures/platform-v2-probe', fixture, { recursive: true })
const manifest = JSON.parse(await readFile(join(fixture, 'bbar.json'), 'utf8'))
const uiRoot = resolve('tests/fixtures/ui-probe')
const uiManifest = JSON.parse(await readFile(join(uiRoot, 'bbar.json'), 'utf8'))
const disabled = { ...manifest, id: 'test.runtime.disabled', name: '停用启动测试' }
const inputOnly = { ...manifest, id: 'test.runtime.input-only', name: '输入限定测试', features: manifest.features.filter(f => f.search) }
const defaults = { autoDetach: false, terminateOnExit: false, runAtStartup: false, allowSearchPush: false }
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');CREATE TABLE plugin_runtime_settings(plugin_id TEXT PRIMARY KEY,value TEXT NOT NULL)")
for (const [p, path, enabled] of [[manifest, fixture, 1], [uiManifest, uiRoot, 1], [disabled, fixture, 0], [inputOnly, fixture, 1]]) db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(p.id, JSON.stringify(p), path, enabled, 'package')
db.prepare('INSERT INTO plugin_runtime_settings VALUES(?,?)').run(disabled.id, JSON.stringify({ ...defaults, runAtStartup: true }))
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } })); db.close()
let host, main, output = ''
const connections = []
const report = { build, checks: [], startedAt: new Date().toISOString() }
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const value = await connect(target); connections.push(value); return value }
const settings = async (values, id = manifest.id) => main.invoke('set_plugin_runtime_settings', { id, settings: { ...defaults, ...values } })
const sessions = () => main.invoke('get_sessions')
const open = async (id = manifest.id, code = 'main:open') => {
  const result = await main.invoke('execute_command', { id: `plugin:${id}:${code}`, query: '' })
  await until(async () => (await sessions()).find(p => p.session.token === result.plugin.token && p.runtime.state === 'ready'), '插件就绪')
  return result.plugin
}
const pageFor = async token => connection(await until(async () => (await discover()).find(t => t.url.includes(token.slice(7))), '插件页面'))
async function start(background = false) {
  host = spawn(executable, background ? ['--background'] : [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => output += bytes); host.stderr.on('data', bytes => output += bytes)
  main = await connection(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('window=') && !t.url.includes('bbar-plugin.')), '主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '主页面就绪')
}
async function stop() {
  connections.splice(0).forEach(c => c.socket.close())
  if (host?.exitCode === null) {
    spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
    await until(() => host.exitCode !== null || host.signalCode !== null, '测试宿主退出')
  }
}
async function screenshot(name) {
  const image = await main.send('Page.captureScreenshot')
  await writeFile(join(root, name), Buffer.from(image.data, 'base64'))
}
try {
  await start()
  assert.deepEqual((await main.invoke('get_plugin_details', { id: manifest.id })).runtimeSettings, defaults)
  await assert.rejects(() => settings({ allowSearchPush: true }, uiManifest.id), /未声明动态搜索能力/)
  await assert.rejects(() => settings({ runAtStartup: true }, inputOnly.id), /没有可无输入启动/)
  assert.equal((await sessions()).length, 0)
  check('默认关闭、无能力接口拒绝、停用插件不自启')

  await openPluginManager(main)
  await main.evaluate(`Array.from(document.querySelectorAll('.plugin-card')).find(c=>c.textContent.includes('界面')).querySelectorAll('button').forEach(b=>{if(b.textContent.trim()==='详情')b.click()})`)
  await until(() => main.evaluate('!!document.querySelector("[aria-label=运行设置]") && !document.querySelector("[aria-label=运行设置]").disabled'), '运行设置入口')
  await main.evaluate('document.querySelector("[aria-label=运行设置]").click()')
  assert.equal(await main.evaluate('document.querySelectorAll(".plugin-runtime-option").length'), 4)
  assert.equal(await main.evaluate('document.querySelectorAll(".plugin-runtime-option")[3].disabled'), true)
  await main.evaluate('document.querySelectorAll(".plugin-runtime-option")[0].click()')
  await until(async () => (await main.invoke('get_plugin_details', { id: uiManifest.id })).runtimeSettings.autoDetach, '即时保存')
  await screenshot('settings-dark.png')
  await main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 })
  await until(() => main.evaluate('!document.querySelector(".plugin-runtime-popover")'), 'Esc 关闭运行设置')
  assert.equal(await main.evaluate('!!document.querySelector(".plugin-details-page")'), true)
  const snapshot = await main.invoke('get_snapshot')
  await main.invoke('save_settings', { settings: { ...snapshot.settings, theme: 'light' }, panelChanges: {} })
  await main.evaluate('document.querySelector("[aria-label=运行设置]").click()')
  await screenshot('settings-light.png')
  const outside = await main.evaluate('(()=>{const r=document.querySelector(".plugin-detail-heading h1").getBoundingClientRect();return {x:r.x+5,y:r.y+5}})()')
  await main.send('Input.dispatchMouseEvent', { type: 'mousePressed', button: 'left', clickCount: 1, ...outside })
  await main.send('Input.dispatchMouseEvent', { type: 'mouseReleased', button: 'left', clickCount: 1, ...outside })
  assert.equal(await main.evaluate('!!document.querySelector(".plugin-runtime-popover")'), false)
  check('详情四项开关、能力置灰、点击即保存、Esc/外部点击关闭、双主题')

  let session = await open()
  let page = await pageFor(session.token)
  await assert.rejects(() => page.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: defaults }))
  await page.evaluate('window.runtimeDraft = "keep"')
  await main.invoke('session_action', { token: session.token, action: 'back' })
  assert.equal((await sessions())[0].lifecycle, 'background')
  const reused = await open()
  assert.equal(reused.token, session.token)
  assert.equal(await page.evaluate('window.runtimeDraft'), 'keep')
  await settings({ terminateOnExit: true })
  await main.invoke('session_action', { token: session.token, action: 'back' })
  assert.equal((await sessions()).length, 0)
  session = await open()
  assert.notEqual(session.token, reused.token)
  await main.invoke('session_action', { token: session.token, action: 'close' })
  check('关闭退出选项可后台复用；开启后销毁，重开新实例；插件无权修改设置')

  await settings({ autoDetach: true })
  const height = await main.evaluate('window.innerHeight')
  session = await open()
  assert.match(session.windowLabel, /^detached-/)
  assert.equal(await main.evaluate('window.innerHeight'), height)
  page = await pageFor(session.token)
  assert.equal(await page.evaluate('window.__BBAR_WINDOW_TYPE__'), 'detached')
  await page.evaluate('window.runtimeDraft = "detached"')
  assert.equal((await open()).token, session.token)
  assert.equal(await page.evaluate('window.runtimeDraft'), 'detached')
  await main.invoke('session_action', { token: session.token, action: 'close' })
  await settings({})
  session = await open()
  assert.equal(session.windowLabel, 'main')
  await main.invoke('session_action', { token: session.token, action: 'back' })
  await settings({ autoDetach: true })
  const moved = await open()
  assert.equal(moved.token, session.token)
  assert.match(moved.windowLabel, /^detached-/)
  await main.invoke('session_action', { token: session.token, action: 'close' })
  check('自动分离直接打开独立窗口、主窗高度不跳、单实例复用、后台实例再打开自动分离')

  assert.deepEqual(await main.invoke('get_dynamic_results', { query: 'probe off', revision: 100000 }), [])
  assert.equal((await sessions()).length, 0)
  await settings({ allowSearchPush: true })
  const results = await main.invoke('get_dynamic_results', { query: 'probe on', revision: 100001 })
  assert.equal(results.length, 1)
  const token = (await sessions())[0].session.token
  page = await pageFor(token)
  const late = main.invoke('get_dynamic_results', { query: 'probe slow', revision: 100002 })
  await until(() => page.evaluate('probe.searches.includes("probe slow")'), '慢请求已开始')
  await settings({})
  assert.deepEqual(await late, [])
  await assert.rejects(() => main.invoke('execute_command', { id: results[0].id, query: 'probe on' }), /过期|关闭/)
  assert.deepEqual(await main.invoke('get_dynamic_results', { query: 'probe off', revision: 100003 }), [])
  await main.invoke('session_action', { token, action: 'close' })
  check('搜索推送按开关启停、慢响应取消、旧结果不能执行')

  await settings({ autoDetach: true, runAtStartup: true })
  await stop(); await start(true)
  const started = await until(async () => (await sessions()).find(p => p.session.id === manifest.id && p.runtime.state === 'ready'), '随主程序启动')
  assert.equal(started.lifecycle, 'background')
  assert.equal((await sessions()).length, 1)
  page = await pageFor(started.session.token)
  assert.equal(await page.evaluate('probe.entries[0].from'), 'startup')
  assert.equal(await page.evaluate('probe.entries[0].visible'), false)
  const windowResult = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', 'list'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(windowResult.status, 0, windowResult.stderr)
  const startupWindows = [JSON.parse(windowResult.stdout)].flat()
  assert.equal(startupWindows.some(w => w.Visible && w.Title === 'bBar'), false, JSON.stringify(startupWindows))
  assert.deepEqual((await main.invoke('get_plugin_details', { id: manifest.id })).runtimeSettings, { ...defaults, autoDetach: true, runAtStartup: true })
  session = await open()
  assert.equal(session.token, started.session.token)
  assert.match(session.windowLabel, /^detached-/)
  await settings({ autoDetach: true })
  await stop(); await start(true)
  assert.equal((await sessions()).length, 0)
  check('设置重启保留、自启后台不抢焦点、自动分离与自启组合、关闭自启后不运行')
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'; report.error = error.stack; process.exitCode = 1; console.error(error)
} finally {
  await stop()
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  await writeFile('artifacts/plugin-runtime-settings/latest-run.txt', root)
  console.log(`结果：${join(root, 'report.json')}`)
}
