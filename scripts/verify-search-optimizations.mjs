import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { cp, mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { reviewBuild } from './lib/test-host.mjs'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const { build, executable } = await reviewBuild()
const root = resolve(`artifacts/search-optimizations/${Date.now()}`)
const data = join(root, 'data'), plugin = join(root, 'plugin')
await mkdir(data, { recursive: true })
await cp('tests/fixtures/ui-probe', plugin, { recursive: true })
const manifest = JSON.parse(await readFile(join(plugin, 'bbar.json'), 'utf8'))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES(\'bundled-seeded\',\'1\')')
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), plugin, 1, 'directory')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()

const source = `(() => {
  const original = window.fetch;
  window.__probeCalls = [];
  window.__probeHandlers = {};
  window.fetch = function(url, options) {
    if (String(url).includes('ipc.localhost') && typeof options?.body === 'string') {
      const command = decodeURIComponent(new URL(String(url)).pathname.slice(1));
      const args = JSON.parse(options.body);
      window.__probeCalls.push(command === 'management_request' ? args.command : command);
      if (command === 'plugin:event|listen') window.__probeHandlers[args.event] = args.handler;
    }
    return original.call(this, url, options);
  };
})()`
const report = { build, checks: [] }, clients = []
let output = ''
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
host.stdout.on('data', chunk => { output += chunk })
host.stderr.on('data', chunk => { output += chunk })
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const clientFor = async predicate => {
  const client = await connect(await until(async () => (await discover()).find(predicate), 'WebView'))
  clients.push(client)
  return client
}
const check = name => { report.checks.push(name); console.log(`PASS ${name}`) }
try {
  const main = await clientFor(target => target.url === 'http://tauri.localhost/')
  await until(() => main.evaluate('!!document.querySelector(".launcher-body") && !document.querySelector(".boot-state")'), 'launcher ready')
  await main.evaluate(source)
  const snapshot = await main.invoke('get_snapshot')
  assert.equal(snapshot.hasSearchProviders, false)
  await pause(150)
  await main.evaluate(`window.__probeCalls=[]; const input=document.querySelector('.search-field input'); input.value='jm'; input.dispatchEvent(new Event('input',{bubbles:true}))`)
  const tile = `[...document.querySelectorAll('.command-activate')].find(button=>button.textContent.includes('界面验收'))`
  await until(() => main.evaluate(`!!(${tile}) && document.querySelector('#command-results')?.getAttribute('aria-busy')==='false'`), 'pinyin result')
  const calls = await main.evaluate('window.__probeCalls')
  assert.equal(calls.filter(name => name === 'cancel_dynamic_search').length, 0)
  assert.equal(calls.filter(name => name === 'get_dynamic_results').length, 0)
  check('拼音搜索命中；无动态提供者时不请求结果或发送取消 IPC')

  const id = `plugin:${manifest.id}:main:open`
  const icon = 'data:image/svg+xml;base64,' + Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>').toString('base64')
  await main.evaluate(`window.__internal_unstable_listeners_function_id__({event:'app-icons-changed',payload:${JSON.stringify({ [id]: icon })}},Object.getOwnPropertyNames(window.__internal_unstable_listeners_object_id__['app-icons-changed']))`)
  await until(() => main.evaluate(`(${tile})?.querySelector('img')?.src===${JSON.stringify(icon)}`), 'hydrated tile icon')
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'), 'jm')
  check('浅层响应式下已渲染的图标即时更新，并保留查询')

  const session = await main.invoke('open_settings', { destination: { page: 'running' } })
  const settings = await clientFor(target => target.url.includes(session.token.slice(7)))
  await until(() => settings.evaluate('!!document.querySelector(".running-page")'), 'running page')
  await settings.evaluate(source)
  await settings.evaluate(`window.__visibility=[];bbar.onShow(()=>window.__visibility.push('show'));bbar.onHide(()=>window.__visibility.push('hide'))`)
  await until(() => settings.evaluate('window.__probeCalls.includes("get_sessions")'), 'visible polling')
  await main.invoke('hide_window')
  await pause(300)
  const hidden = await settings.evaluate('window.__probeCalls.filter(name=>name==="get_sessions").length')
  await pause(2400)
  assert.equal(await settings.evaluate('window.__probeCalls.filter(name=>name==="get_sessions").length'), hidden)
  await main.invoke('open_settings', { destination: { page: 'running' } })
  const shown = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', 'show-main', '-FunctionKey', '10'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(shown.status, 0, shown.stderr)
  await until(async () => await settings.evaluate('window.__probeCalls.filter(name=>name==="get_sessions").length') > hidden, 'resumed polling')
  check('运行中页面隐藏停止查询，重新显示恢复刷新')
  report.passed = true
} catch (error) {
  report.passed = false
  report.error = error.stack
  report.page = await clients[0]?.evaluate('({text:document.body.innerText,calls:window.__probeCalls,handlers:window.__probeHandlers})').catch(() => undefined)
  report.settings = await clients[1]?.evaluate('({hidden:document.hidden,events:window.__visibility,calls:window.__probeCalls,text:document.body.innerText})').catch(() => undefined)
  process.exitCode = 1
  console.error(error)
} finally {
  clients.forEach(client => client.socket.close())
  host.kill()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`报告：${join(root, 'report.json')}`)
}
