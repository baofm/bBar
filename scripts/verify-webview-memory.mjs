import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { access, mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { parseArgs } from 'node:util'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const { values } = parseArgs({ options: {
  build: { type: 'string' }, executable: { type: 'string' }, output: { type: 'string' },
  rounds: { type: 'string', default: '3' }, 'expect-low': { type: 'boolean', default: false },
  'expect-visibility': { type: 'boolean', default: false }, auxiliary: { type: 'boolean', default: false },
} })
assert.ok(values.build && values.executable && values.output, 'Pass --build --executable --output')
const build = JSON.parse(await readFile(values.build, 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.(perf|review)\d+$/)
const executable = resolve(values.executable)
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const rounds = Number(values.rounds)
assert.ok(Number.isInteger(rounds) && rounds >= 0 && rounds <= 5)
const root = resolve(values.output), data = join(process.env.APPDATA, build.identifier)
const local = join(process.env.LOCALAPPDATA, build.identifier)
await assert.rejects(access(data), { code: 'ENOENT' })
await assert.rejects(access(join(root, 'report.json')), { code: 'ENOENT' })
await mkdir(root, { recursive: true }); await mkdir(data, { recursive: true })
await mkdir(join(data, '.acceptance'))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO metadata VALUES(?,?)').run('bundled-seeded', '1')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false }, theme: 'light' }))
db.close()
const report = { build, startedAt: new Date().toISOString(), rounds: [], checks: [], scope: 'Existing apps untouched. Isolated profiles, same runtime and settings; native idle samples have no CDP. Three samples per state after 15 seconds hidden, profiles reused between launches. UI regression runs separately with CDP. Not a long-duration leak test or GPU VRAM measurement.' }
let host, output = '', clients = []
function powershell(script, args = []) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve(script), ...args], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout
}
const desktop = action => powershell('scripts/window-test-native.ps1', ['-ProcessId', String(host.pid), '-Action', action, '-FunctionKey', '10'])
const mainWindow = () => [JSON.parse(desktop('list'))].flat().find(w => w.Title === 'bBar')
const snapshot = () => JSON.parse(powershell('scripts/settings-process-snapshot.ps1', ['-RootProcessId', String(host.pid)]))
const check = name => { report.checks.push(name); console.log(`PASS ${name}`) }
async function samples() {
  const result = []
  for (let i = 0; i < 3; i++) { result.push(snapshot()); await pause(1500) }
  return result
}
function start(debugging = false, background = false) {
  const env = { ...process.env }
  delete env.WEBVIEW2_USER_DATA_FOLDER; delete env.BBAR_DATA_DIR; delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
  if (debugging) env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=0'
  host = spawn(executable, background ? ['--background'] : [], { windowsHide: true, env, stdio: ['ignore', 'pipe', 'pipe'] })
  output = ''; host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
}
async function stop() {
  for (const c of clients) c.socket.close()
  clients = []
  if (host && host.exitCode === null) {
    spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, encoding: 'utf8' })
    await until(() => host.exitCode !== null || host.signalCode !== null, 'isolated host exit')
  }
  await writeFile(join(root, `host-${Date.now()}.log`), output)
}
async function page(predicate) {
  const target = await until(async () => {
    try { return (await targets([data, local])).find(predicate) }
    catch (error) {
      // A just-closed isolated plugin can drop its CDP socket during discovery.
      if (['UND_ERR_SOCKET', 'ECONNRESET'].includes(error.cause?.code)) return undefined
      throw error
    }
  }, 'WebView target', 40000)
  const c = await connect(target); clients.push(c); return c
}
async function memoryLevel(expected) {
  if (!values['expect-low']) return
  const path = join(data, '.acceptance', 'launcher-memory.json')
  await until(async () => {
    try { return JSON.parse(await readFile(path, 'utf8')).level === expected } catch { return false }
  }, `native memory level ${expected}`, 16000)
}
async function controllerVisible(label, expected) {
  if (!values['expect-visibility']) return
  await until(async () => {
    try { return JSON.parse(await readFile(join(data, '.acceptance', `${label}.visibility.json`), 'utf8')).visible === expected } catch { return false }
  }, `${label} native controller visible=${expected}`)
}
try {
  for (let round = 0; round < rounds; round++) {
    start()
    await until(() => mainWindow()?.Visible, 'visible launcher', 40000)
    desktop('show-main'); await pause(5000)
    const entry = { round: round + 1, visible: await samples() }
    desktop('hide-main')
    await until(() => !mainWindow().Visible, 'native close request hides launcher')
    await pause(15000)
    entry.hidden = await samples()
    await memoryLevel(1)
    desktop('show-main')
    assert.equal(mainWindow().Visible, true)
    await memoryLevel(0)
    entry.restored = await samples()
    report.rounds.push(entry)
    await stop()
    check(`round ${round + 1}: native hide and shortcut restore`)
  }
  const fixture = resolve('tests/fixtures/ui-probe')
  const manifest = JSON.parse(await readFile(join(fixture, 'bbar.json'), 'utf8'))
  const connection = new DatabaseSync(join(data, 'bbar.db'))
  if (rounds > 0) connection.prepare('INSERT INTO plugins(id,manifest,root,enabled,source_type) VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
  else {
    connection.exec('CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL)')
    connection.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
  }
  connection.close()
  start(true, true)
  const main = await page(t => t.url === 'http://tauri.localhost/')
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), 'launcher ready')
  assert.equal(mainWindow().Visible, false)
  await controllerVisible('main', false)
  await pause(12000); await memoryLevel(1)
  desktop('show-main'); await memoryLevel(0); await controllerVisible('main', true)
  desktop('minimize-main'); await pause(12000); await memoryLevel(1); await controllerVisible('main', false)
  desktop('restore-main'); await memoryLevel(0); await controllerVisible('main', true)
  const initial = await main.invoke('get_snapshot')
  assert.equal(initial.version, build.version)
  const s = await main.invoke('open_settings', { destination: { page: 'settings' } })
  const settings = await page(t => t.url.includes(s.token.slice(7)))
  await until(() => settings.evaluate('!!document.querySelector(".sidebar")'), 'settings ready')
  await main.invoke('detach_session', { token: s.token })
  await main.invoke('hide_window')
  await pause(12000); await memoryLevel(1)
  const rpc = (command, args = {}) => settings.invoke('management_request', { command, args })
  assert.equal((await rpc('get_snapshot')).version, initial.version)
  await rpc('patch_settings', { change: { theme: 'dark' } })
  desktop('show-main'); await memoryLevel(0)
  await until(() => main.evaluate('document.documentElement.dataset.theme === "dark"'), 'hidden launcher receives settings change')
  assert.ok((await main.invoke('search_commands', { query: '设置' })).length)
  check('background startup, detached settings and search remain usable')
  for (const shared of [true, false]) {
    await rpc('patch_settings', { change: { sharePluginBrowser: shared } })
    const result = await main.invoke('execute_command', { id: `plugin:${manifest.id}:main:open`, query: '' })
    const token = result.plugin.token
    const plugin = await page(t => t.url.includes(token.slice(7)))
    await until(async () => (await main.invoke('get_session', { token })).runtime.state === 'ready', 'plugin ready')
    await plugin.evaluate('document.querySelector("#input").value="memory draft"; window.memoryTicks=0; window.memoryTimer=setInterval(()=>window.memoryTicks++,500)')
    await main.invoke('hide_window'); await pause(12000); await memoryLevel(1)
    assert.ok(await plugin.evaluate('window.memoryTicks > 0'), 'plugin scripts must continue while hidden')
    desktop('show-main'); await memoryLevel(0)
    assert.equal(await plugin.evaluate('document.querySelector("#input").value'), 'memory draft')
    assert.equal((await main.invoke('get_session', { token })).runtime.state, 'ready')
    await plugin.evaluate('clearInterval(window.memoryTimer)')
    await main.invoke('session_action', { token, action: 'close' })
    check(`${shared ? 'shared' : 'isolated'} plugin keeps its draft and running scripts`)
  }
  if (values.auxiliary) {
    await rpc('patch_settings', { change: { floatingBall: true, superPanel: { masterEnabled: true, shortcut: 'Ctrl+Alt+Shift+F9' } } })
    const ball = await page(t => t.url.includes('window=floating-ball') && !t.url.includes('floating-ball-menu'))
    await controllerVisible('floating-ball', true)
    await rpc('patch_settings', { change: { floatingBall: false } })
    await controllerVisible('floating-ball', false)
    await rpc('patch_settings', { change: { floatingBall: true } })
    await controllerVisible('floating-ball', true)
    await main.invoke('hide_window')
    await ball.invoke('floating_ball_action', { action: 'menu' })
    const menu = await page(t => t.url.includes('window=floating-ball-menu'))
    await controllerVisible('floating-ball-menu', true)
    await menu.invoke('tray_menu_action', { action: 'dismiss' })
    await controllerVisible('floating-ball-menu', false)
    await ball.invoke('floating_ball_action', { action: 'menu' })
    await controllerVisible('floating-ball-menu', true)
    await menu.invoke('tray_menu_action', { action: 'dismiss' })
    await main.invoke('show_super_panel')
    const panel = await page(t => t.url.includes('window=super-panel'))
    await until(() => panel.evaluate('!!document.querySelector(".super-panel-window")'), 'super panel UI')
    await controllerVisible('super-panel', true)
    await panel.invoke('super_panel_action', { action: 'close' })
    await controllerVisible('super-panel', false)
    await main.invoke('show_super_panel')
    await controllerVisible('super-panel', true)
    await panel.invoke('super_panel_action', { action: 'close' })
    await controllerVisible('super-panel', false)
    await rpc('patch_settings', { change: { floatingBall: false, superPanel: { masterEnabled: false } } })
    check('floating ball, its menu and super panel hide and reopen their controllers')
  }
  await main.invoke('session_action', { token: s.token, action: 'close' })
  for (let i = 0; i < 5; i++) { await main.invoke('hide_window'); await pause(100); desktop('show-main') }
  await pause(12000); await memoryLevel(0)
  assert.equal(mainWindow().Visible, true)
  assert.ok((await main.invoke('search_commands', { query: '设置' })).length)
  check('rapid hide/show cannot apply a stale low-memory request')
  if (values['expect-visibility']) {
    await controllerVisible('main', true)
    await main.evaluate('window.memoryFrames=0; window.memoryFrame=()=>{window.memoryFrames++;requestAnimationFrame(window.memoryFrame)};requestAnimationFrame(window.memoryFrame)')
    await until(() => main.evaluate('window.memoryFrames>3'), 'visible launcher renders')
    await main.invoke('hide_window'); await controllerVisible('main', false)
    await pause(1000)
    const frame = await main.evaluate('window.memoryFrames')
    await pause(1500)
    assert.ok(await main.evaluate(`window.memoryFrames <= ${frame + 1}`), 'hidden launcher stops animation frames')
    desktop('show-main'); await controllerVisible('main', true)
    await until(() => main.evaluate(`window.memoryFrames>${frame + 3}`), 'restored launcher renders')
    await main.evaluate('document.querySelector(".search-field input").focus()')
    await main.send('Input.insertText', { text: '设置' })
    await until(() => main.evaluate('document.querySelector(".search-field input").value === "设置"'), 'restored launcher accepts input')
    const screenshot = await main.send('Page.captureScreenshot', { format: 'png' })
    await writeFile(join(root, 'restored-launcher.png'), Buffer.from(screenshot.data, 'base64'))
    check('hidden controller stops animation frames and restored launcher paints')
  }
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
} finally {
  await stop()
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`Report: ${join(root, 'report.json')}`)
}
