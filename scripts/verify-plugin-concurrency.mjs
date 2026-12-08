import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { access, mkdir, readFile, writeFile } from 'node:fs/promises'
import { DatabaseSync } from 'node:sqlite'
import { join, resolve } from 'node:path'
import { connect, targets, until } from './lib/webview-test.mjs'

const buildDir = resolve('debug-review')
const build = JSON.parse(await readFile(join(buildDir, 'build.json'), 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
assert.equal(build.profile, 'debug')
assert.ok(build.features.includes('acceptance-tests'))
const executable = join(buildDir, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/plugin-concurrency/${Date.now()}`)
const data = join(root, 'data'), fixture = join(root, 'plugin'), gates = join(data, '.acceptance')
await mkdir(gates, { recursive: true }); await mkdir(fixture)
const manifest = {
  schemaVersion: 2, id: 'test.concurrency', name: '插件并发回归', version: '1.0.0',
  engines: { bbar: '>=0.1.9', api: '2' }, main: 'index.html', permissions: [],
  features: [{ code: 'probe', title: '插件并发回归', instructions: [{ id: 'open', label: '插件并发回归', trigger: { type: 'command' } }] }],
}
await writeFile(join(fixture, 'bbar.json'), JSON.stringify(manifest))
await writeFile(join(fixture, 'index.html'), '<html><body>插件并发回归</body></html>')
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = ''
host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
const connections = [], report = { build, checks: [], startedAt: new Date().toISOString() }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const exists = async path => { try { await access(path); return true } catch (e) { if (e.code !== 'ENOENT') throw e; return false } }
const observed = promise => promise.then(value => ({ value }), error => ({ error: error.message }))
try {
  const main = await connect(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('bbar-plugin.') && !t.url.includes('window=')), '测试主页面'))
  connections.push(main)
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '宿主就绪')
  await main.invoke('get_snapshot')
  await writeFile(join(gates, 'concurrency.json'), JSON.stringify({ phase: 'plugin-open', pluginId: manifest.id }))
  const opening = observed(main.invoke('execute_command', { id: `plugin:${manifest.id}:probe:open`, query: '' }))
  await until(() => exists(join(gates, 'concurrency.reached')), '建窗持锁检查点')
  const settings = observed(main.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { runAtStartup: true } }))
  await until(() => exists(join(gates, 'concurrency.settings-entered')), '设置请求进入锁等待')
  await writeFile(join(gates, 'concurrency.release'), '')
  const [opened, saved] = await Promise.all([opening, settings])
  assert.equal(opened.error, undefined, opened.error)
  assert.equal(saved.error, undefined, saved.error)
  assert.equal(saved.value.runAtStartup, true)
  await until(async () => (await main.invoke('get_session', { token: opened.value.plugin.token })).runtime.state === 'ready', '插件就绪')
  await main.invoke('get_snapshot')
  report.checks.push('插件持锁建窗与运行设置交错执行均完成，插件就绪且宿主继续响应')
  report.status = 'passed'
  console.log(`PASS ${report.checks.at(-1)}`)
} catch (error) {
  report.status = 'failed'; report.error = error.stack; process.exitCode = 1; console.error(error)
} finally {
  connections.forEach(c => c.socket.close())
  if (host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  await writeFile(join(root, 'host.log'), output)
  console.log(`报告：${join(root, 'report.json')}`)
}
