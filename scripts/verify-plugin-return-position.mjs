import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve('artifacts/plugin-return-position/run-' + Date.now()), data = join(root, 'data')
await mkdir(data, { recursive: true })
const pluginRoot = resolve('tests/fixtures/ui-probe')
const manifest = JSON.parse(await readFile(join(pluginRoot, 'bbar.json'), 'utf8'))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), pluginRoot, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F12', hideOnBlur: true, autoPasteSeconds: -1, autoClearSeconds: 0, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()

const report = { build, checks: [] }, connections = []
let host, main, handle, log = ''
const native = (file, args = []) => {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', file), '-ProcessId', String(host.pid), ...args], { windowsHide: true, encoding: 'utf8', timeout: 15000 })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout
}
const input = (action, args = []) => native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', action, ...args])
const geometry = () => JSON.parse(input('geometry'))
const position = ({ x, y }) => ({ x, y })
const windows = () => [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat()
const sessions = () => main.invoke('get_sessions')
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const page = await connect(target); connections.push(page); return page }
const check = (name, detail) => { report.checks.push({ name, ...detail }); console.log('PASS ' + name) }
async function click(selector) {
  const point = await main.evaluate("(()=>{const b=document.querySelector(" + JSON.stringify(selector) + ");if(!b||b.disabled)throw Error('Button unavailable');const r=b.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2}})()")
  input('click', ['-X', String(point.x), '-Y', String(point.y)])
}
async function open() {
  await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'), '搜索页面')
  await main.evaluate("(()=>{const i=document.querySelector('.search-field input');i.value='界面验收';i.dispatchEvent(new Event('input',{bubbles:true}));})()")
  await until(() => main.evaluate('!!document.querySelector(".command-activate")&&!document.querySelector(".command-activate").disabled'), '插件搜索结果')
  await click('.command-activate')
  const current = await until(async () => (await sessions()).find(s => s.session.id === manifest.id && s.lifecycle !== 'background' && s.runtime.state === 'ready'), '插件显示')
  await until(() => main.evaluate('!!document.querySelector(".app-shell.plugin-open")'), '插件工具栏')
  await pause(200)
  return current.session.token
}
async function drag(dx, dy) {
  const before = geometry()
  await main.evaluate('window.__positionEvents=[]')
  input('drag', ['-X', '400', '-Y', '32', '-DeltaX', String(dx), '-DeltaY', String(dy)])
  const moved = geometry()
  assert(Math.abs(moved.x - before.x) > 20 || Math.abs(moved.y - before.y) > 20, '真实拖动必须改变窗口位置')
  assert((await main.evaluate('window.__positionEvents.length')) > 0, '必须实际收到窗口移动事件')
  return moved
}
async function returnsAt(name, moved, action) {
  await main.evaluate('window.__positionEvents=[]')
  await action()
  await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'), '返回搜索页面')
  await pause(250)
  const after = geometry(), events = await main.evaluate('window.__positionEvents')
  report.lastTransition = { name, before: moved, after, events }
  assert.deepEqual(position(after), position(moved), name + ': 退出时保留拖动后的位置')
  assert(events.every(event => event.x === moved.x && event.y === moved.y), name + ': 过渡途中不得先跳位再恢复')
  assert(after.height < moved.height, '返回搜索后窗口应正常缩小')
  assert.equal(await main.evaluate('document.activeElement===document.querySelector(".search-field input")'), true, '返回后恢复搜索输入焦点')
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'), '', '退出插件后应清空搜索内容')
  assert.equal(await main.evaluate('!!document.querySelector(".clear-button,.path-tag,.text-tag")'), false, '退出插件后不应保留搜索上下文')
  assert(windows().find(w => w.Handle === handle).Visible)
  check(name, { before: position(moved), after: position(after), events, search: '' })
}

const pluginPage = async token => connection(await until(async () => (await discover()).find(target => target.url.includes(token.slice(7))), '插件 WebView'))

try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', value => log += value); host.stderr.on('data', value => log += value)
  main = await connection(await until(async () => (await discover()).find(t => t.url === 'http://tauri.localhost/'), '主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'), '初始化')
  native('window-test-native.ps1', ['-Action', 'show-main'])
  handle = windows().find(w => w.Title === 'bBar').Handle
  await main.evaluate("window.__positionEvents=[];window.__TAURI_INTERNALS__.invoke('plugin:event|listen',{event:'tauri://move',target:{kind:'Window',label:'main'},handler:window.__TAURI_INTERNALS__.transformCallback(event=>window.__positionEvents.push(event.payload))})")

  const firstToken = await open()
  const moved = await drag(180, -60)
  input('screenshot', ['-OutputPath', join(root, 'plugin-dragged.png')])
  await returnsAt('胶囊关闭按钮退出插件清空搜索并保留当前位置', moved, () => click('[aria-label="返回搜索"]'))
  input('screenshot', ['-OutputPath', join(root, 'launcher-returned.png')])
  assert.equal((await main.invoke('get_session', { token: firstToken })).lifecycle, 'background')

  const beforeReopen = geometry()
  const reused = await open()
  assert.equal(reused, firstToken, '重新打开应复用后台插件')
  assert.deepEqual(position(geometry()), position(beforeReopen), '重新打开也不应重定位')
  check('重新进入后台插件保持窗口位置')

  const escaped = await drag(-90, 55)
  await returnsAt('Esc 退出插件清空搜索并保留当前位置', escaped, () => {
    input('click', ['-X', '400', '-Y', '32'])
    input('keys', ['-Keys', 'ESC'])
  })

  const titleBackspace = await open()
  const titled = await drag(45, -25)
  await returnsAt('点击标题栏后按 Backspace 退出并清空搜索', titled, async () => {
    await click('.plugin-capsule-name')
    input('keys', ['-Keys', 'BACKSPACE'])
  })
  assert.equal((await sessions()).find(session => session.session.token === titleBackspace).lifecycle, 'background')

  const inputBackspace = await open()
  const inputPage = await pluginPage(inputBackspace)
  await inputPage.evaluate('bbar.configureSubInput({visible:true,placeholder:"退格清空验收"})')
  await until(() => main.evaluate('!!document.querySelector(".search-field input")?.placeholder.includes("退格清空验收")'), '显示插件输入框')
  const inputPosition = geometry()
  await main.evaluate(`(()=>{const field=document.querySelector('.search-field input');field.focus();field.value='需要清空的插件查询';field.dispatchEvent(new Event('input',{bubbles:true}));field.value='';field.dispatchEvent(new Event('input',{bubbles:true}))})()`)
  await until(() => main.evaluate('document.querySelector(".search-field input").value===""'), '清空插件输入框')
  await returnsAt('清空可见插件输入框后按 Backspace 退出并清空搜索', inputPosition, async () => {
    input('keys', ['-Keys', 'BACKSPACE'])
  })
  inputPage.socket.close()
  assert.equal((await sessions()).find(session => session.session.token === inputBackspace).lifecycle, 'background')

  const inputEscape = await open()
  const escapePage = await pluginPage(inputEscape)
  await escapePage.evaluate('bbar.configureSubInput({visible:true,placeholder:"Esc 清空验收"})')
  await until(() => main.evaluate('!!document.querySelector(".search-field input")?.placeholder.includes("Esc 清空验收")'), '显示插件输入框')
  const escapePosition = geometry()
  await returnsAt('显示插件输入框时按 Esc 退出并清空搜索', escapePosition, async () => {
    input('keys', ['-Keys', 'ESC'])
  })
  escapePage.socket.close()
  assert.equal((await sessions()).find(session => session.session.token === inputEscape).lifecycle, 'background')

  const token = await open()
  const focused = await drag(85, -35)
  await main.evaluate('window.__positionEvents=[]')
  await main.invoke('session_action', { token, action: 'focus' })
  assert.deepEqual(position(geometry()), position(focused), '定位已经显示的插件不能重定位')
  assert((await main.evaluate('window.__positionEvents')).every(event => event.x === focused.x && event.y === focused.y))
  check('定位已显示的插件保持当前位置')

  await main.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { terminateOnExit: true } })
  await returnsAt('退出即结束插件时清空搜索并保留当前位置', focused, () => click('[aria-label="返回搜索"]'))
  assert(!(await sessions()).some(s => s.session.token === token), '退出即结束应销毁会话')

  const beforeWake = geometry()
  await main.invoke('hide_window')
  native('window-test-native.ps1', ['-Action', 'show-main'])
  const afterWake = geometry()
  assert.notDeepEqual(position(afterWake), position(beforeWake), '隐藏后重新唤起仍应用默认定位')
  check('从隐藏状态重新唤起仍使用默认位置', { before: position(beforeWake), after: position(afterWake) })
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack
  console.error(error); process.exitCode = 1
} finally {
  connections.forEach(page => page.socket.close())
  host?.kill()
  await writeFile(join(root, 'host.log'), log)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log('报告：' + join(root, 'report.json'))
}
