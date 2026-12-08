import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile, cp, appendFile } from 'node:fs/promises'
import { spawn, spawnSync } from 'node:child_process'
import { createInterface } from 'node:readline'
import { createServer } from 'node:http'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { join, resolve, toNamespacedPath } from 'node:path'
import { parseArgs } from 'node:util'
import { openPluginManager, connect, targets, until } from './lib/webview-test.mjs'

const { values } = parseArgs({ options: { cycles: { type: 'string', default: '200' } } })
const cycles = Number(values.cycles)
assert.ok(Number.isInteger(cycles) && cycles >= 0 && cycles <= 200)
const buildRoot = resolve('debug-review')
const build = JSON.parse(await readFile(join(buildRoot, 'build.json'), 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
assert.ok(build.features.includes('acceptance-tests'))
const executable = join(buildRoot, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/window-recovery/run-${Date.now()}`)
const data = join(root, 'data')
const acceptance = join(data, '.acceptance')
await mkdir(acceptance, { recursive: true })
const normalize = path => toNamespacedPath(path).toLowerCase()
const requests = new Map()
const finishedRequests = new Map()
const server = createServer((request, response) => {
  const key = request.url
  requests.set(key, response)
  response.on('error', error => { finishedRequests.set(key, { error: error.message, ended: response.writableEnded }) })
  response.once('close', () => {
    requests.delete(key)
    finishedRequests.set(key, { ended: response.writableEnded })
  })
})
await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve) })
const origin = `http://127.0.0.1:${server.address().port}`
const failureId = 'test.bbar.window-failure'
const cycleId = 'test.bbar.resource-cycle'
const survivorId = 'test.bbar.window-survivor'
const seed = new DatabaseSync(join(data, 'bbar.db'))
seed.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
INSERT INTO metadata VALUES('bundled-seeded','1');`)
for (const id of [failureId, cycleId, survivorId]) {
  const fixture = join(root, id)
  await cp('tests/fixtures/window-probe', fixture, { recursive: true })
  const manifest = JSON.parse(await readFile(join(fixture, 'bbar.json'), 'utf8'))
  Object.assign(manifest, { id, name: id, permissions: ['storage:plugin', 'files:binary', `http:${origin}`], features: [{ code: 'edit', title: id, commands: [id], matches: [{ type: 'files' }] }] })
  await writeFile(join(fixture, 'bbar.json'), JSON.stringify(manifest))
  seed.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(id, JSON.stringify(manifest), fixture, 1, 'package')
}
seed.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F11', launchAtLogin: false, hideOnBlur: true }))
seed.close()
await writeFile(join(acceptance, 'observe-sessions.json'), JSON.stringify({ pluginId: cycleId }))
const environmentResult = spawnSync('powershell.exe', ['-NoProfile', '-Command', "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false);$os=Get-CimInstance Win32_OperatingSystem;$hardware=Get-CimInstance Win32_ComputerSystem;$edge=(Get-ChildItem -LiteralPath 'C:\\Program Files (x86)\\Microsoft\\EdgeWebView\\Application' -Directory|Where-Object Name -match '^\\d+\\.'|Sort-Object Name -Descending|Select-Object -First 1).Name;@{os=$os.Caption;version=$os.Version;architecture=$os.OSArchitecture;memoryBytes=$hardware.TotalPhysicalMemory;webview2=$edge}|ConvertTo-Json -Compress"], { windowsHide: true, encoding: 'utf8' })
assert.equal(environmentResult.status, 0, environmentResult.stderr)
const report = { build, executable, dataDir: data, origin, cyclesRequested: cycles, environment: JSON.parse(environmentResult.stdout.replace(/^\uFEFF/, '')), startedAt: new Date().toISOString(), checks: [] }
let output = ''
const child = spawn(executable, ['--background'], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
child.stdout.on('data', chunk => output += chunk)
child.stderr.on('data', chunk => output += chunk)
report.pid = child.pid
const probe = spawn('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/file-lock-probe.ps1'), '-Root', root], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] })
probe.stderr.on('data', chunk => output += chunk)
let probeSerial = 0
const probePending = new Map()
createInterface({ input: probe.stdout }).on('line', line => {
  const value = JSON.parse(line.replace(/^\uFEFF/, ''))
  const pending = probePending.get(value.id)
  assert.ok(pending, 'Unexpected file probe response')
  probePending.delete(value.id); clearTimeout(pending.timer); pending.resolve(value)
})
const exclusiveFile = path => new Promise((resolve, reject) => {
  const id = ++probeSerial
  const timer = setTimeout(() => { probePending.delete(id); reject(new Error('File probe timeout')) }, 10000)
  probePending.set(id, { resolve, reject, timer }); probe.stdin.write(JSON.stringify({ id, path }) + '\n')
})
const connections = new Set()
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const check = (name, detail) => { report.checks.push({ name, status: 'passed', detail }); console.log(`PASS ${name}`) }
async function openConnection(target) {
  const value = await connect(target); connections.add(value)
  value.socket.addEventListener('close', () => connections.delete(value), { once: true })
  return value
}
function nativeWindow(action, args = []) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(child.pid), '-Action', action, '-FunctionKey', '11', ...args], { windowsHide: true, encoding: 'utf8' })
  assert.ok(result.status === 0 || result.status === 2, result.stderr || result.stdout)
  return result
}
let main
async function show() { assert.equal(nativeWindow('show-main').status, 0); await main.invoke('set_window_hold', { enabled: true }) }
async function selectFile(title, path) { await until(() => nativeWindow('select-file', ['-DialogTitle', title, '-FilePath', path]).status === 0, title) }
async function open(id) {
  await show()
  await main.evaluate('document.querySelector("button[aria-label=返回搜索]")?.click()')
  await until(() => main.evaluate('!document.querySelector(".sidebar")'), '返回搜索')
  const previous = (await main.invoke('get_sessions')).map(page => page.session.token)
  await main.evaluate(`(()=>{const field=document.querySelector('.search-field input');field.value=${JSON.stringify(id)};field.dispatchEvent(new Event('input',{bubbles:true}))})()`)
  await until(() => main.evaluate(`[...document.querySelectorAll('.command-activate')].some(button=>button.textContent.includes(${JSON.stringify(id)})&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`), '插件搜索结果')
  await main.evaluate(`[...document.querySelectorAll('.command-activate')].find(button=>button.textContent.includes(${JSON.stringify(id)})).click()`)
  const session = await until(async () => (await main.invoke('get_sessions')).find(page => !previous.includes(page.session.token) && page.runtime.state === 'ready'), '插件就绪')
  const token = session.session.token
  const target = await until(async () => (await discover()).find(target => target.url.includes(token.slice(7))), '插件CDP')
  const connection = await openConnection(target)
  const events = []
  connection.socket.addEventListener('message', event => {
    const message = JSON.parse(event.data)
    if (['Runtime.executionContextDestroyed', 'Runtime.executionContextsCleared', 'Inspector.detached', 'Inspector.targetCrashed'].includes(message.method)) events.push(message)
  })
  await connection.send('Runtime.enable')
  await until(() => connection.evaluate('!!window.windowProbe'), '插件脚本')
  return { token, targetId: target.id, connection, events }
}
async function listenerCounts(connection) {
  const group = 'acceptance-listener-inspection'
  try {
    const fn = await connection.send('Runtime.evaluate', { expression: 'window.__bbarInput', objectGroup: group })
    const fnProperties = await connection.send('Runtime.getProperties', { objectId: fn.result.objectId, ownProperties: true })
    const scopes = fnProperties.internalProperties.find(property => property.name === '[[Scopes]]').value
    const scopeProperties = await connection.send('Runtime.getProperties', { objectId: scopes.objectId, ownProperties: true })
    for (const scope of scopeProperties.result.filter(property => /^\d+$/.test(property.name))) {
      const properties = await connection.send('Runtime.getProperties', { objectId: scope.value.objectId, ownProperties: true })
      const listeners = properties.result.find(property => property.name === 'listeners')
      if (!listeners) continue
      const counted = await connection.send('Runtime.callFunctionOn', { objectId: listeners.value.objectId, functionDeclaration: 'function(){return Object.fromEntries(Object.entries(this).map(([name,set])=>[name,set.size]))}', returnByValue: true })
      assert.ok(counted.result.value.input >= 2)
      return counted.result.value
    }
    throw new Error('SDK listener closure was not inspectable')
  } finally { await connection.send('Runtime.releaseObjectGroup', { objectGroup: group }) }
}
async function resources(id, token) {
  const inspection = await main.invoke('preview_plugin_diagnostics', { id, includeLogs: false })
  await main.invoke('cancel_plugin_diagnostics', { token: inspection.token })
  return inspection.report.pages.find(page => page.token === token).resourceCounts
}
async function prepare(page, label) {
  const file = join(root, `${label}.txt`)
  await writeFile(file, `file-${label}`)
  const selecting = main.invoke('capture_session_input', { token: page.token, source: 'files' }); void selecting.catch(() => {})
  await selectFile('选择交给当前插件页面的文件', file)
  assert.equal(await selecting, true)
  const handle = await until(() => page.connection.evaluate('window.windowProbe.handles.at(-1)?.id'), '文件授权')
  assert.equal(await page.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(handle)}).then(bytes=>new TextDecoder().decode(bytes))`), `file-${label}`)
  assert.equal((await exclusiveFile(file)).available, false)
  await page.connection.evaluate(`window.extraEvents={input:[],theme:[],selection:[]};bbar.onSubInputChange(value=>window.extraEvents.input.push(value));bbar.onThemeChanged(value=>window.extraEvents.theme.push(value));bbar.onInput(value=>window.extraEvents.selection.push(value));window.workAbort=new AbortController();window.httpResults=[];window.httpWork=[bbar.http.request(${JSON.stringify(origin + '/' + label + '/signal')},{timeoutMs:60000,signal:window.workAbort.signal}),bbar.http.request(${JSON.stringify(origin + '/' + label + '/plain')},{timeoutMs:60000})].map(work=>work.then(value=>{window.httpResults.push({ok:true,body:value.body});return value},error=>{window.httpResults.push({ok:false,code:error.code});return {error:error.code}}));void 0`)
  await until(() => requests.has(`/${label}/signal`) && requests.has(`/${label}/plain`), '两个真实HTTP请求到达服务端')
  await main.invoke('set_session_input', { token: page.token, value: label })
  await until(() => page.connection.evaluate(`window.extraEvents.input.at(-1)===${JSON.stringify(label)}`), 'SDK真实订阅收到宿主输入')
  const counts = await listenerCounts(page.connection)
  return { file, handle, label, counts, responses: [`/${label}/signal`, `/${label}/plain`].map(key => ({ key, response: requests.get(key) })) }
}
async function assertPageDestroyed(page) {
  await until(() => page.connection.socket.readyState === WebSocket.CLOSED, '原页面调试连接随WebView关闭')
  await until(async () => !(await discover()).some(target => target.id === page.targetId), '原页面执行环境和订阅所在target已销毁')
  assert.equal(page.events.some(event => event.method === 'Inspector.targetCrashed'), false)
}
async function screenshot(connection, name) { await writeFile(join(root, name + '.png'), Buffer.from((await connection.send('Page.captureScreenshot', { format: 'png' })).data, 'base64')) }
async function key(connection, key) {
  const code = `Key${key}`
  await connection.send('Input.dispatchKeyEvent', { type: 'keyDown', key, code, windowsVirtualKeyCode: key.charCodeAt(0), modifiers: 2 })
  await connection.send('Input.dispatchKeyEvent', { type: 'keyUp', key, code, windowsVirtualKeyCode: key.charCodeAt(0), modifiers: 2 })
}

try {
  main = await openConnection(await until(async () => (await discover()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')), '隔离宿主'))
  await until(() => main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'), '主界面')
  const snapshot = await main.invoke('get_snapshot')
  assert.equal(normalize(snapshot.dataDir), normalize(data)); assert.equal(snapshot.version, build.version)
  assert.equal(snapshot.settings.shortcut, 'Ctrl+Alt+Shift+F11'); assert.equal(snapshot.shortcutError, null)
  report.scale = await main.evaluate('devicePixelRatio')
  for (const phase of ['window-create', 'shell-create', 'reparent']) {
    const page = await open(failureId)
    const allocated = await prepare(page, phase)
    const draft = Array.from({ length: 80 }, (_, index) => `${phase} line ${index}`).join('\n')
    await page.connection.evaluate('document.querySelector("#draft").focus()')
    await page.connection.send('Input.insertText', { text: draft })
    const capture = `(()=>{const field=document.querySelector('#draft');return {text:field.value,start:field.selectionStart,end:field.selectionEnd,direction:field.selectionDirection,fieldScroll:field.scrollTop,pageScroll:scrollY,identity:window.windowProbe.identity,entered:window.windowProbe.entered,left:window.windowProbe.left}})()`
    await page.connection.evaluate('document.querySelector("#draft").setSelectionRange(15,45,"backward");document.querySelector("#draft").scrollTop=180;window.scrollTo(0,80)')
    const before = await page.connection.evaluate(capture)
    assert.deepEqual(await resources(failureId, page.token), { fileHandles: 1, requestReservations: 1 })
    await main.evaluate('document.querySelector("button[aria-label=关闭提示]")?.click()')
    await until(() => main.evaluate('!document.querySelector(".toast-message.error")'), '上一条错误提示退出动画结束')
    await writeFile(join(acceptance, 'window-fault.json'), JSON.stringify({ phase, token: page.token }))
    await main.evaluate('document.querySelector("button[aria-label=分离为独立窗口]").click()')
    const error = await until(() => main.evaluate('document.querySelector(".toast-message.error")?.textContent'), `${phase} 真实错误提示`)
    assert.match(error, phase === 'reparent' ? /页面迁移失败/ : phase === 'shell-create' ? /独立窗口创建失败/ : /main/)
    const session = await main.invoke('get_session', { token: page.token })
    assert.equal(session.session.windowLabel, 'main'); assert.equal(session.runtime.state, 'ready')
    assert.deepEqual(await page.connection.evaluate(capture), before)
    assert.deepEqual(await resources(failureId, page.token), { fileHandles: 1, requestReservations: 1 })
    assert.equal(await page.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(allocated.handle)}).then(bytes=>new TextDecoder().decode(bytes))`), `file-${phase}`)
    assert.deepEqual(await listenerCounts(page.connection), allocated.counts)
    await screenshot(main, `${phase}-error`); await screenshot(page.connection, `${phase}-preserved-page`)
    await page.connection.evaluate('document.querySelector("#draft").focus()')
    await key(page.connection, 'Z'); assert.equal(await page.connection.evaluate('document.querySelector("#draft").value'), '')
    await key(page.connection, 'Y'); assert.equal(await page.connection.evaluate('document.querySelector("#draft").value'), draft)
    await main.invoke('set_session_input', { token: page.token, value: 'after-' + phase })
    await until(() => page.connection.evaluate(`window.extraEvents.input.at(-1)===${JSON.stringify('after-' + phase)}`), '失败后订阅仍可接收管理输入')
    await page.connection.evaluate('bbar.storage.set("after-failure",true)')
    for (const { key, response } of allocated.responses) response.end('completed-' + key)
    const results = await page.connection.evaluate('Promise.all(window.httpWork)')
    assert.deepEqual(results.map(result => result.body), allocated.responses.map(item => 'completed-' + item.key))
    await main.invoke('session_action', { token: page.token, action: 'focus' })
    await main.invoke('detach_session', { token: page.token })
    assert.notEqual((await main.invoke('get_session', { token: page.token })).session.windowLabel, 'main')
    assert.equal(await page.connection.evaluate('window.windowProbe.identity'), before.identity)
    await show(); await openPluginManager(main)
    await until(() => main.evaluate('!!document.querySelector(".sidebar")'), '管理侧栏')
    await main.evaluate(`[...document.querySelectorAll('.sidebar button')].find(button=>button.textContent.includes('运行中的页面')).click()`)
    await until(() => main.evaluate(`!![...document.querySelectorAll('.session-row')].find(row=>row.textContent.includes(${JSON.stringify(failureId)}))`), '失败后重试页可由运行管理定位')
    await main.evaluate(`[...document.querySelectorAll('.session-row')].find(row=>row.textContent.includes(${JSON.stringify(failureId)})).querySelector('button[title=关闭此页面]').click()`)
    await assertPageDestroyed(page)
    assert.equal((await main.invoke('get_sessions')).length, 0)
    await until(async () => (await exclusiveFile(allocated.file)).available, '关闭后实际文件句柄释放')
    await writeFile(join(root, `${phase}.json`), JSON.stringify({ error, token: page.token, before, subscriptions: allocated.counts, httpResults: results, undoRedoPreserved: true, retryAndManagementClose: true }, null, 2))
    check(`${phase} 真实失败保留原页、DOM/撤销栈/选区/滚动/句柄/HTTP/订阅；重试分离与管理关闭可用`, { token: page.token, error })
  }

  const survivor = await open(survivorId)
  await survivor.connection.evaluate('document.querySelector("#draft").value="survivor original draft";window.survivorInputs=[];bbar.onSubInputChange(value=>window.survivorInputs.push(value));bbar.storage.set("survivor",42)')
  const survivorIdentity = await survivor.connection.evaluate('window.windowProbe.identity')
  await main.invoke('detach_session', { token: survivor.token })
  for (let cycle = 1; cycle <= cycles; cycle++) {
    const page = await open(cycleId)
    const allocated = await prepare(page, `cycle-${cycle}`)
    const sessionsBefore = await main.invoke('get_sessions')
    assert.equal(sessionsBefore.filter(item => item.session.windowLabel === 'main').length, 1)
    assert.equal(sessionsBefore.length, 2)
    assert.deepEqual(await resources(cycleId, page.token), { fileHandles: 1, requestReservations: 1 })
    assert.equal(await page.connection.evaluate('window.httpResults.length'), 0)
    await main.invoke('detach_session', { token: page.token })
    assert.equal((await main.invoke('get_sessions')).filter(item => item.session.windowLabel === 'main').length, 0)
    await main.invoke('session_action', { token: page.token, action: 'close' })
    await assertPageDestroyed(page)
    await until(() => allocated.responses.every(item => finishedRequests.has(item.key)), '会话关闭取消两条在途HTTP连接')
    for (const { key, response } of allocated.responses) {
      assert.equal(finishedRequests.get(key).ended, false)
      response.end('late-' + key)
    }
    await until(async () => (await exclusiveFile(allocated.file)).available, '真实文件句柄可独占重开')
    const audit = (await readFile(join(acceptance, 'closed-sessions.jsonl'), 'utf8')).trim().split('\n').map(line => JSON.parse(line))
    assert.equal(audit.length, cycle)
    const closed = audit.at(-1)
    assert.equal(closed.token, page.token); assert.equal(closed.pid, child.pid)
    assert.deepEqual(closed.before, { fileHandles: 1, requestReservations: 1, cancelled: false })
    assert.deepEqual(closed.after, { fileHandles: 0, requestReservations: 0, cancelled: true })
    const remaining = await main.invoke('get_sessions')
    assert.equal(remaining.length, 1); assert.equal(remaining[0].session.token, survivor.token)
    assert.equal(await survivor.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(allocated.handle)}).then(()=>null,error=>error.code)`), 'PERMISSION_DENIED')
    await main.invoke('set_session_input', { token: survivor.token, value: `after-cycle-${cycle}` })
    await until(() => survivor.connection.evaluate(`window.survivorInputs.length===${cycle}`), '另一插件订阅未收到旧页事件')
    assert.equal(await survivor.connection.evaluate('window.windowProbe.identity'), survivorIdentity)
    assert.equal(await survivor.connection.evaluate('document.querySelector("#draft").value'), 'survivor original draft')
    assert.equal(await survivor.connection.evaluate('bbar.storage.get("survivor")'), 42)
    await appendFile(join(root, 'cycles.jsonl'), JSON.stringify({ cycle, token: page.token, hostResources: closed, subscriptionsBefore: allocated.counts, subscriptionsReleasedByContextDestruction: true, targetRemoved: true, cdpCloseEvents: page.events, actualFileReleased: true, cancelledHttpRequests: allocated.responses.map(item => item.key), lateResponsesAttempted: 2, survivorToken: survivor.token }) + '\n')
    if (cycle % 10 === 0) console.log(`Resource cycles ${cycle}/${cycles}`)
  }
  await main.invoke('session_action', { token: survivor.token, action: 'close' })
  await assertPageDestroyed(survivor)
  assert.equal((await main.invoke('get_sessions')).length, 0)
  if (cycles) check('每轮实际授权文件、创建两条HTTP在途请求和SDK订阅后，分离/关闭回收全部资源；另一插件保留且拒绝旧句柄', { cycles, full200: cycles === 200, subscriptionVerification: 'CDP reads SDK closure Set sizes before close; execution target and its WebSocket cease to exist after close', requestsCancelled: cycles * 2 })
  else report.checks.push({ name: '200轮实际资源回收', status: 'not-run', detail: 'Requested --cycles 0' })
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'; report.error = error.stack || String(error)
  console.error(report.error); process.exitCode = 1
} finally {
  for (const connection of connections) connection.socket.close()
  if (child.exitCode === null && child.signalCode === null) {
    assert.equal(child.kill('SIGKILL'), true)
    await until(() => child.exitCode !== null || child.signalCode !== null, '隔离宿主退出')
  }
  probe.stdin.end()
  await until(() => probe.exitCode !== null || probe.signalCode !== null, '文件锁探针退出')
  for (const response of requests.values()) response.destroy()
  await new Promise(resolve => server.close(resolve))
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`Report: ${join(root, 'report.json')}`)
}
