import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { cp, mkdir, readFile, writeFile, access } from 'node:fs/promises'
import { DatabaseSync } from 'node:sqlite'
import { resolve, join } from 'node:path'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const baseline = process.argv.includes('--baseline')
const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/plugin-opening/${baseline ? 'before' : 'after'}-${Date.now()}`), data = join(root, 'data'), fixture = join(root, 'plugin')
await mkdir(data, { recursive: true })
const installed = new DatabaseSync(join(process.env.APPDATA, 'dev.bbar.desktop/bbar.db'), { readOnly: true })
const record = installed.prepare('SELECT root,manifest FROM plugins WHERE id=?').get('dev.bbar.file-search'); installed.close()
assert.ok(record, '需要已安装的本地搜索测试插件')
await cp(record.root, fixture, { recursive: true })
const manifest = JSON.parse(record.manifest)
await writeFile(join(fixture, 'app.js'), await readFile(join(fixture, 'app.js'), 'utf8') + `\nwindow.openingMarks=[];bbar.onEnter(()=>requestAnimationFrame(()=>requestAnimationFrame(()=>openingMarks.push({at:Date.now(),height:innerHeight,type:window.__BBAR_WINDOW_TYPE__}))));\n`)
const probeRoot = join(root, 'probe')
await mkdir(probeRoot)
const probeManifest = { schemaVersion: 2, id: 'test.opening-height', name: '窗口高度测试', version: '1.0.0', engines: { bbar: '>=0.1.0-alpha.49, <1.0.0', api: '2' }, main: 'index.html', features: [{ code: 'probe', title: '高度测试', instructions: [{ id: 'open', label: '高度测试', trigger: { type: 'command' } }] }] }
await writeFile(join(probeRoot, 'bbar.json'), JSON.stringify(probeManifest))
await writeFile(join(probeRoot, 'index.html'), '<html><body><p>窗口高度测试</p><script src="app.js"></script></body></html>')
await writeFile(join(probeRoot, 'app.js'), `bbar.onReady(async()=>{await new Promise(r=>setTimeout(r,180));await bbar.setHeight(480)});`)
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, record.manifest, fixture, 1, 'package')
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(probeManifest.id, JSON.stringify(probeManifest), probeRoot, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } })); db.close()
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = '', main
host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
const connections = [], observers = []
const report = { build, baseline, samples: [], startedAt: new Date().toISOString() }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const c = await connect(target); connections.push(c); return c }
const sessions = () => main.invoke('get_sessions')
const settings = autoDetach => main.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { autoDetach, terminateOnExit: false, runAtStartup: false, allowSearchPush: false } })
async function show() {
  const r = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', 'show-main', '-FunctionKey', '10'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(r.status, 0, r.stderr)
  await until(() => main.evaluate('!!document.querySelector(".search-field input") && !document.querySelector(".search-field input").disabled'), '搜索框可用')
}
async function open(name, expected) {
  await show()
  await until(() => main.evaluate(`(()=>{const tag=document.querySelector('.text-tag, .path-tag');if(tag)tag.click();return !tag && !document.querySelector('.search-field input').disabled})()`), '搜索上下文清空')
  await main.evaluate(`document.querySelector('.clear-button')?.click();document.querySelector('[aria-label="清除附件"]')?.click()`)
  await main.evaluate(`(()=>{const i=document.querySelector('.search-field input');i.value='';i.dispatchEvent(new Event('input',{bubbles:true}));})()`)
  await main.evaluate(`(()=>{const i=document.querySelector('.search-field input');i.value='find';i.dispatchEvent(new Event('input',{bubbles:true}));})()`)
  const selector = `Array.from(document.querySelectorAll('.command-activate')).find(b=>b.textContent.includes('find')&&!b.disabled&&b.getAttribute('aria-disabled')!=='true')`
  await until(() => main.evaluate(`!!(${selector})`), '本地搜索结果')
  const ready = join(root, name + '.ready'), stop = join(root, name + '.stop'), log = join(root, name + '.json')
  const observer = spawn('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/observe-plugin-opening.ps1'), '-ProcessId', String(host.pid), '-ReadyPath', ready, '-StopPath', stop, '-OutputPath', log], { windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] })
  observers.push(observer)
  let errors = ''; observer.stderr.on('data', b => errors += b)
  await until(async () => { try { await access(ready); return true } catch (e) { if (e.code !== 'ENOENT') throw e; return false } }, '窗口观察器就绪')
  const started = await main.evaluate(`(()=>{const t=Date.now();(${selector}).click();return t})()`)
  const session = await until(async () => (await sessions()).find(p => p.session.id === manifest.id && p.lifecycle === expected && p.runtime.state === 'ready'), '插件可见就绪')
  const page = await connection(await until(async () => (await discover()).find(t => t.url.includes(session.session.token.slice(7))), '插件页面'))
  const mark = await until(() => page.evaluate(`openingMarks.find(m=>m.at>=${started}&&m.type==='${expected === 'foreground' ? 'main' : expected}')`), '插件首帧')
  const shell = expected === 'foreground' ? main : await connection(await until(async () => (await discover()).find(t => t.url.includes('window=plugin')), '独立窗口壳'))
  const geometry = await shell.evaluate('({height:innerHeight,width:innerWidth})')
  if(expected === 'detached') await until(async () => (await sessions()).find(p => p.session.token === session.session.token)?.visible, '独立窗口已呈现')
  await pause(40) // Give the independent 10ms native sampler its final observation.
  await writeFile(stop, '')
  await until(() => observer.exitCode !== null, '观察器结束')
  assert.equal(observer.exitCode, 0, errors)
  const frames = JSON.parse((await readFile(log, 'utf8')).replace(/^\uFEFF/, ''))
  const hidden = frames.find(f => f.At >= started && f.Windows.some(w => w.Title === 'bBar' && !w.Visible))
  const visible = frames.find(f => f.At >= started && f.Windows.some(w => w.Title !== 'bBar' && w.Visible))
  const sample = { name, started, paintMs: mark.at - started, hideMs: hidden ? hidden.At - started : null, visibleMs: visible ? visible.At - started : null, firstVisibleHeight: visible?.Windows.find(w => w.Title !== 'bBar' && w.Visible)?.Height, ...geometry, contentHeight: mark.height }
  report.samples.push(sample); console.log(JSON.stringify(sample))
  if (!baseline) { assert.equal(geometry.height, 600); assert.equal(mark.height, expected === 'detached' ? 544 : 536); if (expected === 'detached') assert.equal(sample.firstVisibleHeight, 600) }
  await writeFile(join(root, name + '.png'), Buffer.from((await shell.send('Page.captureScreenshot')).data, 'base64'))
  return { session: session.session, page, shell }
}
try {
  main = await connection(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('window=') && !t.url.includes('bbar-plugin.')), '主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '宿主就绪')
  await settings(true)
  for (let i = 0; i < 3; i++) {
    const { session } = await open(`cold-${i}`, 'detached')
    await main.invoke('session_action', { token: session.token, action: 'close' })
  }
  await settings(false)
  const attached = await open('attached', 'foreground')
  await main.invoke('session_action', { token: attached.session.token, action: 'back' })
  await until(() => main.evaluate('!!document.querySelector(".launcher-body")'), '返回首页')
  await settings(true)
  const resumed = await open('resume', 'detached')
  assert.equal(resumed.session.token, attached.session.token)
  if (!baseline) {
    await assert.rejects(() => main.invoke('plugin_window_ready'))
    await assert.rejects(() => resumed.page.invoke('plugin_window_ready'))
    await resumed.page.evaluate('window.retainedValue = "retained";bbar.setHeight(480)')
    const reopen = await main.invoke('execute_command', { id: `plugin:${manifest.id}:search:open`, query: '' })
    assert.equal(reopen.plugin.token, resumed.session.token)
    assert.equal(await resumed.page.evaluate('retainedValue'), 'retained')
    assert.equal(await resumed.shell.evaluate('innerHeight'), 480)
    await main.invoke('session_action', { token: resumed.session.token, action: 'close' })
    await settings(false)
    const manual = await open('manual-source', 'foreground')
    const detached = await main.invoke('detach_session', { token: manual.session.token })
    await until(async () => (await sessions()).find(p => p.session.token === detached.token)?.visible, '手动分离呈现')
    const manualShell = await connection(await until(async () => (await discover()).find(t => t.url.includes('window=plugin')), '手动分离操作栏'))
    assert.equal(await manualShell.evaluate('innerHeight'), 600)
    await main.invoke('session_action', { token: detached.token, action: 'close' })
    await main.invoke('set_plugin_runtime_settings', { id: probeManifest.id, settings: { autoDetach: true } })
    const ready = join(root, 'probe.ready'), stop = join(root, 'probe.stop'), log = join(root, 'probe-windows.json')
    const observer = spawn('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/observe-plugin-opening.ps1'), '-ProcessId', String(host.pid), '-ReadyPath', ready, '-StopPath', stop, '-OutputPath', log], { windowsHide: true, stdio: 'ignore' }); observers.push(observer)
    await until(async () => { try { await access(ready); return true } catch { return false } }, '高度观察器')
    const custom = await main.invoke('execute_command', { id: 'plugin:test.opening-height:probe:open', query: '' })
    await until(async () => (await sessions()).find(p => p.session.token === custom.plugin.token)?.visible, '延迟初始化窗口')
    await pause(40); await writeFile(stop, ''); await until(() => observer.exitCode !== null, '高度观察结束')
    const states = JSON.parse((await readFile(log, 'utf8')).replace(/^\uFEFF/, ''))
    const heights = states.flatMap(s => s.Windows.filter(w => w.Title.includes(' · ') && w.Visible).map(w => w.Height))
    assert.ok(heights.length); assert.deepEqual([...new Set(heights)], [480])
    await main.invoke('session_action', { token: custom.plugin.token, action: 'close' })
    await writeFile(join(probeRoot, 'app.js'), `bbar.onReady(()=>{throw new Error('opening-test-failure')});`)
    const failed = await main.invoke('execute_command', { id: 'plugin:test.opening-height:probe:open', query: '' })
    await until(async () => (await sessions()).find(p => p.session.token === failed.plugin.token && p.visible && p.runtime.state === 'failed'), '初始化失败仍显示可操作窗口')
    const failedShell = await connection(await until(async () => (await discover()).find(t => t.url.includes('window=plugin')), '故障操作栏'))
    await until(() => failedShell.evaluate('document.body.innerText.includes("重新加载")'), '故障页重试按钮')
    await main.invoke('session_action', { token: failed.plugin.token, action: 'close' })
    report.regressions = ['现有窗口复用并保留用户尺寸', '手动分离保持尺寸', '延迟 setHeight 在首次显示前生效', '初始化失败窗口仍可操作', '窗口就绪接口拒绝主页面和插件页面']
  }
  report.status = 'passed'
} catch (e) { report.status = 'failed'; report.error = e.stack; if(main) { report.ui=await main.evaluate('document.body.innerText'); await writeFile(join(root,'failure.png'),Buffer.from((await main.send('Page.captureScreenshot')).data,'base64')); } console.error(e); process.exitCode = 1 }
finally {
  connections.forEach(c => c.socket.close())
  for (const p of [host, ...observers]) if (p.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(p.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  await writeFile(join(root, 'host.log'), output)
  await writeFile(`artifacts/plugin-opening/${baseline ? 'before' : 'after'}.txt`, root)
  console.log(`结果：${join(root, 'report.json')}`)
}
