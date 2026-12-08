import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { resolve, join } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause, openPluginManager } from './lib/webview-test.mjs'

assert.ok(process.argv[2], '用法：node scripts/verify-plugin-manager-open.mjs <本地搜索.bbar> [验收宿主目录]')
const packagePath = resolve(process.argv[2]), buildRoot = resolve(process.argv[3] || 'debug-review/plugin-manager-open')
const build = JSON.parse(await readFile(join(buildRoot, 'build.json'), 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = join(buildRoot, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/plugin-manager-open/${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F11', hideOnBlur: false, autoPasteSeconds: -1, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const id = 'dev.bbar.file-search', command = suffix => `plugin:${id}:search:${suffix}`
const report = { build, packagePath, packageSha256: createHash('sha256').update(await readFile(packagePath)).digest('hex'), checks: [] }
const connections = []
let host, main, page, log = ''
const check = name => { report.checks.push(name); console.log('PASS ' + name) }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
async function connection(target) { const value = await connect(target); connections.push(value); return value }
function native(action, args = []) {
  return spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', action, '-FunctionKey', '11', ...args], { windowsHide: true, encoding: 'utf8' })
}
async function click(selector, label) {
  const button = `[...document.querySelectorAll(${JSON.stringify(selector)})].find(node=>node.textContent.trim()===${JSON.stringify(label)}&&!node.disabled)`
  await until(() => main.evaluate(`!!(${button})`), label + '按钮可用')
  await main.evaluate(`(${button}).click()`)
}
async function opened(suffix) {
  const session = await until(async () => (await main.invoke('get_sessions')).find(item => item.session.id === id && item.visible && item.runtime.state === 'ready'), '管理页打开本地搜索')
  page = await connection(await until(async () => (await discover()).find(target => target.url.includes(session.session.token.slice(7))), '插件页面'))
  await until(() => page.evaluate('document.querySelector("#workspace")?.checkVisibility() && document.querySelector("#result-pane").getAttribute("aria-busy")==="false"'), '本地搜索正常显示')
  assert.equal(await main.evaluate('document.querySelector(".search-field input").placeholder'), '全盘搜索')
  assert.equal((await main.invoke('get_snapshot')).recentIds[0], command(suffix))
  assert.ok(!await main.evaluate('document.querySelector(".toast-message.error")?.textContent.includes("需要符合规则")'))
}
async function manager() {
  if (page) {
    await page.evaluate('bbar.back()')
    await until(() => main.evaluate('!!document.querySelector(".launcher-content")'), '返回主搜索')
  }
  await openPluginManager(main)
  await until(() => main.evaluate('!!document.querySelector(".plugin-card")'), '已安装插件卡片')
}
try {
  host = spawn(executable, ['--background'], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => log += bytes); host.stderr.on('data', bytes => log += bytes)
  main = await connection(await until(async () => (await discover()).find(target => target.type === 'page' && target.url === 'http://tauri.localhost/'), '隔离宿主'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".boot-state")'), '宿主就绪')
  await main.invoke('set_window_hold', { enabled: true })
  assert.equal(native('show-main').status, 0)
  const choosing = main.invoke('choose_plugin', { kind: 'package' }); void choosing.catch(() => {})
  await until(() => {
    const result = native('select-file', ['-DialogTitle', '安装 bBar 插件', '-FilePath', packagePath])
    if (result.status === 2) return false
    assert.equal(result.status, 0, result.stderr); return true
  }, '导入本地插件包')
  const preview = await choosing
  assert.equal(preview.plugin.id, id)
  await main.invoke('install_plugin', { token: preview.token, approvedPermissions: preview.plugin.permissions })
  const instructions = await main.invoke('get_plugin_instructions', { id })
  assert.equal(instructions[0].trigger.type, 'text')
  check('实际导入 0.5.0 安装包，首条指令为文本匹配')

  await manager()
  await click('.plugin-card-actions button', '打开')
  await opened('open')
  check('我的插件卡片“打开”使用普通 open 指令，空输入可进入全盘搜索')
  await writeFile(join(root, 'opened.png'), Buffer.from((await page.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'))

  await manager()
  await click('.plugin-card-actions button', '详情')
  await click('.plugin-detail-actions button', '打开')
  await opened('open')
  check('插件详情页“打开”使用相同的普通入口')

  await manager()
  await click('.plugin-card-actions button', '详情')
  await until(() => main.evaluate('document.querySelectorAll(".instruction-row").length===3'), '普通命令列表')
  await main.evaluate('[...document.querySelectorAll(".instruction-row")].find(row=>row.querySelector(".instruction-identity strong").textContent==="find").querySelector("button[title=打开此指令]").click()')
  await opened('find')
  check('显式打开 find 指令仍执行所选指令')

  await manager()
  await main.invoke('set_instruction_preferences', { id, commandId: command('open'), enabled: false, aliases: [] })
  await pause(150)
  await click('.plugin-card-actions button', '打开')
  await opened('find')
  check('默认 open 已禁用时选择其他已启用普通指令')

  await manager()
  for (const suffix of ['find', 'search']) await main.invoke('set_instruction_preferences', { id, commandId: command(suffix), enabled: false, aliases: [] })
  await pause(150)
  await click('.plugin-card-actions button', '打开')
  await until(() => main.evaluate('document.querySelector(".toast-message")?.textContent.includes("没有可直接打开的已启用普通功能")'), '没有普通入口时的提示')
  assert.ok((await main.invoke('get_sessions')).every(item => !item.visible))
  check('全部普通指令禁用后提供明确提示，不误执行匹配项')

  await assert.rejects(() => main.invoke('execute_command', { id: command('text'), query: '' }), /需要符合规则的text输入/)
  check('文本匹配入口继续拒绝空输入')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) report.ui = await main.evaluate('document.body.innerText').catch(() => '')
} finally {
  for (const value of connections) value.socket.close()
  if (host?.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  await writeFile(join(root, 'host.log'), log)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log('Report: ' + join(root, 'report.json'))
}
