import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve('artifacts/launcher-features/run-' + Date.now())
const data = join(root, 'data')
await mkdir(data, { recursive: true })
const report = { build, checks: [], startedAt: new Date().toISOString() }
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
const pluginDir = resolve('tests/fixtures/ui-probe')
const manifest = JSON.parse(await readFile(join(pluginDir, 'bbar.json'), 'utf8'))
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), pluginDir, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
let host, main, output = ''
const extra = []
let dropFile
const check = (name, details) => { report.checks.push({ name, details }); console.log('PASS ' + name) }
const native = (file, args = []) => {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', file), '-ProcessId', String(host.pid), ...args], { encoding: 'utf8', windowsHide: true, timeout:20000 })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout
}
const featureInput = (action, text) => native('launcher-feature-input.ps1', ['-Action', action, ...(text ? ['-Text', text] : [])])
const click = selector => main.evaluate('document.querySelector(' + JSON.stringify(selector) + ').click()')
const nav = label => main.evaluate('[...document.querySelectorAll(".sidebar button")].find(button=>button.textContent.includes(' + JSON.stringify(label) + ')).click()')
const snapshot = () => main.invoke('get_snapshot')
const save = async change => { const current = await snapshot(); await main.invoke('save_settings', { settings: { ...current.settings, ...change } }); await pause(130) }
const windows = () => [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat()
const mainWindow = () => windows().find(w => w.Title === 'bBar')
const mainVisible = () => mainWindow()?.Visible
const keys = value => {
  const handle = mainWindow().Handle
  native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'focus'])
  native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'ime-mode', '-OpenStatus', '0', '-Conversion', '0'])
  native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'keys', '-Keys', value])
}
const select = async (id, value, setting) => {
  await main.evaluate('document.querySelector(' + JSON.stringify(id) + ').scrollIntoView({block:"nearest"})')
  await pause(100)
  await click(id)
  const option = `${id}-options [role="option"][data-value="${value}"]`
  await until(() => main.evaluate('!!document.querySelector(' + JSON.stringify(option) + ')'), '设置选项展开')
  await click(option)
  await until(async () => (await snapshot()).settings[setting] === value, setting + ' 即时保存')
  await until(() => main.evaluate('!document.querySelector(' + JSON.stringify(id) + ').disabled'), '设置保存结束')
}
async function home() {
  native('window-test-native.ps1', ['-Action', 'show-main', '-FunctionKey', '10'])
  if (await main.evaluate('!!document.querySelector(".back-button")')) await click('.back-button')
  await until(() => main.evaluate('!!document.querySelector(".launcher-content")'), '主搜索')
  await pause(200)
}
async function search(value) {
  await main.evaluate('{const input=document.querySelector(".search-field input");input.focus();input.value=' + JSON.stringify(value) + ';input.dispatchEvent(new Event("input",{bubbles:true}));}')
  await until(() => main.evaluate('document.querySelector("#command-results")?.getAttribute("aria-busy")==="false"'), '搜索完成')
}
async function shot(name) {
  await pause(250)
  const capture = await main.send('Page.captureScreenshot', { format: 'png' })
  await writeFile(join(root, name + '.png'), Buffer.from(capture.data, 'base64'))
}
async function finishScreen(rectangle) {
  const target = await until(async () => (await targets([data, join(process.env.LOCALAPPDATA, build.identifier)])).find(t => t.url.includes('window=screen')), '屏幕选择窗口')
  const selector = await connect(target); extra.push(selector)
  await until(() => selector.evaluate('!!window.__TAURI_INTERNALS__ && !!document.querySelector(".screen-overlay")'), '框选页面初始化')
  const request = new URL(target.url).searchParams.get('request')
  await selector.evaluate('window.__TAURI_INTERNALS__.invoke("finish_screen_selection",' + JSON.stringify({ id: request, rectangle }) + ');true')
}
async function screen(mode, rectangle) {
  await main.evaluate('window.__captureResult=null;window.__TAURI_INTERNALS__.invoke("execute_command",{id:' + JSON.stringify('builtin:' + mode) + ',query:""}).then(result=>window.__captureResult=result).catch(error=>window.__captureResult={error:String(error)});true')
  await finishScreen(rectangle)
  const result = await until(() => main.evaluate('window.__captureResult'), '截图完成')
  assert.ok(!result.error, result.error)
  return result
}
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, BBAR_TRACE_WAKE: '1', WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => output += bytes); host.stderr.on('data', bytes => output += bytes)
  const target = await until(async () => (await targets([data, join(process.env.LOCALAPPDATA, build.identifier)])).find(t => t.type === 'page' && !t.url.includes('window=') && !t.url.includes('bbar-plugin.')), '隔离宿主', 30000)
  main = await connect(target)
  await until(() => main.evaluate('!!document.querySelector(".command-tile")'), '首页初始化')
  assert.equal(toNamespacedPath((await snapshot()).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.evaluate('window.__uiErrors=[];addEventListener("error",e=>window.__uiErrors.push(e.message));addEventListener("unhandledrejection",e=>window.__uiErrors.push(String(e.reason)))')
  assert.equal((await snapshot()).settings.showRecent, true)
  assert.equal((await snapshot()).settings.autoPasteSeconds, 0)
  const all = await main.invoke('get_host_catalog')
  for (const id of ['screenshot', 'screenshot-pin', 'color', 'lock', 'desktop', 'shutdown', 'restart', 'updates']) assert.ok(all.some(c => c.command.id === 'builtin:' + id))
  assert.ok(all.some(c => c.pluginId && c.trigger.type !== 'command'))
  check('旧配置兼容、宿主与插件功能统一目录', { count: all.length })

  const file = join(root, '中文 file.txt'), folder = join(root, '目录.v1')
  await writeFile(file, 'fixture'); await mkdir(folder)
  await main.invoke('add_custom_launches', { paths: [file, folder] })
  await main.invoke('add_custom_launches', { paths: [file] })
  let current = await snapshot()
  assert.equal(current.settings.customLaunches.length, 2)
  assert.equal(current.settings.customLaunches.find(e => e.path === folder)?.name, '目录.v1')
  const entry = current.settings.customLaunches.find(e => e.path === file)
  assert.ok(entry)
  await assert.rejects(main.invoke('add_custom_launches', { paths: [join(root, 'missing')] }))
  await main.invoke('edit_custom_launch', { id: entry.id, name: '验收文档' })
  const preference = { enabled: true, aliases: ['p1fixture'], shortcut: null, panel: false, order: 0, inputMode: 'none' }
  await main.invoke('save_command_preferences', { id: entry.id, preference })
  assert.equal((await main.invoke('search_commands', { query: 'p1fixture' }))[0].id, entry.id)
  await save({ localLaunchEnabled: false })
  assert.ok(!(await snapshot()).commands.some(c => c.id === entry.id))
  await assert.rejects(main.invoke('execute_command', { id: entry.id, query: '' }))
  await save({ localLaunchEnabled: true })
  await main.invoke('save_command_preferences', { id: entry.id, preference: { ...preference, enabled: false } })
  assert.equal((await main.invoke('search_commands', { query: 'p1fixture' })).length, 0)
  await main.invoke('save_command_preferences', { id: entry.id, preference })
  check('自定义文件/文件夹持久化、去重、重命名、别名与启停')

  await main.invoke('save_command_preferences', { id: 'builtin:settings', preference: { ...preference, shortcut: 'Ctrl+Alt+Shift+F9' } })
  await assert.rejects(save({ detachShortcut: 'Ctrl+Alt+Shift+F9' }))
  await assert.rejects(main.invoke('save_command_preferences', { id: entry.id, preference: { ...preference, shortcut: 'Control+Alt+Shift+F9' } }))
  await assert.rejects(main.invoke('save_command_preferences', { id: entry.id, preference: { ...preference, shortcut: 'Ctrl+Alt+Shift+F10' } }))
  await main.invoke('hide_window'); featureInput('command-key')
  await until(() => main.evaluate('!!document.querySelector(".settings-page")'), '原生全局快捷键打开设置')
  check('全局快捷键真实唤起与冲突检测')

  await nav('本地应用'); await until(() => main.evaluate('document.querySelectorAll(".custom-launch-row").length===2'), '启动项页面'); await shot('custom-launch')
  await nav('所有功能'); await until(() => main.evaluate('document.querySelectorAll(".catalog-row").length>5'), '所有功能页面'); await shot('all-functions')
  await nav('快捷方式'); await until(() => main.evaluate('!!document.querySelector(".catalog-row kbd")'), '统一快捷键页面'); await shot('shortcuts')
  dropFile=join(root,'drop.txt');await writeFile(dropFile,'native drop fixture')
  const dragTo=(handle,x,y)=>native('window-file-drop.ps1',['-FilePath',dropFile,'-WindowHandle',String(handle),'-X',String(x),'-Y',String(y)])
  await nav('本地应用')
  dragTo(mainWindow().Handle,330,240)
  await until(async()=>(await snapshot()).settings.customLaunches.some(entry=>entry.path.endsWith('drop.txt')),'原生文件拖入添加启动项')
  check('Windows OLE原生拖入文件添加启动项')
  await nav('通用设置')
  await until(() => main.evaluate('!!document.querySelector("#search-mode")'), '搜索偏好')
  await select('#search-mode', 'list', 'searchMode')
  await click('.back-button'); await search('s')
  assert.equal(await main.evaluate('!!document.querySelector(".launcher-list")'), true)
  const list = await main.evaluate('(()=>{const rows=[...document.querySelectorAll(".command-tile")].slice(0,3).map(e=>{const r=e.getBoundingClientRect();return {x:r.x,y:r.y,w:r.width,h:r.height}});return {rows,scroll:document.querySelector(".launcher-body").scrollWidth,client:document.querySelector(".launcher-body").clientWidth}})()')
  assert.ok(list.rows.length > 1 && list.rows[1].y > list.rows[0].y && list.rows[1].x === list.rows[0].x)
  assert.equal(list.scroll, list.client); await shot('list-mode')
  await click('.brand-button')
  await until(() => main.evaluate('!!document.querySelector(".settings-page")'), '设置重入')
  await main.evaluate('document.querySelector("[aria-label=\'显示最近使用\']").click()')
  await until(async () => (await snapshot()).settings.showRecent === false, '隐藏最近使用')
  await click('.back-button'); await search('')
  assert.equal(await main.evaluate('!!document.querySelector("#section-recent")'), false)
  check('列表模式、最近使用开关、布局无横向溢出', list)

  await click('.brand-button')
  await until(() => main.evaluate('!!document.querySelector("#auto-clear")'), '搜索偏好页面')
  await select('#search-mode', 'aggregate', 'searchMode')
  await select('#auto-paste', -1, 'autoPasteSeconds')
  await select('#auto-clear', 30, 'autoClearSeconds')
  await click('[aria-label="空格键执行打开"]')
  await until(async () => (await snapshot()).settings.spaceToOpen, '空格执行开关')
  await main.evaluate('document.querySelector("#detach-shortcut").focus()'); keys('CTRL+ALT+SHIFT+F8')
  await until(async () => (await snapshot()).settings.detachShortcut === 'Ctrl+Alt+Shift+F8', '自定义分离快捷键')
  await main.invoke('save_command_preferences', { id: 'builtin:settings', preference: { ...preference, aliases: ['p1settings'], shortcut: 'Ctrl+Alt+Shift+F9' } })
  await click('.back-button'); await search('p1settings')
  assert.equal(await main.evaluate('!!document.querySelector(".launcher-list")'), false)
  // Send this chord to WebView directly: Windows IMEs may reserve native Shift+Space.
  await main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: ' ', code: 'Space', windowsVirtualKeyCode: 32, modifiers: 8, text: ' ' })
  await main.send('Input.dispatchKeyEvent', { type: 'keyUp', key: ' ', code: 'Space', windowsVirtualKeyCode: 32, modifiers: 8 })
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'), 'p1settings ')
  await search('p1settings'); keys('SPACE')
  await until(() => main.evaluate('!!document.querySelector(".settings-page")'), '空格打开选中结果')
  await click('.back-button')
  await search('界面验收')
  await until(() => main.evaluate('document.querySelector(".command-tile")?.textContent.includes("界面")'), '测试搜索结果')
  await click('.command-activate')
  await until(() => main.evaluate('!!document.querySelector(".plugin-viewport")'), '测试插件打开')
  await until(() => main.evaluate('document.querySelector("[aria-label=\'分离为独立窗口\']")?.disabled===false'), '测试插件准备就绪')
  const pluginTarget = await until(async () => (await targets([data, join(process.env.LOCALAPPDATA, build.identifier)])).find(t => t.url.includes('bbar-plugin.')), '测试 WebView')
  const plugin = await connect(pluginTarget); extra.push(plugin)
  await plugin.evaluate('window.__keyTrace=[];window.addEventListener("keydown",e=>window.__keyTrace.push({key:e.key,code:e.code,ctrl:e.ctrlKey,shift:e.shiftKey}));document.querySelector("textarea")?.focus()')
  await main.evaluate('window.__keyTrace=[];window.addEventListener("keydown",e=>window.__keyTrace.push({key:e.key,code:e.code,ctrl:e.ctrlKey,shift:e.shiftKey}))')
  keys('CTRL+ALT+SHIFT+F8')
  report.detachKeys = { plugin: await plugin.evaluate('({keys:window.__keyTrace,shortcut:window.__BBAR_DETACH_SHORTCUT__,type:window.__BBAR_WINDOW_TYPE__})'), host: await main.evaluate('window.__keyTrace') }
  await until(() => windows().some(w => w.Visible && w.Title.includes('界面')), '自定义快捷键分离测试页面')
  await home()
  check('聚合模式回切、空格执行与Shift空格、自定义插件分离快捷键')
  // Complete the plugin scenario before the independent desktop wake checks.
  const uiSession=(await main.invoke('get_sessions')).find(s=>s.session.id==='test.bbar.ui-probe')
  if(uiSession) await main.invoke('session_action',{token:uiSession.session.token,action:'close'})
  report.manualChecks=['独立插件窗口保持前台时双击 Ctrl：本机原生自动化输入未送达，待物理键盘确认']

  await save({ autoPasteSeconds: -1 })
  featureInput('clipboard', 'clipboard-disabled-fixture')
  assert.equal(await main.invoke('capture_launcher_clipboard'), null)
  await save({ autoPasteSeconds: 5 })
  featureInput('clipboard', 'clipboard-recent-fixture'); await pause(100)
  assert.equal((await main.invoke('capture_launcher_clipboard')).text, 'clipboard-recent-fixture')
  assert.equal(await main.invoke('capture_launcher_clipboard'), null)
  featureInput('clipboard', 'clipboard-expired-fixture'); await pause(5300)
  assert.equal(await main.invoke('capture_launcher_clipboard'), null)
  check('自动粘贴关闭、5秒时效和重复内容去重')

  await home()
  assert.equal((await screen('screenshot', [10, 10, 80, 60])).kind, 'input')
  await until(() => main.evaluate('!!document.querySelector(".image-input-thumbnail img")'), '截图回填图片'); await shot('screenshot-input')
  assert.equal((await screen('screenshot-pin', [10, 10, 80, 60])).kind, 'input')
  assert.ok([JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat().some(w => w.Title.includes('图片') && w.Visible))
  assert.equal((await screen('color', [12, 12, 0, 0])).kind, 'copied')
  assert.ok(!windows().some(w => w.Title === 'bBar' && w.Visible), '取色完成后搜索面板保持隐藏')
  assert.equal((await screen('screenshot', null)).kind, 'cancelled')
  check('真实屏幕截图、图片回填、悬浮、取色与取消')

  await home()
  for (const [id, title] of [['shutdown', '确认关闭电脑'], ['restart', '确认重启电脑']]) {
    await main.evaluate('window.__systemResult=null;window.__TAURI_INTERNALS__.invoke("execute_command",{id:' + JSON.stringify('builtin:' + id) + ',query:""}).then(value=>window.__systemResult=value);true')
    const dialog = await until(() => windows().find(w => w.Title === title && w.Visible), '系统动作确认框')
    native('window-input-native.ps1', ['-WindowHandle', String(dialog.Handle), '-Action', 'focus'])
    native('window-input-native.ps1', ['-WindowHandle', String(dialog.Handle), '-Action', 'keys', '-Keys', 'ESC'])
    assert.equal((await until(() => main.evaluate('window.__systemResult'), '取消系统动作')).kind, 'cancelled')
  }
  check('关机和重启电脑确认框可取消，未执行系统动作')

  await save({ doubleCtrl: true, autoPasteSeconds: -1, floatingBall: true })
  const ballTarget = await until(async () => (await targets([data, join(process.env.LOCALAPPDATA, build.identifier)])).find(t => new URL(t.url).searchParams.get('window') === 'floating-ball'), '悬浮球窗口')
  const ball = await connect(ballTarget); extra.push(ball)
  await until(() => ball.evaluate('!!document.querySelector("button")'), '悬浮球页面')
  await main.invoke('hide_window'); report.beforeDoubleCtrlWindows = windows(); report.doubleCtrlInput = featureInput('double-ctrl')
  await until(() => mainVisible(), '双击Ctrl唤起')
  featureInput('double-ctrl')
  await until(() => !mainVisible(), '再次双击Ctrl隐藏')
  featureInput('double-ctrl')
  await until(() => mainVisible(), '双击Ctrl再次唤起')
  await main.invoke('hide_window'); await save({ doubleCtrl: false }); featureInput('double-ctrl')
  await pause(200); assert.equal(mainVisible(), false)
  const ballHandle = windows().find(w => w.Title === 'bBar 悬浮球').Handle
  native('launcher-feature-input.ps1', ['-Action', 'ball-click', '-WindowHandle', String(ballHandle)])
  await until(() => mainVisible(), '悬浮球点击唤起')
  const geometry = () => JSON.parse(native('window-input-native.ps1', ['-Action', 'geometry', '-WindowHandle', String(ballHandle)]))
  const before = geometry()
  native('launcher-feature-input.ps1', ['-Action', 'ball-drag', '-WindowHandle', String(ballHandle)])
  const after = geometry()
  assert.ok(Math.abs(after.x-before.x)>30 && Math.abs(after.y-before.y)>15, '悬浮球应随原生拖动移动')
  await save({ floatingBall: false }); await save({ floatingBall: true })
  const restored = geometry()
  assert.equal(restored.x, after.x); assert.equal(restored.y, after.y)
  await main.invoke('hide_window')
  dragTo(ballHandle, 28, 28)
  await until(() => main.evaluate('document.querySelector(".attachment-tag")?.textContent.includes("drop.txt")'), '拖文件到悬浮球唤起并匹配')
  check('Windows OLE原生拖入悬浮球唤起并匹配')
  native('launcher-feature-input.ps1', ['-Action', 'ball-hold', '-WindowHandle', String(ballHandle)])
  const selectorWindow = await until(() => windows().find(w => w.Title === 'bBar 屏幕选择' && w.Foreground), '长按进入屏幕框选')
  native('window-input-native.ps1', ['-Action', 'drag', '-WindowHandle', String(selectorWindow.Handle), '-X', '100', '-Y', '100', '-DeltaX', '90', '-DeltaY', '70'])
  await until(() => main.evaluate('document.querySelector(".image-input-thumbnail")?.title === "90 × 70"'), '鼠标框选截图回填')
  await assert.rejects(ball.invoke('get_host_catalog')); await assert.rejects(ball.invoke('get_app_update_state'))
  await save({ floatingBall: false })
  assert.ok(![JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat().some(w => w.Title === 'bBar 悬浮球' && w.Visible))
  check('双击Ctrl与悬浮球开关、原生点击/拖动/长按截图、位置恢复、独立窗口权限')

  await home(); await click('.brand-button'); await nav('应用更新')
  await until(() => main.evaluate('document.querySelector("h1")?.textContent==="应用更新"'), '更新页面')
  const update = await main.invoke('get_app_update_state')
  assert.equal(update.hasToken, false); assert.equal(update.includePrerelease, build.version.includes('-'))
  await assert.rejects(main.invoke('download_app_update'), /请先检查更新/); await shot('updates')
  const result = await main.invoke('check_app_update')
  assert.ok(['current', 'available', 'error'].includes(result.progress.phase))
  check('应用更新页面、默认更新渠道、未检查禁止下载安装和真实GitHub检查', { phase: result.progress.phase, message: result.progress.error })
  await home(); await search('auto-clear-fixture')
  await main.invoke('hide_window'); await pause(31000); await home()
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'), '')
  check('收起30秒后自动清空旧搜索')
  assert.deepEqual(await main.evaluate('window.__uiErrors'), [])
  check('页面无脚本错误')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) {
    report.failureUi = await main.evaluate('({text:document.body.innerText,active:document.activeElement?.outerHTML,errors:window.__uiErrors})').catch(() => null)
    report.failureSessions = await main.invoke('get_sessions').catch(() => null)
    report.failureWindows = windows()
    await shot('failure').catch(() => {})
  }
} finally {
  for (const page of extra) page.socket.close()
  main?.socket.close()
  if (host && host.exitCode === null) { host.kill(); await new Promise(resolve => host.once('exit', resolve)) }
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  await writeFile(join(root, 'host.log'), output)
  console.log('报告：' + join(root, 'report.json'))
}
