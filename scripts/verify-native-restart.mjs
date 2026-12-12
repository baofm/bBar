import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { access, cp, mkdir, readFile, rm, writeFile } from 'node:fs/promises'
import { DatabaseSync } from 'node:sqlite'
import { join, resolve } from 'node:path'
import { parseArgs } from 'node:util'
import { connect, connectSettings, targets, until, pause } from './lib/webview-test.mjs'

const { values } = parseArgs({ options: { baseline: { type: 'boolean' }, 'build-dir': { type: 'string', default: 'debug-review' }, 'quicksearch-root': { type: 'string' }, 'service-cycle': { type: 'boolean' } } })
assert.ok(!values['service-cycle'] || (values['quicksearch-root'] && !values.baseline), '--service-cycle 需要真实 QuickSearch，且仅用于修复后验收')
const buildDir = resolve(values['build-dir'])
const build = JSON.parse(await readFile(join(buildDir, 'build.json'), 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
assert.equal(build.profile, 'debug')
assert.ok(build.features.includes('acceptance-tests'), '需要 --review --acceptance-tests 构建')
const executable = join(buildDir, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/native-restart/${values.baseline ? 'before' : 'after'}-${Date.now()}`)
const data = join(root, 'data'), fixture = join(root, 'plugin'), gates = join(data, '.acceptance')
await mkdir(gates, { recursive: true }); await mkdir(fixture)
const manifest = {
  schemaVersion: 2, id: 'test.native-restart', name: '原生重启回归', version: '1.0.0',
  engines: { bbar: '>=0.1.7', api: '2' }, main: 'index.html', permissions: ['native:run'],
  instance: { mode: 'single' }, native: { executable: 'probe.exe', platform: 'windows-x86_64', protocolVersion: 1, background: true },
  features: [{ code: 'probe', title: '原生重启回归', instructions: [{ id: 'open', label: '原生重启回归', trigger: { type: 'command' } }] }]
}
const compiled = spawnSync('rustc', ['--edition=2024', resolve('tests/fixtures/native-restart.rs'), '-o', join(fixture, 'probe.exe')], { windowsHide: true, encoding: 'utf8' })
assert.equal(compiled.status, 0, compiled.stderr)
await writeFile(join(fixture, 'bbar.json'), JSON.stringify(manifest))
await writeFile(join(fixture, 'index.html'), '<html><body>原生进程重启回归</body></html>')
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
let quicksearch
if (values['quicksearch-root']) {
  const source = resolve(values['quicksearch-root']), destination = join(root, 'quicksearch')
  await cp(source, destination, { recursive: true })
  quicksearch = JSON.parse(await readFile(join(destination, 'bbar.json'), 'utf8'))
  assert.equal(quicksearch.id, 'dev.bbar.quicksearch')
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(quicksearch.id, JSON.stringify(quicksearch), destination, 1, 'package')
}
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } })); db.close()
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = '', main, settingsClient, restoreStoppedService = false
host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
const connections = [], report = { build, baseline: !!values.baseline, checks: [], startedAt: new Date().toISOString() }
const connection = async t => { const c = await connect(t); connections.push(c); return c }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const exists = async path => { try { await access(path); return true } catch (e) { if (e.code !== 'ENOENT') throw e; return false } }
const alive = pid => { try { process.kill(pid, 0); return true } catch (e) { if (e.code !== 'ESRCH') throw e; return false } }
const bounded = async (promise, ms = 6000) => {
  let timer
  try { return await Promise.race([promise, new Promise((_, reject) => { timer = setTimeout(() => reject(new Error('响应超时')), ms) })]) }
  finally { clearTimeout(timer) }
}
const observed = promise => promise.then(value => ({ value }), error => ({ error: error.message }))
const serviceState = () => {
  const state = spawnSync('powershell.exe', ['-NoProfile', '-Command', '(Get-Service -Name bBarQuickSearch -ErrorAction Stop).Status.ToString()'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(state.status, 0, state.stderr)
  return state.stdout.trim()
}
async function stopIndexService() {
  if (serviceState() !== 'Stopped') {
    const stopped = spawnSync('sc.exe', ['stop', 'bBarQuickSearch'], { windowsHide: true, encoding: 'utf8' })
    assert.equal(stopped.status, 0, stopped.stderr || stopped.stdout)
    await until(() => serviceState() === 'Stopped', '索引服务停止', 30000)
  }
}
async function open(id = manifest.id, feature = 'probe') {
  const opened = await main.invoke('execute_command', { id: `plugin:${id}:${feature}:open`, query: '' })
  const token = opened.plugin.token
  await until(async () => (await main.invoke('get_session', { token })).runtime.state === 'ready', '插件就绪')
  const page = await connection(await until(async () => (await discover()).find(t => t.url.includes(token.slice(7))), '插件页面'))
  return { token, page }
}
async function stopFromMyPlugins(plugin, id) {
  await main.invoke('session_action', { token: plugin.token, action: 'back' })
  settingsClient = await connectSettings(main, [data, join(process.env.LOCALAPPDATA, build.identifier)], { page: 'plugins' })
  connections.push(settingsClient)
  const label = `停止 ${id === manifest.id ? manifest.name : quicksearch.name} 的原生程序`
  const selector = `Array.from(document.querySelectorAll('button')).find(b=>b.getAttribute('aria-label')===${JSON.stringify(label)})`
  await until(() => settingsClient.evaluate(`!!(${selector}) && !(${selector}).disabled`), '我的插件停止入口')
  await settingsClient.evaluate(`(${selector}).click()`)
  const confirm = `Array.from(document.querySelectorAll('button')).find(b=>b.textContent==='停止整个进程')`
  await until(() => settingsClient.evaluate(`!!(${confirm}) && !(${confirm}).disabled`), '停止确认')
  await settingsClient.evaluate(`(${confirm}).click()`)
  await until(async () => !(await main.invoke('get_native_status')).find(p => p.id === id)?.running, '辅助进程已停止')
  await until(() => settingsClient.evaluate(`!(${confirm})`), '停止确认关闭')
}
try {
  main = await connection(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('bbar-plugin.') && !t.url.includes('window=')), '测试主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '宿主就绪')
  await main.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { autoDetach: false } })
  let plugin = await open()
  const first = await plugin.page.evaluate('bbar.native.request("probe",{})')
  assert.ok(Number(first.parentHwnd) > 0); assert.ok(first.dataExists && first.cacheExists)
  await stopFromMyPlugins(plugin, manifest.id)
  assert.equal(alive(first.pid), false)
  check('我的插件停止按钮结束辅助进程', { pid: first.pid })
  plugin = await open()
  await writeFile(join(gates, 'native-start.json'), JSON.stringify({ pluginId: manifest.id }))
  const starting = observed(bounded(plugin.page.evaluate('bbar.native.request("probe",{})')))
  await until(() => exists(join(gates, 'native-start.reached')), '启动持锁探针')
  const status = observed(bounded(main.invoke('get_native_status')))
  await until(() => exists(join(gates, 'native-start.status-entered')), '界面线程进入状态查询')
  const began = performance.now()
  await writeFile(join(gates, 'native-start.release'), '')
  const [startResult, statusResult] = await Promise.all([starting, status])
  report.contention = { startResult, statusResult, durationMs: performance.now() - began }
  if (values.baseline) {
    assert.equal(startResult.error, '响应超时'); assert.equal(statusResult.error, '响应超时')
    const snapshot = await observed(bounded(main.invoke('get_snapshot'), 1000))
    assert.equal(snapshot.error, '响应超时')
    check('旧实现确定性复现：辅助进程重启、界面状态与宿主快照同时无响应', report.contention)
    report.status = 'reproduced'
  } else {
    assert.equal(startResult.error, undefined, startResult.error); assert.equal(statusResult.error, undefined, statusResult.error)
    assert.equal(startResult.value.parentHwnd, first.parentHwnd)
    await main.invoke('get_snapshot')
    check('相同持锁/界面交错下重启和状态查询均完成', report.contention)
    for (const name of ['native-start.reached', 'native-start.release', 'native-start.status-entered']) await rm(join(gates, name))
    for (let i = 0; i < 20; i++) {
      await main.invoke('stop_plugin_native', { id: manifest.id })
      const [probes, statuses] = await bounded(Promise.all([
        plugin.page.evaluate('Promise.all(Array.from({length:8},()=>bbar.native.request("probe",{})))'),
        main.evaluate('Promise.all(Array.from({length:8},()=>window.__TAURI_INTERNALS__.invoke("get_native_status")))'),
        main.invoke('get_snapshot')
      ]))
      assert.equal(new Set(probes.map(p => p.pid)).size, 1)
      assert.ok(probes.every(p => p.parentHwnd === first.parentHwnd && p.dataExists && p.cacheExists))
      assert.equal(statuses.length, 8)
    }
    check('20轮停止/并发重启及状态刷新，每轮8个请求只启动一个进程')
    const beforeKill = await plugin.page.evaluate('bbar.native.request("probe",{})')
    const killed = spawnSync('taskkill.exe', ['/PID', String(beforeKill.pid), '/F'], { windowsHide: true, encoding: 'utf8' })
    assert.equal(killed.status, 0, killed.stderr)
    await until(async () => !(await main.invoke('get_native_status')).find(p => p.id === manifest.id)?.running, '异常退出被识别')
    const afterKill = await plugin.page.evaluate('bbar.native.request("probe",{})')
    assert.notEqual(afterKill.pid, beforeKill.pid)
    check('外部强制结束辅助进程后可重启', { before: beforeKill.pid, after: afterKill.pid })
    await plugin.page.evaluate('window.pendingResult=null;bbar.native.request("pending",{}).then(()=>pendingResult="unexpected",e=>pendingResult=e.code);void 0')
    await pause(100)
    await main.invoke('stop_plugin_native', { id: manifest.id })
    const error = await until(() => plugin.page.evaluate('pendingResult'), '在途请求结束')
    assert.equal(error, 'NATIVE_ERROR')
    await main.invoke('session_action', { token: plugin.token, action: 'close' })
    plugin = await open()
    assert.ok((await plugin.page.evaluate('bbar.native.request("probe",{})')).pid)
    check('停止取消在途请求，关闭页面再进入可重新连接')
    await main.invoke('session_action', { token: plugin.token, action: 'close' })
    await main.invoke('stop_plugin_native', { id: manifest.id })
    if (quicksearch) {
      await main.invoke('set_plugin_runtime_settings', { id: quicksearch.id, settings: { autoDetach: false } })
      for (let i = 0; i < 5; i++) {
        const qs = await open(quicksearch.id, 'quicksearch')
        await until(() => qs.page.evaluate('!!document.querySelector("#serviceSetup")?.open'), 'QuickSearch 停止服务提醒')
        await qs.page.evaluate('document.querySelector("#serviceSetupCancel").click()')
        const serviceStatus = await qs.page.evaluate('bbar.native.request("status",{})')
        report.quicksearchStatus = serviceStatus
        await stopFromMyPlugins(qs, quicksearch.id)
      }
      check('真实 QuickSearch：5轮我的插件停止→重新进入，自动启动桥接并提醒启动服务')
      if (values['service-cycle']) {
        assert.equal(serviceState(), 'Stopped', '服务循环要求初始服务已停止，避免打断正在使用的索引服务')
        restoreStoppedService = true
        for (let i = 0; i < 3; i++) {
          const qs = await open(quicksearch.id, 'quicksearch')
          await until(() => qs.page.evaluate('document.querySelector("#serviceSetup").open'), '服务启动确认')
          await qs.page.evaluate('document.querySelector("#serviceSetupConfirm").click()')
          await until(() => serviceState() === 'Running', '页面确认启动索引服务', 30000)
          await until(() => qs.page.evaluate('document.querySelector("#serviceStop").disabled===false'), '索引服务已连接', 30000)
          await stopFromMyPlugins(qs, quicksearch.id)
          assert.equal(serviceState(), 'Running', '停止插件桥接不应结束 Windows 索引服务')
          await stopIndexService()
          const reopened = await open(quicksearch.id, 'quicksearch')
          await until(() => reopened.page.evaluate('document.querySelector("#serviceSetup").open'), '停止服务后重进提醒')
          await reopened.page.evaluate('document.querySelector("#serviceSetupCancel").click()')
          await main.invoke('get_snapshot')
          await stopFromMyPlugins(reopened, quicksearch.id)
        }
        check('3轮真实服务循环：页面确认启动→我的插件停止桥接（服务仍运行）→SCM停止服务→重进提醒且宿主响应')
      }
    }
    report.status = 'passed'
  }
} catch (e) { report.status = 'failed'; report.error = e.stack; console.error(e); process.exitCode = 1 }
finally {
  connections.forEach(c => c.socket.close())
  if (host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  if (restoreStoppedService) {
    try { await stopIndexService(); report.serviceRestored = 'Stopped' }
    catch (error) { report.serviceRestoreError = error.message; report.status = 'failed'; process.exitCode = 1 }
  }
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2)); await writeFile(join(root, 'host.log'), output)
  console.log(`结果：${join(root, 'report.json')}`)
}
