import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile, copyFile } from 'node:fs/promises'
import { spawn } from 'node:child_process'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

// Pass the current local-search source's plugin/ directory after building its native helper.
const pluginRoot = resolve(process.argv[2] || '../bPlugins/file-search/plugin')
const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const manifest = JSON.parse(await readFile(join(pluginRoot, 'bbar.json'), 'utf8'))
assert.ok(manifest.features.some(feature => feature.instructions.some(item => item.id === 'window-directory')))
const root = resolve(`artifacts/super-panel-explorer/run-${Date.now()}`), data = join(root, 'data'), sourceDir = join(root, 'source')
const directory = join(root, '目录 & 空格 %TEST%'), other = join(root, 'other')
await Promise.all([data, sourceDir, directory, other].map(path => mkdir(path, { recursive: true })))
await mkdir(join(directory, 'nested'))
await writeFile(join(directory, 'panel-scope-inside.txt'), 'inside')
await writeFile(join(directory, 'nested/panel-scope-nested.txt'), 'nested')
await writeFile(join(other, 'panel-scope-outside.txt'), 'outside')
const report = { build, pluginRoot, checks: [] }, connections = [], children = []
let host, receiver, explorer, main, panel, plugin, serial = 0, output = ''
const check = (name, detail) => { report.checks.push({ name, detail, status: 'passed' }); console.log(`PASS ${name}`) }
function child(file, args, options = {}) {
  const process = spawn(file, args, { windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'], ...options })
  children.push(process); process.stdout.on('data', chunk => output += chunk); process.stderr.on('data', chunk => output += chunk)
  return process
}
async function powershell(args) {
  const process = child('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', ...args]); let text = ''
  process.stdout.on('data', chunk => text += chunk)
  assert.equal(await new Promise(resolve => process.on('exit', resolve)), 0, text || output.slice(-2000))
  return text.trim()
}
const explorerAction = (action, args = []) => powershell(['-File', resolve('scripts/super-panel-explorer.ps1'), '-Action', action, ...args])
async function source(op, args = {}) {
  const id = String(++serial)
  await writeFile(join(sourceDir, `command-${id}.json`), JSON.stringify({ id, op, ...args }))
  const response = await until(async () => { try { return JSON.parse(await readFile(join(sourceDir, `response-${id}.json`), 'utf8')) } catch (error) { if (error.code !== 'ENOENT') throw error; return false } }, op)
  if (response.error) throw new Error(response.error)
  return response.value
}
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
async function connection(target) { const value = await connect(target); connections.push(value); return value }
async function openPanel() {
  await explorerAction('focus', ['-WindowHandle', String(explorer.handle)])
  await pause(150); await source('trigger', { button: 'shortcut' })
  if (!panel) panel = await connection(await until(async () => (await discover()).find(t => t.url.includes('window=super-panel')), '超级面板'))
  const session = await until(() => panel.invoke('get_super_panel').catch(() => false), '目录上下文')
  await until(() => panel.evaluate('!!document.querySelector(".panel-window-toggle")'), '窗口入口')
  return session
}
async function screenshot(name) {
  const window = (await source('windows', { process: host.pid })).find(w => w.title.includes('超级面板'))
  await powershell(['-File', resolve('scripts/window-input-native.ps1'), '-ProcessId', String(host.pid), '-WindowHandle', String(window.handle), '-Action', 'screenshot', '-OutputPath', join(root, name)])
}
try {
  const db = new DatabaseSync(join(data, 'bbar.db'))
  db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');")
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), pluginRoot, 1, 'directory')
  db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F11', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: true, enabled: false, shortcut: 'Ctrl+Alt+Shift+F10', captureSelection: true } }))
  db.close()
  const copy = join(root, 'bbar-test.exe'); await copyFile(executable, copy)
  host = child(copy, [], { env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' } })
  main = await connection(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('bbar-plugin') && !t.url.includes('window=')), '主窗'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".boot-state")'), '主界面就绪')
  receiver = child('powershell.exe', ['-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/super-panel-test-source.ps1'), '-Directory', sourceDir])
  await until(async () => { try { return JSON.parse(await readFile(join(sourceDir, 'ready.json'), 'utf8')) } catch (error) { if (error.code !== 'ENOENT') throw error; return false } }, '键盘接收器')
  explorer = JSON.parse(await explorerAction('open', ['-Directory', directory]))
  let current = await openPanel()
  assert.equal(current.window.directory.toLowerCase(), directory.toLowerCase())
  assert.equal(current.window.title, 'Windows 资源管理器')
  const ids = current.windowMatches.map(item => item.id)
  for (const id of ['panel:window:cmd', 'panel:window:powershell', `plugin:${manifest.id}:search:window-directory`]) assert.ok(ids.includes(id), JSON.stringify(ids))
  assert.ok(!current.matches.some(item => ids.includes(item.id)))
  await panel.evaluate('document.querySelector(".panel-window-toggle").click()'); await pause(250)
  await screenshot('explorer-window-matches.png')
  check('真实 Explorer 目录快照、独立窗口列表和可用程序发现', current.windowMatches.map(({ id, title }) => ({ id, title })))
  await explorerAction('navigate', ['-WindowHandle', String(explorer.handle), '-Directory', other])
  assert.equal((await panel.invoke('get_super_panel')).window.directory, current.window.directory)
  report.launch = await panel.invoke('execute_super_panel_item', { revision: current.revision, id: 'panel:window:cmd' })
  report.hostPid = host.pid
  const terminals = JSON.parse(await powershell(['-Command', `ConvertTo-Json -Compress -InputObject @(Get-CimInstance Win32_Process -Filter "Name='cmd.exe'" | Select-Object ProcessId,ParentProcessId,Name)`]))
  report.terminals = terminals
  const terminal = terminals.find(process => process.ParentProcessId === host.pid)
  assert.ok(terminal, `No terminal child of ${host.pid}: ${JSON.stringify(terminals)}`)
  await pause(400)
  const terminalText = join(root, 'cmd-console.txt')
  await explorerAction('console', ['-ProcessId', String(terminal.ProcessId), '-ParentProcessId', String(host.pid), '-OutputPath', terminalText])
  assert.ok((await readFile(terminalText, 'utf8')).toLowerCase().includes(`${directory.toLowerCase()}>`))
  check('CMD 使用唤出时目录，含中文、空格、&、% 不被解释为命令', { directory })
  await explorerAction('navigate', ['-WindowHandle', String(explorer.handle), '-Directory', directory])
  current = await openPanel()
  await panel.invoke('execute_super_panel_item', { revision: current.revision, id: 'panel:window:powershell' })
  const power = JSON.parse(await powershell(['-Command', `ConvertTo-Json -Compress -InputObject @(Get-CimInstance Win32_Process -Filter 'ParentProcessId=${host.pid}' | Where-Object Name -eq 'powershell.exe' | Select-Object ProcessId)`]))[0]
  assert.ok(power)
  const powerText = join(root, 'powershell-console.txt')
  await until(async () => {
    await explorerAction('console', ['-ProcessId', String(power.ProcessId), '-ParentProcessId', String(host.pid), '-OutputPath', powerText])
    return (await readFile(powerText, 'utf8')).toLowerCase().includes(directory.toLowerCase())
  }, 'PowerShell 目录提示符')
  check('PowerShell 独立交互控制台使用相同目录')
  const selectedDirectory = join(directory, 'nested')
  await explorerAction('select', ['-WindowHandle', String(explorer.handle), '-ItemName', 'nested'])
  current = await openPanel()
  assert.equal(current.context.kind, 'files')
  assert.equal(current.window.directory.toLowerCase(), directory.toLowerCase())
  for (const id of ['cmd', 'powershell']) {
    assert.equal(current.matches.find(item => item.id === `panel:selection:${id}`).subtitle.toLowerCase(), selectedDirectory.toLowerCase())
    assert.equal(current.windowMatches.find(item => item.id === `panel:window:${id}`).subtitle.toLowerCase(), directory.toLowerCase())
  }
  await screenshot('explorer-selected-folder-aligned.png')
  await panel.invoke('execute_super_panel_item', { revision: current.revision, id: 'panel:selection:copy-path' })
  assert.equal((await source('state', { readClipboard: true })).clipboardText.toLowerCase(), selectedDirectory.toLowerCase())
  current = await openPanel()
  assert.equal((await panel.invoke('execute_super_panel_item', { revision: current.revision, id: 'panel:selection:cmd' })).kind, 'launched')
  const selectedTerminal = JSON.parse(await powershell(['-Command', `ConvertTo-Json -Compress -InputObject @(Get-CimInstance Win32_Process -Filter 'ParentProcessId=${host.pid}' | Where-Object Name -eq 'cmd.exe' | Select-Object ProcessId)`])).find(item => item.ProcessId !== terminal.ProcessId)
  assert.ok(selectedTerminal)
  const selectedText = join(root, 'selected-cmd-console.txt')
  await until(async () => {
    await explorerAction('console', ['-ProcessId', String(selectedTerminal.ProcessId), '-ParentProcessId', String(host.pid), '-OutputPath', selectedText])
    return (await readFile(selectedText, 'utf8')).toLowerCase().includes(`${selectedDirectory.toLowerCase()}>`)
  }, '所选目录 CMD 提示符')
  check('真实 Explorer 选中子目录：直接复制子目录路径、CMD 使用子目录，窗口动作仍指向父目录')
  // The optional plugin search checks below require the original Everything
  // helper API. Host directory actions can also be verified with newer plugins.
  if (!process.argv.includes('--native-only')) {
  current = await openPanel()
  const result = await panel.invoke('execute_super_panel_item', { revision: current.revision, id: `plugin:${manifest.id}:search:window-directory` })
  plugin = await connection(await until(async () => (await discover()).find(t => t.url.includes(result.plugin.token.slice(7))), '本地搜索'))
  const scoped = await until(async () => {
    const value = await plugin.evaluate(`bbar.native.request('search',{query:'panel-scope-',directory:${JSON.stringify(directory)},rule:'{query}',limit:50})`)
    return value.items.length >= 2 ? value : false
  }, 'Everything 索引测试文件')
  assert.equal(scoped.items.length, 2)
  assert.ok(scoped.items.every(item => item.path.toLowerCase().startsWith(directory.toLowerCase() + '\\')))
  const orQuery = await plugin.evaluate(`bbar.native.request('search',{query:'panel-scope-inside | panel-scope-outside',directory:${JSON.stringify(directory)},rule:'{query}',limit:50})`)
  assert.equal(orQuery.items.length, 1); assert.equal(orQuery.items[0].name, 'panel-scope-inside.txt')
  await until(() => plugin.evaluate('document.querySelectorAll(".result-row").length >= 2'), '限定目录结果渲染')
  assert.ok(await main.evaluate('Array.from(document.querySelectorAll("input")).some(input=>input.placeholder.includes("内搜索"))'))
  check('本地搜索接收目录、占位提示、子目录结果及 OR 搜索范围隔离', { total: scoped.total, orTotal: orQuery.total })
  await main.invoke('session_action', { token: result.plugin.token, action: 'close' })
  const runtime = (await main.invoke('get_plugin_details', { id: manifest.id })).runtimeSettings
  await main.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { ...runtime, autoDetach: true } })
  current = await openPanel()
  const detached = await panel.invoke('execute_super_panel_item', { revision: current.revision, id: `plugin:${manifest.id}:search:window-directory` })
  plugin = await connection(await until(async () => (await discover()).find(t => t.url.includes(detached.plugin.token.slice(7))), '独立本地搜索'))
  await until(() => plugin.evaluate('document.querySelectorAll(".result-row").length >= 2'), '独立窗口目录结果')
  assert.equal(await plugin.evaluate('bbar.getWindowType()'), 'detached')
  await main.invoke('session_action', { token: detached.plugin.token, action: 'close' })
  check('自动分离的插件窗口同样保留目录快照并显示结果')
  } else {
    report.skipped = ['插件 Everything 搜索接口与自动分离结果（--native-only）']
  }
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'; report.error = error.stack; console.error(error); process.exitCode = 1
  report.panel = await panel?.invoke('get_super_panel').catch(error => String(error))
  report.main = await main?.evaluate('document.body.innerText').catch(() => null)
  report.plugin = await plugin?.evaluate('({text:document.body.innerText,rows:document.querySelectorAll(".result-row").length})').catch(() => null)
  report.logs = await main?.invoke('get_plugin_logs', { id: manifest.id }).catch(() => null)
} finally {
  if (explorer) await explorerAction('close', ['-WindowHandle', String(explorer.handle)]).catch(error => report.cleanupError = error.message)
  if (host) await powershell(['-Command', `Get-CimInstance Win32_Process -Filter 'ParentProcessId=${host.pid}' | Where-Object { $_.Name -in @('cmd.exe','powershell.exe') } | ForEach-Object { Stop-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }`]).catch(error => report.cleanupError = error.message)
  if (receiver?.exitCode === null) await source('close').catch(error => report.cleanupError = error.message)
  connections.forEach(connection => connection.socket.close())
  for (const process of children) if (process.exitCode === null) process.kill()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`结果：${join(root, 'report.json')}`)
}
