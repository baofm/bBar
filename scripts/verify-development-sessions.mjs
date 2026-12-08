import assert from 'node:assert/strict'
import { access, cp, mkdir, readFile, writeFile } from 'node:fs/promises'
import { spawn, spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { arch, release } from 'node:os'
import { join, resolve, toNamespacedPath } from 'node:path'
import { openPluginManager, connect, targets, until } from './lib/webview-test.mjs'

const buildRoot = resolve('debug-review')
const build = JSON.parse(await readFile(join(buildRoot, 'build.json'), 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = join(buildRoot, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const nativeTemplate = process.env.BBAR_NATIVE_TEMPLATE || process.argv[2]
assert.ok(nativeTemplate, 'Pass a verified native template plugin directory, or set BBAR_NATIVE_TEMPLATE')
const template = resolve(nativeTemplate)
const nativeManifest = JSON.parse(await readFile(join(template, 'bbar.json'), 'utf8'))
await access(join(template, nativeManifest.native.executable))

const root = resolve(`artifacts/development-sessions/run-${Date.now()}`)
const data = join(root, 'data')
await mkdir(data, { recursive: true })
const target = { id: 'test.bbar.development-target', name: '多页重载目标', code: 'edit', directory: join(root, 'target-source') }
const survivor = { id: 'test.bbar.development-survivor', name: '保全编辑器', code: 'edit', directory: join(root, 'survivor-source') }
const other = { id: 'test.bbar.development-other-native', name: '保全原生程序', code: 'native', directory: join(root, 'other-native-source') }
const probeManifest = JSON.parse(await readFile('tests/fixtures/window-probe/bbar.json', 'utf8'))
for (const source of [target, survivor]) {
  await cp('tests/fixtures/window-probe', source.directory, { recursive: true })
  source.manifest = {
    ...probeManifest, id: source.id, name: source.name,
    permissions: source === target ? ['storage:plugin', 'files:binary', 'native:run'] : ['storage:plugin'],
    features: [{ code: source.code, title: source.name, commands: [source.id], matches: source === target ? [{ type: 'files' }] : [] }],
    data: { version: 1 },
    ...(source === target ? { native: nativeManifest.native } : {}),
  }
  await writeFile(join(source.directory, 'bbar.json'), JSON.stringify(source.manifest))
}
await cp(join(template, 'native'), join(target.directory, 'native'), { recursive: true })
await cp(template, other.directory, { recursive: true })
other.manifest = { ...nativeManifest, id: other.id, name: other.name, features: [{ code: other.code, title: other.name, commands: [other.id], matches: [] }] }
await writeFile(join(other.directory, 'bbar.json'), JSON.stringify(other.manifest))
const probeScript = await readFile(join(target.directory, 'probe.js'), 'utf8')
const changePage = marker => writeFile(join(target.directory, 'probe.js'), `${probeScript}\nwindow.developmentMarker = ${JSON.stringify(marker)};\n`)
await changePage('original')
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec(`CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL); INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: true, launchAtLogin: false }))
db.close()

const report = { build, nativeTemplate: template, dataDir: data, startedAt: new Date().toISOString(), checks: [] }
const connections = []
const nativePids = new Set()
const child = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = '', main
child.stdout.on('data', chunk => { output += chunk })
child.stderr.on('data', chunk => { output += chunk })
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connectionFor = async item => { const connection = await connect(item); connections.push(connection); return connection }
const check = (name, detail) => { report.checks.push({ name, status: 'passed', detail }); console.log(`PASS ${name}`) }
const desktop = (action, args = []) => spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(child.pid), '-Action', action, '-FunctionKey', '10', ...args], { windowsHide: true, encoding: 'utf8' })
const show = async () => { const result = desktop('show-main'); assert.equal(result.status, 0, result.stderr); await main.invoke('set_window_hold', { enabled: true }) }
const selectFile = path => until(() => {
  const result = desktop('select-file', ['-DialogTitle', '选择交给当前插件页面的文件', '-FilePath', path])
  if (result.status === 2) return false
  assert.equal(result.status, 0, result.stderr); return true
}, '真实文件选择')
const alive = pid => { try { process.kill(pid, 0); return true } catch (error) { if (error.code === 'ESRCH') return false; throw error } }
const exists = async path => { try { await access(path); return true } catch (error) { if (error.code === 'ENOENT') return false; throw error } }
const screenshot = async name => { const shot = await main.send('Page.captureScreenshot', { format: 'png' }); await writeFile(join(root, name + '.png'), Buffer.from(shot.data, 'base64')) }

try {
  main = await connectionFor(await until(async () => (await discover()).find(item => item.type === 'page' && !item.url.includes('bbar-plugin')), '隔离review宿主'))
  await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")&&!document.querySelector(".boot-state")'), '主界面')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  report.environment = { platform: process.platform, architecture: arch(), osVersion: release(), webview2: await main.send('Browser.getVersion'), scale: await main.evaluate('devicePixelRatio') }
  await show()
  for (const source of [target, survivor, other]) {
    const choosing = main.invoke('choose_plugin', { kind: 'directory' }); void choosing.catch(() => {})
    await until(() => {
      const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/template-desktop-native.ps1'), '-ProcessId', String(child.pid), '-Action', 'select-folder', '-DialogTitle', '选择包含 bbar.json 的插件目录', '-FolderPath', source.directory], { windowsHide: true, encoding: 'utf8' })
      if (result.status === 2) return false
      assert.equal(result.status, 0, result.stderr); return true
    }, '开发目录选择')
    const preview = await choosing
    assert.equal(preview.plugin.id, source.id); assert.equal(preview.plugin.sourceType, 'directory')
    await main.invoke('install_plugin', { token: preview.token, approvedPermissions: preview.plugin.permissions })
  }
  const sessions = () => main.invoke('get_sessions')
  const nativeStatus = async id => (await main.invoke('get_native_status')).find(item => item.id === id)
  const connectPage = async view => {
    const token = view.session.token
    const connection = await connectionFor(await until(async () => (await discover()).find(item => item.url.includes(token.slice(7))), '插件WebView'))
    await until(() => connection.evaluate('!!window.bbar'), 'SDK加载')
    return { token, view, connection }
  }
  const open = async source => {
    await show()
    await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'), '首页搜索')
    const before = (await sessions()).map(item => item.session.token)
    await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(source.id)};input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
    await until(() => main.evaluate(`[...document.querySelectorAll('.command-activate')].some(button=>button.textContent.includes(${JSON.stringify(source.name)})&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`), '插件搜索结果')
    await main.evaluate(`[...document.querySelectorAll('.command-activate')].find(button=>button.textContent.includes(${JSON.stringify(source.name)})).click()`)
    const view = await until(async () => (await sessions()).find(item => item.session.id === source.id && !before.includes(item.session.token) && item.runtime.state === 'ready'), '插件页面就绪')
    await until(() => main.evaluate(`document.querySelector('.plugin-capsule-name')?.textContent.includes(${JSON.stringify(source.name)})`), '宿主接收附着页')
    const page = await connectPage(view)
    if (source !== other) await until(() => page.connection.evaluate('!!window.windowProbe'), '窗口夹具')
    return page
  }
  const back = async () => {
    await until(() => main.evaluate('!!document.querySelector("[aria-label=返回搜索]:not(:disabled)")'), '返回操作可用')
    await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
    await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'), '返回搜索')
  }
  const detach = async page => {
    await main.evaluate('document.querySelector("[aria-label=分离为独立窗口]").click()')
    page.view = await until(async () => (await sessions()).find(item => item.session.token === page.token && item.session.windowLabel !== 'main'), '真实按钮分离')
    await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'), '分离后主槽恢复搜索')
  }
  const setSubInput = async (page, value) => {
    await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(value)};input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
    await until(async () => (await main.invoke('get_session', { token: page.token })).subInput === value, '子输入已同步')
    page.subInput = value
  }
  const withInput = async slot => {
    const page = await open(target)
    page.file = { path: join(root, `${slot}.txt`), content: `reauthorized-input-${slot}` }
    await writeFile(page.file.path, page.file.content)
    await setSubInput(page, `input-${slot}`)
    const selecting = main.invoke('capture_session_input', { token: page.token, source: 'files' }); void selecting.catch(() => {})
    await selectFile(page.file.path); assert.equal(await selecting, true)
    const handle = await until(() => page.connection.evaluate('window.windowProbe.handles.at(-1)'), '接收真实文件输入')
    page.handle = handle.id
    assert.equal(await page.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(page.handle)}).then(bytes=>new TextDecoder().decode(bytes))`), page.file.content)
    page.identity = await page.connection.evaluate('window.windowProbe.identity')
    await page.connection.evaluate(`document.querySelector('#draft').value=${JSON.stringify('unsaved-' + slot)}`)
    return page
  }
  const startTarget = async page => {
    await page.connection.evaluate('bbar.native.request("echo",{phase:"development"})')
    await page.connection.evaluate('bbar.native.tasks.start("count",{steps:300})')
    const status = await nativeStatus(target.id); assert.equal(status.running, true); nativePids.add(status.pid)
    return status
  }
  const shells = new Map()
  const shellFor = async view => {
    if (view.session.windowLabel === 'main') return main
    return until(async () => {
      for (const item of (await discover()).filter(item => item.url.includes('window=plugin'))) {
        if (!shells.has(item.id)) shells.set(item.id, await connectionFor(item))
        const shell = shells.get(item.id)
        if ((await shell.invoke('get_session')).session.windowLabel === view.session.windowLabel) return shell
      }
      return false
    }, '对应独立窗口的可信操作区')
  }
  const targetWindows = () => {
    const result = desktop('list'); assert.equal(result.status, 0, result.stderr)
    return [JSON.parse(result.stdout)].flat().filter(window => window.Title.includes(target.name)).map(window => window.Handle).sort()
  }
  const otherPage = await open(other)
  await otherPage.connection.evaluate('bbar.native.request("echo",{survivor:true})')
  const otherStatus = await nativeStatus(other.id); nativePids.add(otherStatus.pid)
  const otherPaths = await otherPage.connection.evaluate('bbar.native.request("paths",{})')
  await writeFile(join(otherPaths.data, 'survivor.txt'), 'other-native-file')
  await back()
  const assertOther = async () => {
    const current = await nativeStatus(other.id)
    assert.equal(current.running, true); assert.equal(current.pid, otherStatus.pid); assert.equal(current.generation, otherStatus.generation)
    assert.equal(await readFile(join(otherPaths.data, 'survivor.txt'), 'utf8'), 'other-native-file')
  }
  const one = await withInput('one'); await detach(one)
  const two = await withInput('two'); await detach(two)
  const attached = await withInput('attached')
  await one.connection.evaluate('bbar.storage.set("managed",{saved:true,values:[1,2,3]})')
  const originalStatus = await startTarget(one)
  const paths = await one.connection.evaluate('bbar.native.request("paths",{})')
  await writeFile(join(paths.data, 'data-sentinel.txt'), 'target-native-data')
  await writeFile(join(paths.cache, 'cache-sentinel.txt'), 'target-native-cache')
  const verifyReload = async (oldPages, marker, oldStatus) => {
    const previous = oldPages.map(page => page.token)
    const views = await until(async () => {
      const found = (await sessions()).filter(item => item.session.id === target.id)
      return found.length === oldPages.length && found.every(item => item.runtime.state === 'ready' && !previous.includes(item.session.token)) && found
    }, '目标全部页面重开', 30000)
    assert.deepEqual(views.map(item => item.session.windowLabel).sort(), oldPages.map(page => page.view.session.windowLabel).sort())
    await until(() => !alive(oldStatus.pid), '重载回收旧共享helper')
    assert.equal((await nativeStatus(target.id)).running, false)
    const replacements = []
    for (const old of oldPages) {
      const view = views.find(item => item.session.windowLabel === old.view.session.windowLabel)
      const page = await connectPage(view)
      await until(() => page.connection.evaluate(`window.developmentMarker===${JSON.stringify(marker)}`), '新的程序内容')
      const probe = await page.connection.evaluate('window.windowProbe')
      assert.notEqual(probe.identity, old.identity); assert.equal(probe.entered, 1)
      assert.equal(probe.initial.type, 'files'); assert.equal(probe.initial.payload.length, 1)
      const handle = probe.initial.payload[0]
      assert.notEqual(handle.id, old.handle); assert.equal(view.subInput, old.subInput)
      const shell = await shellFor(view)
      const inputEvidence = { phase: marker, window: view.session.windowLabel, oldToken: old.token, newToken: page.token, expected: old.subInput }
      report.reloadInputs ??= []
      report.reloadInputs.push(inputEvidence)
      try {
        await until(() => shell.evaluate(`document.querySelector('.search-field input')?.value===${JSON.stringify(old.subInput)}`), `重载后宿主输入区显示原有子输入（${view.session.windowLabel}）`)
      } finally {
        inputEvidence.actual = await shell.evaluate('document.querySelector(".search-field input")?.value')
        inputEvidence.stored = (await main.invoke('get_session', { token: page.token })).subInput
      }
      assert.equal(await page.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(handle.id)}).then(bytes=>new TextDecoder().decode(bytes))`), old.file.content)
      assert.equal(await page.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(old.handle)}).then(()=>null,error=>error.code)`), 'PERMISSION_DENIED')
      assert.deepEqual(await page.connection.evaluate('bbar.storage.get("managed")'), { saved: true, values: [1, 2, 3] })
      replacements.push({ ...page, file: old.file, handle: handle.id, subInput: old.subInput, identity: probe.identity })
    }
    await until(async () => !(await discover()).some(item => previous.some(token => item.url.includes(token.slice(7)))), '旧WebView全部销毁')
    await assertOther()
    return replacements
  }
  target.manifest.version = '1.0.1'
  const originalWindows = targetWindows()
  assert.equal(originalWindows.length, 2)
  await writeFile(join(target.directory, 'bbar.json'), JSON.stringify(target.manifest))
  await changePage('manual')
  await main.evaluate('document.querySelector("[aria-label=重载当前插件]").click()')
  let pages = await verifyReload([one, two, attached], 'manual', originalStatus)
  assert.deepEqual(targetWindows(), originalWindows)
  await until(() => main.evaluate('!!document.querySelector("[aria-label=重载当前插件]")'), '重载后附着页操作区')
  await screenshot('manual-reload')
  check('真实手动重载同时更新两个独立页与附着页，原承载位置、子输入与已保存KV保留，文件以新句柄重新授权', { before: [one, two, attached].map(page => ({ token: page.token, window: page.view.session.windowLabel, handle: page.handle })), after: pages.map(page => ({ token: page.token, window: page.view.session.windowLabel, handle: page.handle })), preservedWindowHandles: originalWindows, previousHelper: originalStatus.pid })
  await back()
  pages = pages.filter(page => page.view.session.windowLabel !== 'main')
  await openPluginManager(main)
  await until(() => main.evaluate(`!![...document.querySelectorAll('.plugin-card')].find(card=>card.querySelector('h2')?.textContent===${JSON.stringify(target.name)})`), '目标插件卡片')
  await main.evaluate(`[...document.querySelectorAll('.plugin-card')].find(card=>card.querySelector('h2')?.textContent===${JSON.stringify(target.name)}).querySelectorAll('.plugin-card-actions .button')[0].click()`)
  await until(() => main.evaluate('!!document.querySelector(".plugin-auto-reload input:not(:disabled)")'), '自动重载选项')
  assert.ok(await main.evaluate('document.querySelector(".plugin-development-note").textContent.includes("此插件的所有页面")'))
  await main.evaluate('document.querySelector(".plugin-auto-reload input").click()')
  await until(async () => (await main.invoke('get_snapshot')).plugins.find(item => item.id === target.id).autoReload, '自动重载开启')
  await back()
  const survivorPage = await open(survivor)
  await setSubInput(survivorPage, 'other-plugin-main-input')
  await survivorPage.connection.evaluate('document.querySelector("#draft").value="survivor unsaved draft";bbar.storage.set("survivor",{untouched:true})')
  const survivorIdentity = await survivorPage.connection.evaluate('window.windowProbe.identity')
  const assertSurvivor = async windowLabel => {
    const current = (await sessions()).find(item => item.session.token === survivorPage.token)
    assert.ok(current); assert.equal(current.session.windowLabel, windowLabel); assert.equal(current.subInput, survivorPage.subInput)
    assert.equal(await survivorPage.connection.evaluate('window.windowProbe.identity'), survivorIdentity)
    assert.equal(await survivorPage.connection.evaluate('document.querySelector("#draft").value'), 'survivor unsaved draft')
    assert.deepEqual(await survivorPage.connection.evaluate('bbar.storage.get("survivor")'), { untouched: true })
    await assertOther()
  }
  const automaticStatus = await startTarget(pages[0])
  await changePage('automatic')
  pages = await verifyReload(pages, 'automatic', automaticStatus)
  assert.deepEqual(targetWindows(), originalWindows)
  await assertSurvivor('main')
  assert.equal((await sessions()).filter(item => item.session.windowLabel === 'main').length, 1)
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'), survivorPage.subInput)
  await screenshot('automatic-survivor')
  check('真实目录保存自动重载同插件两个独立页，另一插件附着页的token/DOM/输入/KV及第三插件后台PID/代次保持', { targetTokens: pages.map(page => page.token), survivorToken: survivorPage.token, otherHelper: { pid: otherStatus.pid, generation: otherStatus.generation } })

  await detach(survivorPage)
  const survivorWindow = survivorPage.view.session.windowLabel
  const dataPage = async () => {
    await show(); await openPluginManager(main)
    await until(() => main.evaluate('!!document.querySelector(".sidebar")'), '管理侧栏')
    await main.evaluate(`[...document.querySelectorAll('.sidebar button')].find(button=>button.textContent.includes('数据与备份')).click()`)
    await until(() => main.evaluate(`!![...document.querySelectorAll('.plugin-data-card')].find(card=>card.querySelector('code')?.textContent===${JSON.stringify(target.id)})`), '真实数据管理页面')
  }
  const clearFromUi = async scope => {
    const before = (await sessions()).filter(item => item.session.id === target.id)
    assert.equal(before.length, 2); assert.ok(before.every(item => item.runtime.state === 'ready'))
    const status = await nativeStatus(target.id); assert.equal(status.running, true)
    for (const page of pages) page.connection.socket.close()
    await until(() => pages.every(page => page.connection.socket.readyState === WebSocket.CLOSED), '操作前断开目标测试CDP连接')
    await main.evaluate(`[...document.querySelectorAll('.plugin-data-card')].find(card=>card.querySelector('code')?.textContent===${JSON.stringify(target.id)}).querySelector('[title="选择清理范围"]').click()`)
    await until(() => main.evaluate('!!document.querySelector("dialog[open] input[name=clear-scope]")'), '清理范围确认')
    assert.ok(await main.evaluate('document.querySelector("dialog[open] .modal-description").textContent.includes("所有页面")'))
    await main.evaluate(`document.querySelector('dialog[open] input[value=${scope}]').click()`)
    const attempts = []
    await until(async () => {
      await main.evaluate('document.querySelector("dialog[open] .modal-actions .danger").click()')
      await until(() => main.evaluate('!document.querySelector("dialog[open]")||(!document.querySelector("dialog[open] .danger").disabled&&!!document.querySelector("dialog[open] .plugin-inline-error"))'), '清理结果')
      const error = await main.evaluate('document.querySelector("dialog[open] .plugin-inline-error")?.textContent')
      attempts.push({ at: new Date().toISOString(), error: error || null })
      if (error) {
        assert.equal(scope, 'all'); assert.match(error, /os error 32/)
        assert.equal((await sessions()).some(item => item.session.id === target.id), false)
        await assertSurvivor(survivorWindow)
      }
      return !error
    }, '原数据确认按钮重试系统文件锁清理', 20000)
    assert.equal((await sessions()).some(item => item.session.id === target.id), false)
    await until(() => !alive(status.pid), '清空回收目标helper')
    await until(async () => !(await discover()).some(item => before.some(page => item.url.includes(page.session.token.slice(7)))), '清空销毁目标WebView')
    const overview = (await main.invoke('get_data_overview')).find(item => item.id === target.id)
    assert.equal(overview.installed, true); assert.equal(overview.keys, 0); assert.equal(overview.dataVersion, 1)
    await assertSurvivor(survivorWindow)
    await screenshot('clear-active-' + scope)
    return { scope, closedTokens: before.map(item => item.session.token), stoppedHelper: status.pid, survivorToken: survivorPage.token, survivorWindow, attempts }
  }
  await startTarget(pages[0])
  await dataPage()
  const kvClear = await clearFromUi('kv')
  assert.equal(await readFile(join(paths.data, 'data-sentinel.txt'), 'utf8'), 'target-native-data')
  assert.equal(await readFile(join(paths.cache, 'cache-sentinel.txt'), 'utf8'), 'target-native-cache')
  check('真实数据页清空KV关闭目标活跃双页与helper，保留原生文件及另一插件原页/草稿/KV/后台进程', kvClear)
  await back()
  const clearOne = await open(target); await detach(clearOne)
  const clearTwo = await open(target); await detach(clearTwo)
  pages = [clearOne, clearTwo]
  await clearOne.connection.evaluate('bbar.storage.set("before-delete",{all:true})')
  await startTarget(clearOne)
  assert.deepEqual(await clearOne.connection.evaluate('bbar.native.request("paths",{})'), paths)
  await dataPage()
  const allClear = await clearFromUi('all')
  assert.equal(await exists(join(data, 'plugin-data', target.id)), false)
  assert.equal(await exists(join(data, 'webviews', target.id)), false)
  assert.equal((await main.invoke('get_data_overview')).find(item => item.id === target.id).historySnapshots, 0)
  assert.equal(await readFile(join(target.directory, 'probe.js'), 'utf8'), `${probeScript}\nwindow.developmentMarker = "automatic";\n`)
  check('真实数据页删除全部受管数据时关闭目标活跃双页/helper；系统占用按原按钮重试，目录消失且开发源与其他插件保留', allClear)
  await main.invoke('set_plugin_auto_reload', { id: target.id, enabled: false })
  await main.invoke('session_action', { token: survivorPage.token, action: 'close' })
  await main.invoke('stop_plugin_native', { id: other.id })
  assert.equal((await sessions()).length, 0)
  assert.equal((await main.invoke('get_native_status')).some(item => item.running), false)
  await until(() => [...nativePids].every(pid => !alive(pid)), '全部测试helper退出')
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'; report.error = error.stack || String(error); console.error(report.error); process.exitCode = 1
  if (main) try {
    report.sessions = await main.invoke('get_sessions')
    await writeFile(join(root, 'failure.txt'), await main.evaluate('document.body.innerText'))
    await screenshot('failure')
  } catch (captureError) { report.captureError = captureError.message }
} finally {
  for (const connection of connections) connection.socket.close()
  if (child.exitCode === null && child.signalCode === null) {
    child.kill('SIGKILL')
    await until(() => child.exitCode !== null || child.signalCode !== null, 'review宿主退出')
  }
  report.cleanup = { hostExited: child.exitCode !== null || child.signalCode !== null, remainingNativePids: [...nativePids].filter(alive) }
  if (report.cleanup.remainingNativePids.length) { report.status = 'failed'; process.exitCode = 1 }
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`报告：${join(root, 'report.json')}`)
}
