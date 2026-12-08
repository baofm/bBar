import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { resolve, join, toNamespacedPath } from 'node:path'
import { createHash } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause, openPluginManager } from './lib/webview-test.mjs'

assert.ok(process.argv[2], '用法：node scripts/verify-file-search-routing.mjs <本地搜索.bbar> [验收宿主目录]')
const packagePath = resolve(process.argv[2]), buildRoot = resolve(process.argv[3] || 'debug-review')
const build = JSON.parse(await readFile(join(buildRoot, 'build.json'), 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = join(buildRoot, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/local-search/routing-${Date.now()}`), data = join(root, 'data'), receiverRoot = join(root, 'clipboard')
const directory = join(root, '目录 & 空格'), nested = join(directory, 'nested'), outside = directory + '-outside'
await Promise.all([data, receiverRoot, nested, outside].map(path => mkdir(path, { recursive: true })))
const marker = `routing${Date.now()}`
const insideFile = join(directory, `${marker}-inside.txt`), nestedFile = join(nested, `${marker}-nested.txt`), outsideFile = join(outside, `${marker}-outside.txt`)
await Promise.all([insideFile, nestedFile, outsideFile].map(path => writeFile(path, 'local search routing fixture')))
const id = 'dev.bbar.file-search', command = suffix => `plugin:${id}:search:${suffix}`
const report = { build, packagePath, packageSha256: createHash('sha256').update(await readFile(packagePath)).digest('hex'), root, checks: [] }
const connections = []
let host, main, page, receiver, serial = 0, output = ''
const check = (name, detail) => { report.checks.push({ name, status: 'passed', detail }); console.log('PASS ' + name) }
const discovery = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
async function connection(target) { const value = await connect(target); connections.push(value); return value }
function native(action, args = []) {
  return spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', action, '-FunctionKey', '10', ...args], { windowsHide: true, encoding: 'utf8' })
}
async function clipboard(op) {
  const id = String(++serial)
  await writeFile(join(receiverRoot, `command-${id}.json`), JSON.stringify({ id, op }))
  const response = await until(async () => {
    try { return JSON.parse(await readFile(join(receiverRoot, `response-${id}.json`), 'utf8')) }
    catch (error) { if (error.code === 'ENOENT') return false; throw error }
  }, '剪贴板助手 ' + op)
  if (response.error) throw new Error(response.error)
  return response.value
}
async function copyFiles(paths) {
  await page.evaluate(`bbar.native.request('copyFiles', { paths: ${JSON.stringify(paths)} })`)
  await clipboard('checkClipboard')
}
const results = () => page.evaluate('Array.from(document.querySelectorAll(".result-row")).map(row=>row.title)')
async function query(value) {
  await main.evaluate(`{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(value)};input.dispatchEvent(new Event('input',{bubbles:true}));}`)
}
async function openResult(label) {
  const button = `Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes(${JSON.stringify(label)})&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`
  await until(() => main.evaluate(`!!(${button})`), '入口 ' + label)
  await main.evaluate(`(${button}).click()`)
  const session = await until(async () => (await main.invoke('get_sessions')).find(item => item.session.id === id && item.runtime.state === 'ready' && item.visible), '本地搜索就绪')
  page = await connection(await until(async () => (await discovery()).find(target => target.url.includes(session.session.token.slice(7))), '本地搜索页面'))
  await until(() => page.evaluate('!document.getElementById("workspace").hidden'), '本地搜索界面')
}
async function back() {
  await page.evaluate('bbar.back()')
  await until(() => main.evaluate('!!document.querySelector(".launcher-content")'), '返回主搜索')
}
async function screenshot(name) {
  await pause(180)
  const value = await main.send('Page.captureScreenshot', { format: 'png' })
  await writeFile(join(root, name), Buffer.from(value.data, 'base64'))
}
try {
  const db = new DatabaseSync(join(data, 'bbar.db'))
  db.exec("CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');CREATE TABLE history(id TEXT PRIMARY KEY,uses INTEGER NOT NULL,last_used INTEGER NOT NULL)")
  for (const suffix of ['text', 'window-directory', 'folder-directory']) {
    db.prepare('INSERT INTO history VALUES(?,1,?)').run(command(suffix), Date.now())
  }
  db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, autoPasteSeconds: 0, launchAtLogin: false, superPanel: { masterEnabled: false } }))
  db.close()
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => output += bytes); host.stderr.on('data', bytes => output += bytes)
  main = await connection(await until(async () => (await discovery()).find(target => target.type === 'page' && target.url === 'http://tauri.localhost/'), '隔离宿主'))
  await until(() => main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'), '主界面')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold', { enabled: true })
  assert.equal(native('show-main').status, 0)
  const choosing = main.invoke('choose_plugin', { kind: 'package' }); void choosing.catch(() => {})
  await until(() => {
    const result = native('select-file', ['-DialogTitle', '安装 bBar 插件', '-FilePath', packagePath])
    if (result.status === 2) return false
    assert.equal(result.status, 0, result.stderr); return true
  }, '选择插件包')
  const preview = await choosing
  assert.equal(preview.plugin.id, id)
  await main.invoke('install_plugin', { token: preview.token, approvedPermissions: preview.plugin.permissions })
  const instructions = await main.invoke('get_plugin_instructions', { id })
  await writeFile(join(root, 'bbar-instructions.json'), JSON.stringify(instructions, null, 2) + '\n')
  assert.deepEqual(instructions.filter(item => item.trigger.type === 'command').map(item => item.label), ['本地搜索', 'find', '搜索'])
  assert.deepEqual(instructions.filter(item => item.trigger.type !== 'command').map(item => item.label), ['文件搜索', '窗口目录内搜索', '文件夹内搜索'])
  check('实际插件包安装后提供三个普通命令和三个匹配入口')
  assert.deepEqual((await main.invoke('get_snapshot')).recentIds, [])
  await until(() => main.evaluate('document.querySelector("#grid-recent")?.textContent.includes("本地搜索")'), '开始使用推荐')
  const quick = await main.evaluate('document.querySelector("#grid-recent").textContent')
  for (const label of ['文件搜索', '窗口目录内搜索', '文件夹内搜索']) assert.ok(!quick.includes(label), label)
  check('旧匹配历史不会出现，无有效历史时开始使用也只推荐普通功能')

  await openPluginManager(main)
  await until(() => main.evaluate('!!document.querySelector(".plugin-card")'), '插件卡片')
  await main.evaluate(`Array.from(document.querySelectorAll('.plugin-card')).find(card=>card.textContent.includes('本地搜索')).querySelectorAll('.plugin-card-actions .button')[0].click()`)
  await until(() => main.evaluate('document.querySelectorAll(".instruction-identity strong").length===3'), '普通命令详情')
  assert.deepEqual(await main.evaluate('Array.from(document.querySelectorAll(".instruction-tabs button")).map(button=>button.textContent)'), ['功能1', '匹配3'])
  assert.deepEqual(await main.evaluate('Array.from(document.querySelectorAll(".instruction-identity strong")).map(node=>node.textContent)'), ['本地搜索', 'find', '搜索'])
  await main.evaluate('document.querySelector(".plugin-instructions").scrollIntoView({block:"start"})')
  await screenshot('bbar-features.png')
  await main.evaluate('document.querySelectorAll(".instruction-tabs button")[1].click()')
  await until(() => main.evaluate('document.querySelector(".instruction-identity strong")?.textContent==="文件搜索"'), '三项匹配详情')
  assert.deepEqual(await main.evaluate('Array.from(document.querySelectorAll(".instruction-identity strong")).map(node=>node.textContent)'), ['文件搜索', '窗口目录内搜索', '文件夹内搜索'])
  await screenshot('bbar-matches.png')
  await main.evaluate('document.querySelectorAll(".instruction-row")[2].scrollIntoView({block:"center"})')
  await screenshot('bbar-folder-match.png')
  check('详情页显示功能 1、匹配 3，六个入口名称正确')
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')

  for (const [value, matched] of [['报告', true], ['字'.repeat(40), true], ['字'.repeat(41), false], ['relative/notes', false], ['relative\\notes', false], ['a\tb', false], ['a\nb', false], ['a\rb', false]]) {
    const found = await main.invoke('search_commands', { query: '', contextText: value })
    assert.equal(found.some(item => item.id === command('text')), matched, JSON.stringify(value))
  }
  check('宿主实际匹配支持 40 字符边界并排除斜杠、制表符和换行')
  await query(marker)
  await openResult('文件搜索')
  await until(async () => (await results()).length >= 3, 'Everything 索引测试文件')
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'), marker)
  assert.ok((await page.evaluate('bbar.getCapabilities()')).features.includes('files.path'))
  const denied = await page.evaluate('bbar.files.path("unknown-handle").then(()=>null,error=>error.code)')
  assert.equal(denied, 'PERMISSION_DENIED')
  check('文本匹配携带查询，宿主公开目录接口并拒绝未知句柄')

  receiver = spawn('powershell.exe', ['-STA', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/desktop-test-receiver.ps1'), '-Directory', receiverRoot], { windowsHide: true, stdio: 'ignore' })
  await until(async () => { try { await readFile(join(receiverRoot, 'ready.json')); return true } catch (error) { if (error.code === 'ENOENT') return false; throw error } }, '备份剪贴板')
  for (const paths of [[insideFile], [directory, outside]]) {
    await copyFiles(paths)
    const selection = await main.invoke('capture_input', { source: 'clipboard' })
    const found = await main.invoke('search_commands', { query: '', inputId: selection.id })
    assert.ok(!found.some(item => item.id === command('folder-directory')))
    await main.invoke('clear_input', { id: selection.id })
  }
  check('真实文件选择和多目录选择均不匹配文件夹内搜索')
  await copyFiles([directory])
  await back()
  assert.deepEqual((await main.invoke('get_snapshot')).recentIds, [])
  check('执行文本匹配后仍没有匹配项出现在最近使用')
  assert.equal(native('show-main').status, 0)
  await main.evaluate('document.querySelector(".search-field input").focus()')
  await main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'v', code: 'KeyV', windowsVirtualKeyCode: 86, modifiers: 2 })
  await main.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'v', code: 'KeyV', windowsVirtualKeyCode: 86, modifiers: 2 })
  await openResult('文件夹内搜索')
  await until(() => main.evaluate('document.querySelector(".search-field input")?.placeholder.includes("目录 & 空格")'), '目录输入提示')
  await query(marker)
  await until(async () => {
    const rows = await results()
    return rows.length === 2 && rows.includes(insideFile) && rows.includes(nestedFile) && await page.evaluate('document.getElementById("result-pane").getAttribute("aria-busy")==="false"')
  }, '搜索仅含选中目录及子目录')
  assert.deepEqual((await results()).sort(), [insideFile, nestedFile].sort())
  assert.equal(await main.evaluate('document.hasFocus()&&document.activeElement===document.querySelector(".search-field input")'), true)
  const window = [JSON.parse(native('list').stdout)].flat().find(window => window.Visible && window.Title === 'bBar')
  assert.ok(window)
  const captured = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-input-native.ps1'), '-ProcessId', String(host.pid), '-WindowHandle', String(window.Handle), '-Action', 'screenshot', '-OutputPath', join(root, 'bbar-folder-search.png')], { windowsHide: true, encoding: 'utf8' })
  assert.equal(captured.status, 0, captured.stderr)
  check('单目录粘贴进入后仅搜索该目录及子目录，排除同名前缀的外部目录，输入框保持焦点', { directory, results: await results() })
  await back()
  assert.deepEqual((await main.invoke('get_snapshot')).recentIds, [])
  await main.evaluate('document.querySelector("[aria-label=清除附件]").click()')
  await until(() => main.evaluate('!document.querySelector(".attachment-tag")'), '清除文件夹附件')
  await query('find'); await openResult('find')
  await until(() => main.evaluate('document.querySelector(".search-field input")?.placeholder==="全盘搜索"'), '恢复全盘范围')
  await query(marker)
  await until(async () => (await results()).includes(outsideFile), '普通入口恢复全盘搜索')
  check('普通命令重新进入后恢复全盘范围')
  await back()
  await query('')
  assert.deepEqual((await main.invoke('get_snapshot')).recentIds, [command('find')])
  await until(() => main.evaluate('document.querySelector("#grid-recent")?.textContent.includes("find")'), '普通功能最近使用')
  const recent = await main.evaluate('document.querySelector("#section-recent").closest("section").textContent')
  assert.ok(recent.includes('最近使用'))
  for (const label of ['文件搜索', '窗口目录内搜索', '文件夹内搜索']) assert.ok(!recent.includes(label), label)
  await screenshot('bbar-recent-commands.png')
  check('文本及文件夹匹配不显示于最近使用，普通命令 find 正常显示')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
} finally {
  if (receiver && receiver.exitCode === null) await clipboard('close')
  for (const connection of connections) connection.socket.close()
  if (host && host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log('Report: ' + join(root, 'report.json'))
}
