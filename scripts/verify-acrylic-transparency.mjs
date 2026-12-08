import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { createHash } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/acrylic-transparency/review-${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const pluginRoot = resolve('tests/fixtures/ui-probe')
const manifest = JSON.parse(await readFile(join(pluginRoot, 'bbar.json'), 'utf8'))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL)")
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, superPanel: { masterEnabled: true, shortcut: 'Ctrl+Alt+Shift+F11' } }))
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), pluginRoot, 1, 'directory')
db.close()

let host, main, handle, output = ''
const connections = [], report = { build, root, checks: [] }
const check = name => { report.checks.push(name); console.log('PASS ' + name) }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
async function connection(target) { const page = await connect(target); connections.push(page); return page }
const native = (file, args = []) => {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', file), '-ProcessId', String(host.pid), ...args], { windowsHide: true, encoding: 'utf8', timeout: 15000 })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout
}
const settings = async () => (await main.invoke('get_snapshot')).settings
const sliderValue = () => main.evaluate('document.querySelector("#acrylic-transparency").valueAsNumber')
const background = page => page.evaluate('getComputedStyle(document.querySelector(".app-shell") || document.querySelector(".tray-menu")).backgroundColor')
async function tray() {
  native('tray-menu-native.ps1')
  return connection(await until(async () => (await discover()).find(t => t.url.includes('window=tray-menu')), '托盘菜单'))
}
async function openSettings() {
  await (await tray()).invoke('tray_menu_action', { action: 'settings' })
  await until(() => main.evaluate('!!document.querySelector("#acrylic-transparency")'), '透明度滑块')
  handle = [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat().find(w => w.Title === 'bBar').Handle
  native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'focus'])
}
async function preview(value, commit = false) {
  await main.evaluate(`{const input=document.querySelector('#acrylic-transparency');input.value=${value};input.dispatchEvent(new Event('input',{bubbles:true}));${commit ? "input.dispatchEvent(new Event('change',{bubbles:true}));" : ''}}`)
  if (commit) await until(async () => (await settings()).acrylicTransparency === value, '透明度保存')
  await pause(30)
}
async function screenshot(name) {
  native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'screenshot', '-OutputPath', join(root, name)])
}
async function theme(index) {
  await main.evaluate(`document.querySelectorAll('.theme-choice')[${index}].click()`)
  await until(() => main.evaluate('document.querySelector(".settings-page").getAttribute("aria-busy")==="false"'), '主题保存')
}
async function start() {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => output += bytes); host.stderr.on('data', bytes => output += bytes)
  main = await connection(await until(async () => (await discover()).find(t => t.url === 'http://tauri.localhost/'), '主窗口', 30000))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '启动完成')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold', { enabled: true })
}
async function stop() {
  await (await tray()).send('Runtime.evaluate', { expression: 'void window.__TAURI_INTERNALS__.invoke("tray_menu_action",{action:"quit"})' })
  await until(() => host.exitCode !== null, '正常退出')
  connections.splice(0).forEach(page => page.socket.close())
  host = undefined
}
try {
  await start(); await openSettings()
  assert.equal((await settings()).acrylicTransparency, null)
  assert.equal(await sliderValue(), 14)
  assert.equal(await background(main), 'rgba(16, 16, 16, 0.863)')
  check('旧配置继续使用原来的深色亚克力效果')

  await main.evaluate(`{window.__transparencyFrames=[];document.querySelector('#acrylic-transparency').addEventListener('input',()=>{const frame={value:document.querySelector('#acrylic-transparency').valueAsNumber,saved:window.__TAURI_INTERNALS__.invoke('get_snapshot').then(s=>s.settings.acrylicTransparency)};window.__transparencyFrames.push(frame);requestAnimationFrame(()=>frame.background=getComputedStyle(document.querySelector('.app-shell')).backgroundColor)})}`)
  const range = await main.evaluate(`(()=>{const r=document.querySelector('#acrylic-transparency').getBoundingClientRect();return {x:r.x+7,y:r.y+r.height/2,width:r.width-14,scale:devicePixelRatio}})()`)
  const point = value => ({ x: range.x + range.width * value / 100, y: range.y })
  native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'drag', '-X', String(point(14).x), '-Y', String(range.y), '-DeltaX', String(Math.round((point(70).x - point(14).x) * range.scale)), '-DeltaY', '0'])
  const dragged = await sliderValue()
  assert.ok(dragged >= 69 && dragged <= 71, String(dragged))
  const frames = await main.evaluate('Promise.all(window.__transparencyFrames.map(async frame=>({...frame,saved:await frame.saved})))')
  assert.ok(frames.length >= 5)
  for (const frame of frames) {
    assert.equal(frame.saved, null)
    assert.equal(frame.background, `rgba(16, 16, 16, ${(100 - frame.value) / 100})`)
  }
  await until(async () => (await settings()).acrylicTransparency === dragged, '松开后保存')
  check('真实鼠标拖动持续预览，拖动过程不写配置，松开后自动保存')

  native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'keys', '-Keys', 'RIGHT'])
  await until(async () => (await settings()).acrylicTransparency === dragged + 1, '键盘微调保存')
  const stable = await background(main)
  await main.evaluate(`{const input=document.querySelector('#acrylic-transparency');Object.defineProperty(input,'valueAsNumber',{value:101,configurable:true});input.dispatchEvent(new Event('input',{bubbles:true}));delete input.valueAsNumber}`)
  await pause(30)
  await main.evaluate(`document.querySelector('#acrylic-transparency').dispatchEvent(new Event('change',{bubbles:true}))`)
  await until(() => main.evaluate('!!document.querySelector(".toast-message.error")'), '保存失败提示')
  assert.equal(await sliderValue(), dragged + 1)
  assert.equal(await background(main), stable)
  await main.evaluate('document.querySelector(".toast-message button")?.click()')
  check('方向键可微调，保存失败时控件与背景同时恢复')

  await main.evaluate(`{const input=document.querySelector('#acrylic-transparency');input.value=60;input.dispatchEvent(new Event('input',{bubbles:true}));input.dispatchEvent(new Event('change',{bubbles:true}));input.value=80;input.dispatchEvent(new Event('input',{bubbles:true}))}`)
  await until(async () => (await settings()).acrylicTransparency === 60, '前一次保存完成')
  assert.equal(await sliderValue(), 80)
  assert.equal(await background(main), 'rgba(16, 16, 16, 0.2)')
  await main.evaluate(`document.querySelector('#acrylic-transparency').dispatchEvent(new Event('change',{bubbles:true}))`)
  await until(async () => (await settings()).acrylicTransparency === 80, '后一次保存完成')
  check('连续调整时，上一次保存结果不会覆盖新的拖动预览')

  await preview(0, true); assert.equal(await background(main), 'rgb(16, 16, 16)')
  await preview(100, true); assert.equal(await background(main), 'rgba(16, 16, 16, 0)')
  assert.equal(await main.evaluate('getComputedStyle(document.querySelector(".app-shell")).opacity'), '1')
  const beforeInvalid = await settings()
  for (const value of [-1, 101, 0.5]) await assert.rejects(main.invoke('save_settings', { settings: { ...beforeInvalid, acrylicTransparency: value } }))
  assert.equal((await settings()).acrylicTransparency, 100)
  check('0% 与 100% 边界正确，文字不透明；非法值不会覆盖配置')

  await theme(1)
  await main.evaluate('document.querySelector(".transparency-reset").click()')
  await until(async () => (await settings()).acrylicTransparency === null, '恢复默认')
  assert.equal(await sliderValue(), 32)
  assert.equal(await main.evaluate('document.documentElement.style.getPropertyValue("--acrylic-opacity")'), '')
  assert.ok(Math.abs(Number((await background(main)).match(/, ([\d.]+)\)$/)[1]) - 173 / 255) < .003)
  await preview(55, true); await screenshot('light-settings.png')
  await theme(0); assert.equal(await sliderValue(), 55); await screenshot('dark-settings.png')
  check('深浅主题可共用自定义值，恢复默认还原主题原来的透明度')

  await theme(2)
  await main.evaluate('document.querySelector(".transparency-reset").click()')
  await until(async () => (await settings()).acrylicTransparency === null, '系统主题默认值')
  for (const [scheme, expected] of [['light', 32], ['dark', 14]]) {
    await main.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }] })
    await until(async () => await sliderValue() === expected, '跟随系统时更新默认值')
  }
  await main.send('Emulation.setEmulatedMedia', { features: [] })
  await theme(0); await preview(55, true)
  check('跟随系统主题切换时，默认透明度与主题同步')

  const session = (await main.invoke('execute_command', { id: 'plugin:test.bbar.ui-probe:main:open', query: '' })).plugin
  await until(async () => (await main.invoke('get_session', { token: session.token })).runtime.state === 'ready', '测试插件就绪')
  await main.invoke('detach_session', { token: session.token })
  const shell = await connection(await until(async () => (await discover()).find(t => t.url.includes('window=plugin')), '独立窗口宿主'))
  await until(() => shell.evaluate('!!document.querySelector(".app-shell")'), '独立窗口加载')
  assert.equal(await background(shell), 'rgba(16, 16, 16, 0.45)')
  await main.invoke('show_super_panel')
  const panel = await connection(await until(async () => (await discover()).find(t => t.url.includes('window=super-panel')), '超级面板'))
  await until(() => panel.evaluate('!!document.querySelector(".app-shell")'), '超级面板加载')
  const menu = await tray()
  await menu.invoke('tray_menu_action', { action: 'settings' })
  await until(() => main.evaluate('!!document.querySelector("#acrylic-transparency")'), '返回设置')
  await preview(40, true)
  for (const [name, page] of [['shell', shell], ['panel', panel], ['menu', menu]]) {
    await until(async () => await background(page) === 'rgba(16, 16, 16, 0.6)', name + ' 同步透明度')
  }
  check('新独立窗口读取已保存值，已有独立窗口、超级面板和托盘菜单同步更新')

  await preview(37)
  await main.evaluate(`Array.from(document.querySelectorAll('.sidebar button')).find(b=>b.textContent.includes('我的插件')).click()`)
  await until(async () => (await settings()).acrylicTransparency === 37, '离开设置时提交预览')
  await stop(); await start(); await openSettings()
  assert.equal(await sliderValue(), 37)
  assert.equal(await background(main), 'rgba(16, 16, 16, 0.63)')
  await main.evaluate(`document.documentElement.dataset.material='solid'`)
  assert.equal(await background(main), 'rgb(23, 23, 23)')
  check('离开页面保留最后值，重启保持设置；纯色回退背景保持不透明')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; process.exitCode = 1; console.error(error)
} finally {
  if (host) await stop().catch(error => {
    report.shutdownError = String(error)
    spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  })
  connections.forEach(page => page.socket.close())
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(root)
}
