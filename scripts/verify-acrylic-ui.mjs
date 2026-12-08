import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const systemPreference = spawnSync('powershell.exe', ['-NoProfile', '-Command', "(Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize' -Name AppsUseLightTheme).AppsUseLightTheme"], { windowsHide: true, encoding: 'utf8' })
assert.equal(systemPreference.status, 0, systemPreference.stderr)
const systemTheme = systemPreference.stdout.trim() === '0' ? 'dark' : 'light'
const root = resolve(`artifacts/acrylic-ui/review-${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const report = { build, root, checks: [], startedAt: new Date().toISOString() }
const connections = []
let host, main, backdrop, reservation, handle, output = '', functionKey = 10
const check = (name, detail) => { report.checks.push({ name, detail }); console.log('PASS ' + name) }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const value = await connect(target); connections.push(value); return value }
const native = (action, args = []) => spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', action, '-FunctionKey', String(functionKey), ...args], { windowsHide: true, encoding: 'utf8' })
const windows = () => { const result = native('list'); assert.equal(result.status, 0, result.stderr); return [JSON.parse(result.stdout)].flat() }
function material(action, name, target = handle) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-material-probe.ps1'), '-ProcessId', String(host.pid), '-WindowHandle', String(target), '-Action', action, '-OutputDirectory', join(root, name)], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  return action === 'capture' ? JSON.parse(result.stdout) : undefined
}
async function focus(target = handle) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-input-native.ps1'), '-ProcessId', String(host.pid), '-WindowHandle', String(target), '-Action', 'focus'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  await pause(250)
}
const styles = `(()=>{const root=document.documentElement,shell=document.querySelector('.app-shell');return {material:root.dataset.material,theme:root.dataset.theme,root:getComputedStyle(root).backgroundColor,shell:getComputedStyle(shell).backgroundColor,topbar:document.querySelector('.topbar').getBoundingClientRect().height,bodyWidth:document.body.clientWidth,scrollWidth:document.body.scrollWidth}})()`
async function theme(value) {
  await focus()
  await until(() => main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'), '设置入口可用')
  await main.evaluate(`document.querySelector('[aria-label="打开 bBar 设置"]').click()`)
  await until(() => main.evaluate('!!document.querySelector(".theme-options")'), '设置页')
  await main.evaluate(`Array.from(document.querySelectorAll('.theme-choice')).find(button=>button.textContent.includes(${JSON.stringify(value === 'dark' ? '深色' : value === 'light' ? '浅色' : '跟随系统')})).click()`)
  await until(() => main.evaluate('document.querySelector(".settings-page").getAttribute("aria-busy")==="false"'), '主题自动保存完成')
  assert.equal((await main.invoke('get_snapshot')).settings.theme, value)
  const resolved = value === 'system' ? systemTheme : value
  await until(() => main.evaluate(`document.documentElement.dataset.theme===${JSON.stringify(resolved)}`), '界面主题同步')
  await main.evaluate('document.querySelector(".toast-message button")?.click()')
  return resolved
}
async function search(value) {
  await main.evaluate(`{const input=document.querySelector('.search-field input');input.focus();input.value=${JSON.stringify(value)};input.dispatchEvent(new Event('input',{bubbles:true}));}`)
  await until(() => main.evaluate(`document.querySelector('#command-results')?.getAttribute('aria-busy')==='false'`), '搜索完成')
  await pause(150)
}
async function screenshot(name, target = handle) {
  await focus(target)
  const result = material('capture', name, target)
  assert.equal(result.backdrop, 3)
  assert.equal(result.corner, 2)
  return result
}
try {
  const db = new DatabaseSync(join(data, 'bbar.db'))
  db.exec("CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
  db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false })); db.close()
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => { output += bytes }); host.stderr.on('data', bytes => { output += bytes })
  main = await connection(await until(async () => (await discover()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')), '隔离宿主'))
  await until(() => main.evaluate('!!document.querySelector(".command-tile")'), '启动器首屏')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold', { enabled: true })
  handle = windows().find(window => window.Title === 'bBar').Handle
  const initial = await main.evaluate(styles)
  assert.equal(initial.material, 'acrylic'); assert.equal(initial.root, 'rgba(0, 0, 0, 0)'); assert.equal(initial.topbar, 64)
  assert.equal((await screenshot('dark-home')).dark, 1)
  check('原生亚克力类型 3、系统圆角、透明网页及深色材质', initial)

  backdrop = spawn('powershell.exe', ['-STA', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-material-probe.ps1'), '-ProcessId', String(host.pid), '-WindowHandle', String(handle), '-Action', 'backdrop', '-OutputDirectory', join(root, 'backdrop')], { windowsHide: true, stdio: 'ignore' })
  await until(async () => { try { return await readFile(join(root, 'backdrop/ready'), 'utf8') } catch (error) { if (error.code === 'ENOENT') return false; throw error } }, '对照背景窗口')
  await screenshot('backdrop-red-blue')
  await writeFile(join(root, 'backdrop/swap'), 'swap')
  await pause(300)
  await screenshot('backdrop-blue-red')
  await writeFile(join(root, 'backdrop/stop'), 'stop')
  await new Promise(resolve => backdrop.once('exit', resolve)); backdrop = undefined
  check('同一宿主窗口后方切换红蓝条纹，保存实际桌面透色及模糊对照截图')

  const widths = []
  for (const query of ['', 's', 'vs', 'she', 'sh', '']) {
    await search(query)
    const geometry = await main.evaluate(`(()=>{const tile=document.querySelector('.command-tile'),grid=document.querySelector('.command-grid');return {query:document.querySelector('.search-field input').value,width:tile?.getBoundingClientRect().width,grid:grid?.getBoundingClientRect().x,transition:tile?getComputedStyle(tile).transitionProperty:'',selected:document.querySelector('.command-tile.selected .command-activate')?.id,scroll:document.querySelector('.launcher-body')?.scrollWidth,client:document.querySelector('.launcher-body')?.clientWidth}})()`)
    if (geometry.width) { assert.equal(geometry.width, widths[0]?.width ?? geometry.width); assert.equal(geometry.grid, widths[0]?.grid ?? geometry.grid); if(query)assert.equal(geometry.selected, 'command-0') }
    assert.equal(geometry.scroll, geometry.client)
    widths.push(geometry)
  }
  await search('vs'); await screenshot('search-vs')
  await search('')
  check('最近使用与搜索条目同宽，输入退格后首项选中且无横向溢出', widths)
  await main.evaluate(`document.querySelector('.command-activate').dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,clientX:70,clientY:130}))`)
  await until(() => main.evaluate('!!document.querySelector(".command-context-menu")'), '右键菜单')
  await screenshot('context-menu')
  await main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', windowsVirtualKeyCode: 27 })

  assert.equal(await theme('light'), 'light')
  assert.equal((await screenshot('light-settings')).dark, 0)
  const settingsGeometry = await main.evaluate(`(()=>{const cards=document.querySelectorAll('.settings-card');return {lastCardBottom:cards[cards.length-1].getBoundingClientRect().bottom,viewportHeight:innerHeight,saveBar:!!document.querySelector('.settings-save')}})()`)
  assert.ok(settingsGeometry.viewportHeight >= settingsGeometry.lastCardBottom, '设置卡片完整可见')
  assert.equal(settingsGeometry.saveBar, false, '无需保存设置栏')
  await main.evaluate(`document.querySelector('[aria-label="返回搜索"]').click()`)
  await screenshot('light-home')
  assert.equal(await theme('dark'), 'dark')
  assert.equal((await screenshot('dark-settings')).dark, 1)
  let reserved = ''
  reservation = spawn('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/reserve-test-shortcut.ps1')], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] })
  reservation.stdout.on('data', bytes => { reserved += bytes }); reservation.stderr.on('data', bytes => { reserved += bytes })
  await until(() => { if (reservation.exitCode !== null) throw new Error(reserved); return reserved.includes('READY') }, '占用冲突测试快捷键')
  await main.evaluate(`(async()=>{
    const input=document.querySelector('#shortcut');input.focus();input.dispatchEvent(new KeyboardEvent('keydown',{key:'F9',code:'F9',ctrlKey:true,altKey:true,shiftKey:true,bubbles:true,cancelable:true}));
    const choices=document.querySelectorAll('.theme-choice'),toggle=document.querySelector('[aria-label="点击其他窗口时隐藏"]');
    choices[1].click();toggle.click();await Promise.resolve();choices[0].click();toggle.click();await Promise.resolve();choices[1].click();toggle.click();
  })()`)
  await until(() => main.evaluate('document.querySelector(".settings-page").getAttribute("aria-busy")==="false"'), '连续修改与失败回退')
  const settings = (await main.invoke('get_snapshot')).settings
  assert.equal(settings.theme, 'light'); assert.equal(settings.hideOnBlur, true); assert.equal(settings.shortcut, 'Ctrl+Alt+Shift+F10')
  assert.equal(await main.evaluate('document.querySelector("#shortcut").value'), settings.shortcut)
  assert.ok(await main.evaluate('document.querySelector(".toast-message.error")?.textContent.includes("无法注册快捷键")'))
  reservation.stdin.end('\n')
  await new Promise(resolve => reservation.once('exit', resolve)); reservation = undefined
  await main.evaluate(`{const input=document.querySelector('#shortcut');input.focus();input.dispatchEvent(new KeyboardEvent('keydown',{key:'F11',code:'F11',ctrlKey:true,altKey:true,shiftKey:true,bubbles:true,cancelable:true}));}`)
  await until(async () => (await main.invoke('get_snapshot')).settings.shortcut === 'Ctrl+Alt+Shift+F11', '录制后立即注册快捷键')
  functionKey = 11
  await main.invoke('hide_window')
  assert.equal(native('show-main').status, 0, '新快捷键立即唤起窗口')
  await focus()
  await main.evaluate(`{const input=document.querySelector('#shortcut');input.focus();input.dispatchEvent(new KeyboardEvent('keydown',{key:'F10',code:'F10',ctrlKey:true,altKey:true,shiftKey:true,bubbles:true,cancelable:true}));document.querySelector('[aria-label="点击其他窗口时隐藏"]').click();}`)
  await until(() => main.evaluate('document.querySelector(".settings-page").getAttribute("aria-busy")==="false"'), '恢复测试快捷键及隐藏行为')
  functionKey = 10
  assert.equal((await main.invoke('get_snapshot')).settings.shortcut, 'Ctrl+Alt+Shift+F10')
  assert.equal((await main.invoke('get_snapshot')).settings.hideOnBlur, false)
  await theme('dark')
  const stored = new DatabaseSync(join(data, 'bbar.db'), { readOnly: true })
  assert.deepEqual(JSON.parse(stored.prepare('SELECT value FROM settings WHERE id=1').get().value), (await main.invoke('get_snapshot')).settings); stored.close()
  check('设置修改立即生效并持久保存，连续操作不丢失，冲突快捷键恢复原值且新快捷键可立即唤起')
  await main.evaluate(`Array.from(document.querySelectorAll('.sidebar button')).find(button=>button.textContent.includes('我的插件')).click()`)
  await screenshot('plugin-manager')
  check('深浅设置卡片、导航及右键菜单，原生材质与页面主题一致', settingsGeometry)

  await main.evaluate(`document.querySelector('[aria-label="返回搜索"]').click()`)
  const packagePath = join(root, 'ui-probe.bbar')
  const pack = spawnSync('python', ['-c', 'import sys,pathlib,zipfile; root=pathlib.Path(sys.argv[1]); z=zipfile.ZipFile(sys.argv[2],"w",zipfile.ZIP_DEFLATED); [(z.write(p,p.relative_to(root).as_posix())) for p in root.rglob("*") if p.is_file()];z.close()', resolve('tests/fixtures/ui-probe'), packagePath], { windowsHide: true, encoding: 'utf8' })
  assert.equal(pack.status, 0, pack.stderr)
  const choosing = main.invoke('choose_plugin', { kind: 'package' }); void choosing.catch(() => {})
  await until(() => { const result = native('select-file', ['-DialogTitle', '安装 bBar 插件', '-FilePath', packagePath]); if (result.status === 2) return false; assert.equal(result.status, 0, result.stderr); return true }, '插件文件选择器')
  const preview = await choosing
  await main.invoke('install_plugin', { token: preview.token, approvedPermissions: preview.plugin.permissions })
  const session = (await main.invoke('execute_command', { id: 'plugin:test.bbar.ui-probe:main:open', query: '' })).plugin
  await until(async () => (await main.invoke('get_session', { token: session.token })).runtime.state === 'ready', '测试插件')
  const page = await connection(await until(async () => (await discover()).find(target => target.url.includes(session.token.slice(7))), '测试 WebView'))
  await page.evaluate('document.getElementById("example").click()')
  const draft = await page.evaluate('document.getElementById("input").value')
  await main.invoke('detach_session', { token: session.token })
  const detached = await until(() => windows().find(window => window.Title === '界面测试 · 界面验收'), '测试独立窗口')
  const shell = await connection(await until(async () => (await discover()).find(target => target.url.includes('window=plugin')), '宿主操作区'))
  await until(() => shell.evaluate('document.documentElement.dataset.material==="acrylic"'), '独立窗口透明材质')
  assert.equal(await page.evaluate('document.getElementById("input").value'), draft)
  assert.equal((await screenshot('detached-ui-dark', detached.Handle)).dark, 1)
  assert.equal(native('show-main').status, 0)
  await theme('light')
  await until(() => shell.evaluate('document.documentElement.dataset.theme==="light"'), '独立窗口主题同步')
  assert.equal((await screenshot('detached-ui-light', detached.Handle)).dark, 0)
  assert.equal(await page.evaluate('document.getElementById("input").value'), draft)
  await main.invoke('session_action', { token: session.token, action: 'close' })
  check('插件分离保留草稿，独立窗口操作区亚克力与深浅主题同步')

  assert.equal(native('show-main').status, 0)
  const resolved = await theme('system')
  assert.equal((await screenshot('system-settings')).dark, resolved === 'dark' ? 1 : 0)
  material('solid', 'fallback')
  await main.send('Page.reload')
  await until(() => main.evaluate('!!document.querySelector(".command-tile")&&document.documentElement.dataset.material==="solid"'), '不支持材质时的实色回退')
  assert.notEqual((await main.evaluate(styles)).root, 'rgba(0, 0, 0, 0)')
  await focus(); assert.equal(material('capture', 'fallback').backdrop, 1)
  material('acrylic', 'restored')
  await main.send('Page.reload')
  await until(() => main.evaluate('!!document.querySelector(".command-tile")&&document.documentElement.dataset.material==="acrylic"'), '恢复材质')
  check('跟随系统主题及模拟材质不可用时的实色回退')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) try { report.pageText = await main.evaluate('document.body.innerText'); report.styles = await main.evaluate(styles); if (handle) material('capture', 'failure') } catch (captureError) { report.captureError = captureError.message }
} finally {
  if (reservation?.exitCode === null) { reservation.stdin.end('\n'); await new Promise(resolve => reservation.once('exit', resolve)) }
  if (backdrop?.exitCode === null) { await writeFile(join(root, 'backdrop/stop'), 'stop'); await Promise.race([new Promise(resolve => backdrop.once('exit', resolve)), pause(1000)]) }
  for (const item of connections) item.socket.close()
  if (host?.pid && host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  await writeFile('artifacts/acrylic-ui/latest-review.txt', root + '\n')
  console.log('报告：' + join(root, 'report.json'))
}
