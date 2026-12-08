import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { cp, mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, openPluginManager } from './lib/webview-test.mjs'
import { run } from './lib/run.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
assert.equal(build.profile, 'debug')
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/plugin-focus/after-${Date.now()}`)
const data = join(root, 'data'), fixture = join(root, 'file-share'), probe = join(root, 'focus-probe')
await mkdir(data, { recursive: true })
const installed = new DatabaseSync(join(process.env.APPDATA, 'dev.bbar.desktop', 'bbar.db'), { readOnly: true })
const record = installed.prepare('SELECT manifest,root FROM plugins WHERE id=?').get('dev.bbar.file-share')
installed.close()
assert.ok(record, '需要已安装的 File Share 插件作为真实回归样本')
const manifest = JSON.parse(record.manifest)
await cp(record.root, fixture, { recursive: true })
await mkdir(probe)
const probeManifest = {
  schemaVersion: 2, id: 'test.plugin-focus', name: '焦点回归测试', version: '1.0.0',
  engines: { bbar: '>=0.1.0, <1.0.0', api: '2' }, main: 'index.html',
  features: [
    { code: 'open', title: '焦点测试', instructions: [{ id: 'open', label: '焦点测试', trigger: { type: 'command' } }] },
    { code: 'background', title: '后台焦点测试', background: true, instructions: [{ id: 'background', label: '后台焦点测试', trigger: { type: 'command' } }] },
  ],
}
await writeFile(join(probe, 'bbar.json'), JSON.stringify(probeManifest))
await writeFile(join(probe, 'index.html'), '<!doctype html><html><body><input aria-label="焦点输入"><button>焦点按钮</button><script src="app.js"></script></body></html>')
await writeFile(join(probe, 'app.js'), 'window.enters=0;window.ready=false;bbar.onReady(async()=>{await new Promise(r=>setTimeout(r,300));window.ready=true});bbar.onEnter(()=>window.enters++);')
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, record.manifest, fixture, 1, 'package')
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(probeManifest.id, JSON.stringify(probeManifest), probe, 1, 'directory')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({
  theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: true, launchAtLogin: false,
  autoPasteSeconds: -1, doubleCtrl: false, floatingBall: false, superPanel: { masterEnabled: false },
}))
db.close()
const nativeScript = resolve('scripts/observe-plugin-focus.ps1')
const otherHandle = Number((await run('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', nativeScript, '-Action', 'external-target'], { captureStdout: true })).trim())
const host = spawn(executable, [], {
  windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' },
  stdio: ['ignore', 'pipe', 'pipe'],
})
let output = '', main
host.stdout.on('data', b => output += b)
host.stderr.on('data', b => output += b)
const connections = []
const iterations = process.argv.includes('--quick') ? 1 : 3
const report = { build, plugin: { id: manifest.id, version: manifest.version }, startedAt: new Date().toISOString(), checks: [] }
const native = async (action, options = {}) => {
  const args = ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', nativeScript, '-ProcessId', String(host.pid), '-Action', action]
  for (const [name, value] of Object.entries(options)) args.push(`-${name}`, String(value))
  const result = await run('powershell.exe', args, { captureStdout: true })
  return result.trim() ? JSON.parse(result.replace(/^\uFEFF/, '')) : null
}
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const c = await connect(target); connections.push(c); return c }
const sessions = () => main.invoke('get_sessions')
const state = async () => (await native('state')).State
async function show() {
  const current = await state()
  if (current.Visible && !current.Foreground) await main.invoke('hide_window')
  await run('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', 'show-main', '-FunctionKey', '10'])
  assert.equal((await state()).Foreground, true, '测试宿主应在前台')
}
function passed(name, detail = {}) {
  report.checks.push({ name, ...detail, status: 'passed' })
  console.log(JSON.stringify(report.checks.at(-1)))
}
async function observe(name, expected, duration = 1500, button) {
  const path = join(root, name + '.json')
  await native(button ? 'click' : 'observe', { OutputPath: path, DurationMs: duration, ...(button ? { Name: button } : {}) })
  const log = JSON.parse((await readFile(path, 'utf8')).replace(/^\uFEFF/, ''))
  assert.ok(log.Samples.length > 20)
  for (const [key, value] of Object.entries(expected)) assert.ok(log.Samples.every(s => s[key] === value), `${name}: ${key} 应保持 ${value}`)
  passed(name, { samples: log.Samples.length, durationMs: log.DurationMs })
  return log
}
async function pluginPage(id) {
  const session = await until(async () => (await sessions()).find(p => p.session.id === id && p.runtime.state === 'ready'), `插件 ${id} 就绪`)
  assert.equal(session.runtime.debugging, false)
  const page = await connection(await until(async () => (await discover()).find(t => t.url.includes(session.session.token.slice(7))), '插件 WebView'))
  return { session, page }
}
async function resetPlugin() {
  await main.invoke('set_plugin_enabled', { id: manifest.id, enabled: false })
  assert.ok(!(await sessions()).some(p => p.session.id === manifest.id))
  await main.invoke('set_plugin_enabled', { id: manifest.id, enabled: true })
  await show()
}
async function search(text) {
  await until(() => main.evaluate('!!document.querySelector(".search-field input") && !document.querySelector(".search-field input").disabled'), '搜索输入可用')
  await main.evaluate(`(()=>{const i=document.querySelector('.search-field input');i.value=${JSON.stringify(text)};i.dispatchEvent(new Event('input',{bubbles:true}));})()`)
}
async function focusOther() {
  await native('focus-other', { OtherHandle: otherHandle })
  const current = await state()
  assert.equal(current.ForegroundRoot, otherHandle, '必须实际切换到外部测试窗口')
}
async function assertBlur(name) {
  await focusOther()
  await until(async () => !(await state()).Visible, '真正失焦后隐藏', 5000)
  await observe(name, { Visible: false, Foreground: false }, 1000)
}

try {
  main = await connection(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('window=') && !t.url.includes('bbar-plugin.')), '主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '宿主就绪')
  assert.equal((await main.invoke('get_snapshot')).settings.hideOnBlur, true)
  await show()
  for (let i = 1; i <= iterations; i++) {
    await resetPlugin()
    await openPluginManager(main)
    await search('File Share')
    await until(() => main.evaluate('document.querySelectorAll(".plugin-card").length === 1'), '唯一插件卡片')
    await observe(`manager-cold-${i}`, { Visible: true, Foreground: true }, 4000, '打开')
    const { page } = await pluginPage(manifest.id)
    await until(() => page.evaluate('document.body.innerText.includes("添加文件")'), '真实插件页面加载完成')
  }
  for (let i = 1; i <= iterations; i++) {
    await resetPlugin()
    await main.evaluate(`document.querySelector('[aria-label="返回搜索"]')?.click()`)
    await search('文件共享')
    await until(() => main.evaluate('Array.from(document.querySelectorAll(".command-activate")).some(b=>b.textContent.includes("文件共享")&&!b.disabled)'), '文件共享搜索结果')
    await observe(`search-cold-${i}`, { Visible: true, Foreground: true }, 4000, '文件共享，File Share 文件共享')
    await pluginPage(manifest.id)
  }
  let { session, page } = await pluginPage(manifest.id)
  await observe('plugin-modal-button', { Visible: true, Foreground: true }, 1200, '分享文本')
  await page.evaluate('document.querySelector("textarea").focus();document.querySelector("textarea").value="focus regression"')
  assert.equal(await page.evaluate('document.activeElement.tagName'), 'TEXTAREA')
  await observe('plugin-input-focus', { Visible: true, Foreground: true })
  await observe('plugin-modal-close', { Visible: true, Foreground: true }, 1000, '取消')
  await native('click', { Name: '添加文件', OutputPath: join(root, 'native-dialog-open.json'), DurationMs: 1200 })
  const dialogState = await native('state')
  const dialog = dialogState.Windows.find(w => w.Visible && w.Class === '#32770' && w.Owner === dialogState.Windows.find(w => w.Title === 'bBar').Handle)
  assert.ok(dialog, '应打开归属宿主的原生文件选择框')
  await observe('native-dialog-preserves-host', { Visible: true }, 1200)
  await native('cancel-dialog')
  await until(async () => (await state()).Foreground, '取消文件选择后焦点返回')
  await observe('native-dialog-return', { Visible: true, Foreground: true })
  await native('screenshot', { OutputPath: join(root, 'file-share-after.png') })

  await focusOther()
  await until(async () => !(await state()).Visible, '切换外部窗口后正常失焦隐藏')
  passed('external-window-hides-plugin')
  await show()
  await observe('reopen-existing-plugin', { Visible: true, Foreground: true })
  assert.equal((await pluginPage(manifest.id)).session.session.token, session.session.token)
  await assertBlur('external-window-hides-again')
  await show()
  await main.invoke('set_window_hold', { enabled: true })
  await focusOther()
  await observe('manual-hold-preserves-window', { Visible: true, Foreground: false })
  await main.invoke('set_window_hold', { enabled: false })
  await show()
  await assertBlur('hide-restored-after-manual-hold')
  await show()
  const snapshot = await main.invoke('get_snapshot')
  await main.invoke('save_settings', { settings: { ...snapshot.settings, hideOnBlur: false }, retryShortcut: false, panelChanges: {} })
  await focusOther()
  await observe('hide-on-blur-disabled', { Visible: true, Foreground: false })
  await main.invoke('save_settings', { settings: snapshot.settings, retryShortcut: false, panelChanges: {} })
  await show()
  await assertBlur('hide-on-blur-restored')

  await main.invoke('set_plugin_enabled', { id: manifest.id, enabled: false })
  await main.invoke('execute_command', { id: 'plugin:test.plugin-focus:background:background', query: '' })
  const background = await pluginPage(probeManifest.id)
  assert.equal(background.session.lifecycle, 'background')
  assert.equal(await background.page.evaluate('ready'), true)
  await observe('background-initialize-no-show', { Visible: false, Foreground: false }, 2500)
  await main.invoke('execute_command', { id: 'plugin:test.plugin-focus:background:background', query: '' })
  await until(() => background.page.evaluate('enters >= 2'), '后台指令再次到达')
  await observe('background-event-no-show', { Visible: false, Foreground: false })
  await show()
  await main.invoke('execute_command', { id: 'plugin:test.plugin-focus:open:open', query: '' })
  await until(async () => (await sessions()).some(s => s.session.id === probeManifest.id && s.lifecycle === 'foreground'), '后台页面重新进入前台')
  await observe('background-page-foreground-entry', { Visible: true, Foreground: true })
  assert.equal((await pluginPage(probeManifest.id)).session.session.token, background.session.session.token)
  await main.invoke('session_action', { token: background.session.session.token, action: 'debug' })
  await until(async () => (await sessions()).find(s => s.session.id === probeManifest.id)?.runtime.debugging, '开发调试模式')
  await focusOther()
  await observe('devtools-preserves-window', { Visible: true, Foreground: false })
  await main.invoke('session_action', { token: background.session.session.token, action: 'debug' })
  await show()
  await assertBlur('hide-restored-after-devtools')
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'
  report.error = error.stack
  report.native = await native('state').catch(() => null)
  console.error(error)
  process.exitCode = 1
  if (main) report.ui = await main.evaluate('document.body.innerText').catch(() => '')
} finally {
  connections.forEach(c => c.socket.close())
  if (host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  await writeFile(join(root, 'host.log'), output)
  await writeFile('artifacts/plugin-focus/latest.txt', root)
  console.log(`结果：${join(root, 'report.json')}`)
}
