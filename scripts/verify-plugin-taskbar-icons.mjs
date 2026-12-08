import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdir, readFile, writeFile, cp } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { createHash } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
const hash = bytes => createHash('sha256').update(bytes).digest('hex')
assert.equal(hash(await readFile(executable)), build.sha256)
const root = resolve(`artifacts/taskbar-icons/ui-${Date.now()}`), data = join(root, 'data')
const env = { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }
await mkdir(data, { recursive: true })
const report = { build, root, checks: [], startedAt: new Date().toISOString() }
const check = name => { report.checks.push(name); console.log('PASS ' + name) }
const connections = []
let host, main, output = ''
const discovery = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const value = await connect(target); connections.push(value); return value }
const native = (action, args = []) => spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', action, '-FunctionKey', '10', ...args], { windowsHide: true, encoding: 'utf8' })
const showMain = () => {
  const result = spawnSync(executable, [], { windowsHide: true, env, encoding: 'utf8', timeout: 10000 })
  assert.equal(result.status, 0, result.error?.message || result.stderr)
}
async function pack(source, name) {
  const path = join(root, name + '.bbar')
  const result = spawnSync('python', ['-c', 'import sys,pathlib,zipfile; root=pathlib.Path(sys.argv[1]); z=zipfile.ZipFile(sys.argv[2],"w",zipfile.ZIP_DEFLATED); [(z.write(p,p.relative_to(root).as_posix())) for p in root.rglob("*") if p.is_file()]; z.close()', resolve(source), path], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  return path
}
async function install(path) {
  showMain()
  const choosing = main.invoke('choose_plugin', { kind: 'package' })
  void choosing.catch(() => {})
  await until(() => {
    const result = native('select-file', ['-DialogTitle', '安装 bBar 插件', '-FilePath', path])
    if (result.status === 2) return false
    assert.equal(result.status, 0, result.stderr)
    return true
  }, '插件包选择器')
  const preview = await choosing
  await main.invoke('install_plugin', { token: preview.token, approvedPermissions: preview.plugin.permissions })
}
async function open(id) {
  showMain()
  const result = await main.invoke('execute_command', { id, query: '' })
  const token = result.plugin.token
  await until(async () => (await main.invoke('get_session', { token })).runtime.state === 'ready', '插件就绪')
  const page = await connection(await until(async () => (await discovery()).find(target => target.url.includes(token.slice(7))), '插件 WebView'))
  return { token, page }
}
async function detach(session) {
  await main.invoke('detach_session', { token: session.token })
  await until(() => session.page.evaluate('bbar.getWindowType().then(type=>type==="detached")'), '分离完成')
}
async function probe(name) {
  await pause(500)
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-icon-probe.ps1'), '-ProcessId', String(host.pid), '-OutputDirectory', join(root, name)], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  return JSON.parse(result.stdout)
}
async function checkIcons(window) {
  assert.ok(window.small && window.big, window.title)
  const small = hash(await readFile(window.small)), big = hash(await readFile(window.big))
  assert.equal(small, big, '标题栏与任务栏使用同一组合图标')
  assert.ok(window.appId && window.appId.length <= 128)
  return big
}
try {
  const otherRoot = join(root, 'other-plugin')
  await cp('tests/fixtures/ui-probe', otherRoot, { recursive: true })
  const otherManifest = JSON.parse(await readFile(join(otherRoot, 'bbar.json'), 'utf8'))
  otherManifest.id = 'test.bbar.other-icon'
  otherManifest.name = '图标测试'
  await writeFile(join(otherRoot, 'bbar.json'), JSON.stringify(otherManifest, null, 2))
  await writeFile(join(otherRoot, 'icon.svg'), '<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128"><circle cx="64" cy="64" r="56" fill="#2378bc"/></svg>')
  const db = new DatabaseSync(join(data, 'bbar.db'))
  db.exec("CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
  db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', launchAtLogin: false, hideOnBlur: false })); db.close()
  host = spawn(executable, [], { windowsHide: true, env, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => { output += bytes }); host.stderr.on('data', bytes => { output += bytes })
  main = await connection(await until(async () => (await discovery()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')), '隔离宿主'))
  await until(() => main.evaluate('!!document.querySelector(".search-field input")'), '主面板加载')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold', { enabled: true })
  await install(await pack('tests/fixtures/ui-probe', 'ui-probe'))
  await install(await pack(otherRoot, 'other-icon'))
  await install(await pack('bbar-plugin-dev/examples/window-lab', 'window-lab'))

  const ui = await open('plugin:test.bbar.ui-probe:main:open')
  await ui.page.evaluate('document.getElementById("example").click()')
  const draft = await ui.page.evaluate('document.getElementById("input").value')
  await detach(ui)
  assert.equal(await ui.page.evaluate('document.getElementById("input").value'), draft)
  const other = await open('plugin:test.bbar.other-icon:main:open')
  await detach(other)
  const first = await probe('two-plugins')
  const uiWindow = first.windows.find(window => window.title === '界面测试 · 界面验收')
  const otherWindow = first.windows.find(window => window.title === '图标测试 · 界面验收')
  const uiHash = await checkIcons(uiWindow), otherHash = await checkIcons(otherWindow)
  assert.notEqual(uiHash, otherHash)
  assert.notEqual(uiWindow.appId, otherWindow.appId)
  check('两个测试插件同时分离：大小图标齐全、图案不同、任务栏分组不同、测试草稿保留')

  const resumed = await open('plugin:test.bbar.ui-probe:main:open')
  assert.equal(resumed.token, ui.token)
  const focused = await probe('focused-existing')
  const uiWindows = focused.windows.filter(window => window.title === uiWindow.title)
  assert.equal(uiWindows.length, 1)
  assert.equal(uiWindows[0].appId, uiWindow.appId)
  assert.equal(await checkIcons(uiWindows[0]), uiHash)
  check('再次打开单实例插件时定位现有窗口，图标与分组保持稳定')
  await main.invoke('session_action', { token: other.token, action: 'close' })
  const reopened = await open('plugin:test.bbar.other-icon:main:open')
  await detach(reopened)
  const after = await probe('reopened')
  const otherAfter = after.windows.find(window => window.title === otherWindow.title)
  assert.equal(otherAfter.appId, otherWindow.appId)
  assert.equal(await checkIcons(otherAfter), otherHash)
  assert.equal(after.windows.filter(window => window.title === uiWindow.title).length, 1)
  assert.equal(await ui.page.evaluate('document.getElementById("input").value'), draft)
  check('关闭与重新分离后身份稳定，另一个插件的窗口和草稿保留')

  const lab = await open('plugin:dev.bbar.window-lab:windows:open')
  await lab.page.evaluate('bbar.windows.create({page:"editor.html",options:{title:"Taskbar fallback child"}})')
  await detach(lab)
  const fallback = await probe('fallback-and-custom')
  const parent = fallback.windows.find(window => window.title === '窗口与生命周期示例 · 窗口实验室')
  const child = fallback.windows.find(window => window.title === 'Taskbar fallback child')
  assert.equal(parent.appId, child.appId)
  const parentHash = await checkIcons(parent)
  assert.equal(await checkIcons(child), parentHash)
  assert.notEqual(parentHash, uiHash)
  assert.notEqual(parentHash, otherHash)
  assert.notEqual(parent.appId, uiWindow.appId)
  check('缺省图标回退至宿主图标，自定义插件窗口与所属插件共用身份')
  for (const session of [lab, reopened, ui]) await main.invoke('session_action', { token: session.token, action: 'close' })
  const closed = await probe('closed')
  assert.equal(closed.windows.filter(window => window.appId?.startsWith('BBar.Plugin.')).length, 0)
  check('关闭测试页面及子窗口后，插件任务栏窗口全部移除')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
} finally {
  for (const connection of connections) connection.socket.close()
  if (host?.pid && host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  await writeFile('artifacts/taskbar-icons/latest-review.txt', root + '\n')
  console.log('报告：' + join(root, 'report.json'))
}
