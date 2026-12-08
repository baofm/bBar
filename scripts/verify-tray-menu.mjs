import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { reviewBuild } from './lib/test-host.mjs'
import { writeFile, mkdir } from 'node:fs/promises'
import { DatabaseSync } from 'node:sqlite'
import { resolve, join } from 'node:path'
import { connect, targets, until } from './lib/webview-test.mjs'

const buildDirectory = resolve(process.env.BBAR_TEST_BUILD_DIR ?? 'debug-review')
const { build, executable } = await reviewBuild(buildDirectory)
const root = resolve(`artifacts/tray-layout/run-${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: true, launchAtLogin: false, superPanel: { masterEnabled: false } })); db.close()
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = '', main, settings, ball, ballMenu
host.stdout.on('data', bytes => output += bytes); host.stderr.on('data', bytes => output += bytes)
const report = { build, checks: [], startedAt: new Date().toISOString() }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
function native(script, args = []) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve(script), '-ProcessId', String(host.pid), ...args], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout.trim()
}
const windows = () => [JSON.parse(native('scripts/window-test-native.ps1', ['-Action', 'list']))].flat()
const input = (action, args = [], target) => native('scripts/window-input-native.ps1', ['-WindowHandle', String(target), '-Action', action, ...args])
const tray = (action, args = []) => JSON.parse(native('scripts/tray-overflow-native.ps1', ['-Action', action, ...args]))
const visible = () => tray('state').menuVisible
async function open() {
  const state = tray('open')
  assert.ok(state.menuVisible && state.overflowVisible, JSON.stringify(state))
  assert.ok(state.flags & 4, '进入 Win32 菜单循环')
  return state
}
try {
  main = await connect(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('window=')), '主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '主页面就绪')
  await assert.rejects(() => main.invoke('tray_menu_action', { action: 'quit' }))
  check('其他窗口无权执行托盘菜单命令')
  await main.evaluate(`window.__updatePhases=[];window.__TAURI_INTERNALS__.invoke('plugin:event|listen',{event:'app-update-progress',target:{kind:'Any'},handler:window.__TAURI_INTERNALS__.transformCallback(event=>window.__updatePhases.push(event.payload.phase))})`)
  await main.invoke('hide_window')
  const initial = await open()
  const actions = initial.items.filter(item => !item.separator)
  const click = label => tray('click', ['-Index', String(actions.find(item => item.label === label).index)])
  assert.deepEqual(actions.map(item => item.label), [`版本(V${build.version})`, '检查更新', '设置', '显示', '重启', '退出'])
  assert.equal(actions[0].enabled, false)
  assert.ok(actions.slice(1).every(item => item.enabled))
  assert.equal(initial.items.filter(item => item.separator).length, 2)
  assert.ok(actions.every(item => item.height >= 28), '菜单项保留足够的上下间距')
  check('真实系统托盘右键打开原生菜单，版本及五项操作正确', initial)
  const outside = tray('outside')
  assert.ok(outside.menuVisible && outside.overflowVisible, JSON.stringify(outside))
  assert.ok(outside.flags & 4)
  tray('screenshot', ['-OutputPath', join(root, 'menu-native.png')])
  check('鼠标移出系统托盘后，溢出面板和菜单继续显示', outside)
  tray('click', ['-Index', '0']); assert.ok(visible())
  assert.equal((await main.invoke('get_sessions')).length, 0)
  check('顶部版本来自当前应用，点击仅展示且保持菜单打开')
  tray('key', ['-Key', '40'])
  tray('key', ['-Key', '13'])
  settings = await connect(await until(async () => (await discover()).find(t => t.url.includes('bbar-plugin.')), '设置插件页面'))
  const checkingCount = () => main.evaluate('window.__updatePhases.filter(phase=>phase==="checking").length')
  const finishCheck = async () => {
    await main.invoke('cancel_app_update')
    await until(async () => (await main.invoke('get_app_update_state')).progress.phase !== 'checking', '更新检查结束')
  }
  await until(() => settings.evaluate('!!document.querySelector(".updates-page")'), '首次进入应用更新页')
  await until(async () => await checkingCount() === 1, '首次进入自动检查更新')
  assert.equal(visible(), false)
  await finishCheck()
  check('键盘跳过版本展示，首次进入设置的应用更新页并自动检查一次')
  for (const [count, reopen] of [[2, false], [3, true]]) {
    if (reopen) {
      await settings.evaluate(`[...document.querySelectorAll('.sidebar nav button')].find(button=>button.textContent.includes('通用设置')).click()`)
      await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
      await until(() => main.evaluate('!!document.querySelector(".launcher-content")'), '设置驻留后返回搜索')
    }
    await open()
    click('检查更新')
    await until(() => settings.evaluate('!!document.querySelector(".updates-page")'), '重新进入应用更新页')
    await until(async () => await checkingCount() === count, '重新进入自动检查一次')
    await finishCheck()
    assert.equal(await checkingCount(), count)
    check(reopen ? '设置驻留在其他页面时，托盘入口切到更新页并检查一次' : '已停留在应用更新页时，托盘入口仍会重新检查一次')
  }
  await open()
  click('设置')
  await until(() => settings.evaluate('!!document.querySelector(".settings-page")'), '点击设置')
  assert.equal(visible(), false)
  check('点击设置可进入设置页并关闭菜单')
  await open()
  for (const key of [40, 40, 40, 13]) tray('key', ['-Key', String(key)])
  await until(() => !visible(), '键盘选择显示')
  assert.ok(windows().find(w => w.Title === 'bBar' && w.Foreground))
  await open(); tray('escape'); await until(() => !visible(), 'Esc 关闭')
  await open(); input('focus', [], windows().find(w => w.Title === 'bBar').Handle); await until(() => !visible(), '失焦关闭')
  check('键盘选择、Esc 和失焦关闭正常')
  assert.equal((await discover()).filter(t => t.url.includes('window=tray-menu')).length, 0)
  const snapshot = await main.invoke('get_snapshot')
  await main.invoke('save_settings', { settings: { ...snapshot.settings, theme: 'light' } })
  const light = await open()
  assert.deepEqual(light.bounds, initial.bounds)
  tray('outside')
  tray('screenshot', ['-OutputPath', join(root, 'menu-native-light.png')])
  tray('escape')
  check('浅色主题保留相同的文字宽度、行高和分组', light.bounds)
  const current = await main.invoke('get_snapshot')
  await main.invoke('save_settings', { settings: { ...current.settings, floatingBall: true } })
  await main.invoke('hide_window')
  const ballHandle = await until(() => windows().find(w => w.Title === 'bBar 悬浮球' && w.Visible)?.Handle, '悬浮球显示')
  ball = await connect(await until(async () => (await discover()).find(t => new URL(t.url).searchParams.get('window') === 'floating-ball'), '悬浮球页面'))
  await until(() => ball.evaluate('!!(window.__menuTestLogo = document.querySelector(".floating-ball .brand-mark img"))'), '悬浮球图标')
  const openBallMenu = async () => {
    native('scripts/launcher-feature-input.ps1', ['-Action', 'ball-right-click', '-WindowHandle', String(ballHandle)])
    const handle = await until(() => windows().find(w => w.Title === 'bBar 悬浮球菜单' && w.Visible && w.Foreground)?.Handle, '右键显示悬浮球菜单')
    assert.ok(await ball.evaluate('document.querySelector(".floating-ball .brand-mark img") === window.__menuTestLogo'), '右键打开菜单时保留原图标')
    return handle
  }
  const ballMenuHandle = await openBallMenu()
  ballMenu = await connect(await until(async () => (await discover()).find(t => t.url.includes('window=floating-ball-menu')), '悬浮球菜单页面'))
  assert.deepEqual(await ballMenu.evaluate('[...document.querySelectorAll("[role=menuitem]")].map(b=>b.textContent)'), ['设置', '重启', '隐藏'])
  assert.ok(!windows().find(w => w.Title === 'bBar').Visible)
  input('keys', ['-Keys', 'ESC'], ballMenuHandle)
  await until(() => !windows().find(w => w.Handle === ballMenuHandle).Visible, 'Esc 关闭悬浮球菜单')
  await openBallMenu()
  input('click', ['-X', '32', '-Y', '26'], ballMenuHandle)
  await until(() => windows().find(w => w.Title === 'bBar').Visible, '悬浮球菜单设置显示主窗口')
  await until(() => settings.evaluate('!!document.querySelector(".settings-page")'), '悬浮球设置入口')
  await openBallMenu()
  input('click', ['-X', '32', '-Y', '99'], ballMenuHandle)
  await until(() => !windows().find(w => w.Handle === ballHandle).Visible, '菜单隐藏悬浮球')
  assert.equal((await main.invoke('get_snapshot')).settings.floatingBall, false)
  await until(() => settings.evaluate('document.querySelector("[aria-label=悬浮球]")?.getAttribute("aria-checked")==="false"'), '隐藏同步设置开关')
  check('原生右键打开悬浮球三项菜单，Esc、设置和隐藏均生效')
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'; report.error = error.stack; process.exitCode = 1; console.error(error)
} finally {
  main?.socket.close(); settings?.socket.close(); ball?.socket.close(); ballMenu?.socket.close()
  if (host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  await writeFile('artifacts/tray-layout/latest-run.txt', root)
  console.log(`结果：${join(root, 'report.json')}`)
}
