import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile, cp } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, connectSettings, targets, until } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/node-runtime/${Date.now()}`), data = join(root, 'data'), plugin = join(root, '插件 with spaces')
await mkdir(data, { recursive: true })
const generated = spawnSync(resolve('bbar-plugin-dev/target/debug/bbar-plugin.exe'), ['create', plugin, '--template', 'node', '--id', 'dev.verify.node', '--name', 'Node 环境验证'], { encoding: 'utf8', windowsHide: true })
assert.equal(generated.status, 0, generated.stderr)
const manifest = JSON.parse(await readFile(join(plugin, 'bbar.json'), 'utf8'))
manifest.instance = { mode: 'multiple' }
await writeFile(join(plugin, 'bbar.json'), JSON.stringify(manifest))
const backend = await readFile(join(plugin, 'backend.cjs'), 'utf8')
await writeFile(join(plugin, 'backend.cjs'), backend.replace('methods: {', `methods: {
    spawnChild: () => { const child = require('node:child_process').spawn(process.execPath, ['--eval', 'setInterval(()=>{},1000)'], { windowsHide: true, stdio: 'ignore' }); child.unref(); return child.pid; },`))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, nodePath: join(root, 'missing-node.exe'), superPanel: { masterEnabled: false } }))
const insert = db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)')
insert.run(manifest.id, JSON.stringify(manifest), plugin, 1, 'package')
for (const [suffix, range, background] of [['other', '>=22', false], ['incompatible', '>=999', false], ['background', '>=22', true]]) {
  const directory = join(root, suffix); await cp(plugin, directory, { recursive: true })
  const value = structuredClone(manifest); value.id += `.${suffix}`; value.name += ` ${suffix}`; value.engines.node = range; value.native.background = background
  await writeFile(join(directory, 'bbar.json'), JSON.stringify(value))
  insert.run(value.id, JSON.stringify(value), directory, 1, 'package')
}
const plain = join(root, 'plain'); await mkdir(plain)
const plainManifest = structuredClone(manifest); plainManifest.id = 'dev.verify.plain'; plainManifest.name = '普通网页插件'; plainManifest.native = null; plainManifest.permissions = []; delete plainManifest.engines.node; plainManifest.icon = null
await writeFile(join(plain, 'index.html'), '<!doctype html><html lang="zh-CN"><body>普通网页插件<script>bbar.onReady(()=>{})</script></body></html>')
await writeFile(join(plain, 'bbar.json'), JSON.stringify(plainManifest)); insert.run(plainManifest.id, JSON.stringify(plainManifest), plain, 1, 'package')
db.close()
const dirs = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const report = { build, checks: [] }, clients = []
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, NODE_OPTIONS: '--require=missing-bbar-preload.cjs', WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let main, settings, output = ''
host.stdout.on('data', chunk => output += chunk); host.stderr.on('data', chunk => output += chunk)
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const client = async target => { const item = await connect(target); clients.push(item); return item }
const pluginClient = token => until(async () => { const target = (await targets(dirs)).find(target => target.url.includes(token.slice(7))); return target && client(target) }, '插件 WebView')
const open = async id => {
  const result = await main.invoke('execute_command', { id: `plugin:${id}:node:open`, query: '', inputId: null })
  return result.plugin
}
const ready = token => until(async () => { const page = await main.invoke('get_session', { token }); if (page.runtime.state === 'failed') throw Error(JSON.stringify(page.runtime)); return page.runtime.state === 'ready' && page }, '插件就绪')
const close = token => main.invoke('session_action', { token, action: 'close' })
const alive = pid => { try { process.kill(pid, 0); return true } catch { return false } }
try {
  main = await client(await until(async () => (await targets(dirs)).find(t => t.url === 'http://tauri.localhost/'), '宿主 WebView'))
  await until(() => main.evaluate('!!window.__TAURI_INTERNALS__'), '宿主 IPC')
  settings = await connectSettings(main, dirs); clients.push(settings)
  const plainPage = await open(plainManifest.id); await ready(plainPage.token); await close(plainPage.token)
  check('普通网页插件不依赖 Node.js')

  // Open through the settings transport so the real main-window shell receives
  // plugin-activated and renders the missing-runtime guidance.
  const missing = (await settings.invoke('execute_command', { id: `plugin:${manifest.id}:node:open`, query: '', inputId: null })).plugin
  const missingState = await main.invoke('get_session', { token: missing.token })
  assert.equal(missingState.runtime.kind, 'node'); assert.equal(missingState.runtime.state, 'failed')
  await until(() => main.evaluate('!!document.querySelector(".node-runtime-settings")'), '安装引导')
  assert.equal((await targets(dirs)).some(t => t.url.includes(missing.token.slice(7))), false)
  assert.equal((await main.invoke('get_native_status')).some(p => p.id === manifest.id && p.running), false)
  await until(() => main.evaluate('!document.querySelector(".node-runtime-settings input").disabled'), '路径输入可用')
  await writeFile(join(root, 'missing-runtime.png'), Buffer.from((await main.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'))
  check('环境缺失显示可操作引导，不启动网页或后台', missingState.runtime)
  const input = JSON.stringify(process.execPath)
  await main.evaluate(`{const input=document.querySelector('.node-runtime-settings input');input.value=${input};input.dispatchEvent(new Event('input',{bubbles:true}));document.querySelector('.node-runtime-settings form').dispatchEvent(new Event('submit',{bubbles:true,cancelable:true}))}`)
  const replacement = await until(async () => (await main.invoke('get_sessions')).find(p => p.session.id === manifest.id && p.runtime.state === 'ready'), '保存路径后继续打开')
  const page = await pluginClient(replacement.session.token)
  const info = await page.evaluate("bbar.native.request('info')")
  assert.equal(info.version, process.versions.node); assert.ok(alive(info.pid))
  assert.deepEqual(await page.evaluate("bbar.native.request('save',{text:'真实宿主文件读写'})"), { text: '真实宿主文件读写' })
  assert.equal(await readFile(join(data, 'plugin-data', manifest.id, 'data', 'note.txt'), 'utf8'), '真实宿主文件读写')
  await assert.rejects(page.invoke('configure_node_runtime', { pluginId: manifest.id, path: process.execPath }))
  check('路径保存后自动继续，后台文件读写成功，插件网页不能更改运行环境', info)
  const task = await page.evaluate("bbar.native.tasks.start('count')")
  await page.evaluate(`bbar.native.tasks.cancel(${JSON.stringify(task.id)})`)
  await until(async () => (await page.evaluate('bbar.native.tasks.list()')).some(t => t.id === task.id && t.state === 'cancelled'), '任务取消')
  assert.equal(await page.evaluate("(async()=>{const c=new AbortController();const request=bbar.native.request('wait',{milliseconds:5000},{signal:c.signal});setTimeout(()=>c.abort(),50);try{await request;return 'unexpected'}catch(e){return e.code}})()"), 'CANCELLED')
  check('真实宿主请求取消和后台任务取消')
  const second = await open(manifest.id); await ready(second.token)
  assert.notEqual(second.token, replacement.session.token)
  const secondPage = await pluginClient(second.token)
  assert.equal((await secondPage.evaluate("bbar.native.request('info')")).pid, info.pid)
  await close(second.token); assert.ok(alive(info.pid)); await close(replacement.session.token)
  await until(() => !alive(info.pid), '最后页面关闭回收后台')
  check('同插件多页面复用后台，最后页面关闭回收进程')

  const other = `${manifest.id}.other`
  const otherMissing = await open(other); assert.equal((await main.invoke('get_session', { token: otherMissing.token })).runtime.kind, 'node'); await close(otherMissing.token)
  assert.equal((await main.invoke('get_node_runtime', { pluginId: other })).available, false)
  const global = await main.invoke('configure_node_runtime', { pluginId: null, path: process.execPath }); assert.equal(global.available, true)
  await assert.rejects(main.invoke('configure_node_runtime', { pluginId: null, path: join(root, 'bad.exe') }))
  assert.equal((await main.invoke('get_node_runtime', { pluginId: null })).available, true)
  const otherPage = await open(other); await ready(otherPage.token)
  const otherClient = await pluginClient(otherPage.token); const otherInfo = await otherClient.evaluate("bbar.native.request('info')")
  await close(otherPage.token); await until(() => !alive(otherInfo.pid), '另一个插件退出')
  check('插件专属路径独立，全局配置可被继承，错误路径不覆盖可用配置')

  settings = await connectSettings(main, dirs, { page: 'schedules' }); clients.push(settings)
  await until(() => settings.evaluate("!![...document.querySelectorAll('.service-tabs button')].find(b=>b.textContent==='Node.js')"), '扩展服务 Node.js 页签')
  await settings.evaluate("[...document.querySelectorAll('.service-tabs button')].find(b=>b.textContent==='Node.js').click()")
  await until(() => settings.evaluate('!!document.querySelector(".node-runtime-settings input")&&!document.querySelector(".node-runtime-settings input").disabled'), '全局配置面板')
  assert.ok(await settings.evaluate('document.querySelector(".node-runtime-settings input").value'))
  await settings.evaluate("document.querySelector('.node-runtime-settings form').dispatchEvent(new Event('submit',{bubbles:true,cancelable:true}))")
  await until(() => settings.evaluate('!document.querySelector(".node-runtime-settings input").disabled'), '设置插件保存路径')
  assert.equal((await settings.invoke('get_node_runtime', { pluginId: null })).available, true)
  const general = await settings.invoke('patch_settings', { change: { showRecent: false } })
  assert.ok(general.settings.nodePath)
  await assert.rejects(settings.invoke('patch_settings', { change: { nodePath: join(root, 'unvalidated.exe') } }))
  await main.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { autoDetach: false, terminateOnExit: false, runAtStartup: false, allowSearchPush: false } })
  assert.ok((await main.invoke('get_node_runtime', { pluginId: manifest.id })).configuredPath)
  check('设置插件全局 Node.js 页面能检测并保存配置')
  const incompatible = await open(`${manifest.id}.incompatible`)
  const mismatch = await main.invoke('get_node_runtime', { pluginId: `${manifest.id}.incompatible` })
  assert.equal(mismatch.available, false); assert.equal(mismatch.required, '>=999'); assert.ok(mismatch.runtime)
  assert.equal((await main.invoke('get_session', { token: incompatible.token })).runtime.kind, 'node'); await close(incompatible.token)
  check('版本不匹配明确拒绝启动', mismatch)
  const automatic = await main.invoke('configure_node_runtime', { pluginId: null, path: null }); assert.equal(automatic.available, true)
  check('清除全局路径后自动发现系统 Node.js', automatic.runtime)

  const background = await open(`${manifest.id}.background`); await ready(background.token)
  const backgroundClient = await pluginClient(background.token); const backgroundInfo = await backgroundClient.evaluate("bbar.native.request('info')")
  await close(background.token); assert.ok(alive(backgroundInfo.pid))
  await main.invoke('stop_plugin_native', { id: `${manifest.id}.background` })
  await until(() => !alive(backgroundInfo.pid), '停止驻留后台')
  check('后台驻留配置生效并可手动停止')
  await main.invoke('set_plugin_runtime_settings', { id: other, settings: { autoDetach: true, terminateOnExit: false, runAtStartup: false, allowSearchPush: false } })
  // Set an invalid persisted path to model an external runtime uninstallation.
  const externalChange = new DatabaseSync(join(data, 'bbar.db'))
  const oldSettings = JSON.parse(externalChange.prepare('SELECT value FROM plugin_runtime_settings WHERE plugin_id=?').get(other).value)
  oldSettings.nodePath = join(root, 'removed-node.exe')
  externalChange.prepare('UPDATE plugin_runtime_settings SET value=? WHERE plugin_id=?').run(JSON.stringify(oldSettings), other)
  externalChange.close()
  await open(other)
  const shellTarget = await until(async () => (await targets(dirs)).find(target => target.url.includes('window=plugin')), '独立窗口宿主')
  const shell = await client(shellTarget)
  await until(() => shell.evaluate('!!document.querySelector(".node-runtime-settings input")&&!document.querySelector(".node-runtime-settings input").disabled'), '独立窗口安装引导')
  await assert.rejects(shell.invoke('configure_node_runtime', { pluginId: null, path: process.execPath }))
  await assert.rejects(shell.invoke('configure_node_runtime', { pluginId: manifest.id, path: process.execPath }))
  await shell.evaluate(`{const input=document.querySelector('.node-runtime-settings input');input.value=${input};input.dispatchEvent(new Event('input',{bubbles:true}));document.querySelector('.node-runtime-settings form').dispatchEvent(new Event('submit',{bubbles:true,cancelable:true}))}`)
  const detachedReady = await until(async () => (await main.invoke('get_sessions')).find(p => p.session.id === other && p.runtime.state === 'ready'), '独立窗口修复后继续')
  assert.notEqual(detachedReady.session.windowLabel, 'main')
  await close(detachedReady.session.token)
  check('独立窗口可修复此插件环境且不能修改全局或其他插件配置')
  const persisted = new DatabaseSync(join(data, 'bbar.db'))
  const saved = JSON.parse(persisted.prepare('SELECT value FROM plugin_runtime_settings WHERE plugin_id=?').get(manifest.id).value)
  assert.ok(saved.nodePath); persisted.close()
  check('插件路径持久化保存')
  const finalSession = await open(manifest.id); await ready(finalSession.token)
  const finalPage = await pluginClient(finalSession.token)
  const finalInfo = await finalPage.evaluate("bbar.native.request('info')")
  const descendant = await finalPage.evaluate("bbar.native.request('spawnChild')")
  assert.ok(alive(descendant))
  spawnSync('taskkill.exe', ['/PID', String(host.pid), '/F'], { windowsHide: true })
  await until(() => !alive(finalInfo.pid) && !alive(descendant), '宿主退出后进程树回收')
  check('宿主意外退出后 Node.js 及其子进程全部回收；NODE_OPTIONS 不注入后台')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) {
    try { report.sessions = await main.invoke('get_sessions'); report.screen = await main.evaluate('document.body.innerText'); console.error(report.screen) } catch {}
  }
}
finally {
  for (const client of clients) client.socket.close()
  spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true })
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`报告：${join(root, 'report.json')}`)
}
