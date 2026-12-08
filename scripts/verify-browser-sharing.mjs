import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile, access, cp } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { createServer } from 'node:http'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const profile = process.argv[2] ?? 'debug'
const smoke = process.argv.includes('--smoke')
const build = JSON.parse(await readFile(`artifacts/browser-sharing/${profile}-build.json`, 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.(review|perf)\d+$/)
assert.equal(createHash('sha256').update(await readFile(build.executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/browser-sharing/${profile}-${Date.now()}`)
const data = join(process.env.APPDATA, build.identifier), local = join(process.env.LOCALAPPDATA, build.identifier)
await assert.rejects(access(data), { code: 'ENOENT' })
await mkdir(data, { recursive: true }); await mkdir(root, { recursive: true })
const acceptance = join(data, '.acceptance'); await mkdir(acceptance)
const ids = Array.from({ length: 5 }, (_, i) => `test.bbar.sharing${i + 1}`)
const fixture = resolve('tests/fixtures/ui-probe')
const template = JSON.parse(await readFile(join(fixture, 'bbar.json'), 'utf8'))
const manifests = ids.map((id, i) => ({ ...template, id, name: `浏览器测试 ${i + 1}`, permissions: [...template.permissions, 'windows:create', ...(i === 4 ? ['browser:control'] : [])], instance: { mode: 'multiple' } }))
const fixtures = []
for (const [i, manifest] of manifests.entries()) {
  const directory = join(root, `plugin-${i + 1}`); await cp(fixture, directory, { recursive: true })
  await writeFile(join(directory, 'probe.js'), `const input=document.querySelector('#input');bbar.onReady(async()=>{if(await bbar.getWindowType()!=='custom')await bbar.configureSubInput({visible:false})});`)
  await writeFile(join(directory, 'bbar.json'), JSON.stringify(manifest)); fixtures.push(directory)
}
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);')
db.prepare('INSERT INTO metadata VALUES(?,?)').run('bundled-seeded', '1')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false }, theme: 'light' }))
for (const [i, manifest] of manifests.entries()) db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixtures[i], 1, 'package')
db.close()
const directories = [data, local]
const report = { build, root, data, local, checks: [], measurements: [], startedAt: new Date().toISOString() }
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
let host, main, settings, output = '', clients = []
const client = async target => { const c = await connect(target); clients.push(c); return c }
const rpc = (command, args = {}) => settings.invoke('management_request', { command, args })
const details = id => rpc('get_plugin_details', { id })
const mode = async (id, browserProcessMode) => rpc('set_plugin_runtime_settings', { id, settings: { ...(await details(id)).runtimeSettings, browserProcessMode } })
const global = sharePluginBrowser => rpc('patch_settings', { change: { sharePluginBrowser } })
const page = async token => {
  const c = await until(async () => {
    const target = (await targets(directories)).find(t => t.url.includes(token.slice(7)))
    if (!target) return
    try { return await client(target) } catch { return undefined }
  }, `connect page ${token}`)
  await until(() => c.evaluate('!!window.bbar'), 'SDK ready'); return c
}
async function open(id) {
  const start = performance.now()
  const result = await main.invoke('execute_command', { id: `plugin:${id}:main:open`, query: '' })
  assert.ok(result.plugin, JSON.stringify(result))
  const token = result.plugin.token, c = await page(token)
  await until(async () => (await main.invoke('get_session', { token })).runtime.state === 'ready', 'plugin ready')
  return { token, page: c, openMs: performance.now() - start }
}
async function close(token) { await main.invoke('session_action', { token, action: 'close' }) }
async function closeAll() {
  for (const s of await main.invoke('get_sessions')) {
    if (ids.includes(s.session.id) && (await main.invoke('get_sessions')).some(p => p.session.token === s.session.token)) await close(s.session.token)
  }
  await until(async () => !(await targets(directories)).some(t => t.url.includes('bbar-plugin.') && !t.url.includes(settingsToken.slice(7))), 'ordinary views closed')
}
let settingsToken
async function start() {
  output = ''
  const env = { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }; delete env.WEBVIEW2_USER_DATA_FOLDER; delete env.BBAR_DATA_DIR
  host = spawn(build.executable, [], { windowsHide: true, env, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
  main = await client(await until(async () => { if (host.exitCode !== null) throw Error(`host exit ${host.exitCode}: ${output}`); return (await targets(directories)).find(t => ['http://tauri.localhost/', 'tauri://localhost/'].includes(t.url)) }, 'main', 40000))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), 'host UI')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  settingsToken = (await main.invoke('open_settings', { destination: { page: 'settings' } })).token
  settings = await page(settingsToken)
  await until(() => settings.evaluate('!!document.querySelector(".sidebar")'), 'settings UI')
  assert.equal((await details(ids[0])).browserRuntime.supported, true)
}
async function stop() {
  clients.forEach(c => c.socket.close()); clients = []
  if (host && host.exitCode === null) {
    spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, encoding: 'utf8' })
    await until(() => host.exitCode !== null || host.signalCode !== null, 'test host exit')
  }
  await writeFile(join(root, `host-${Date.now()}.log`), output)
}
function snapshot() {
  const r = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/settings-process-snapshot.ps1'), '-RootProcessId', String(host.pid)], { windowsHide: true, encoding: 'utf8' })
  assert.equal(r.status, 0, r.stderr); return JSON.parse(r.stdout)
}
const observation = async token => JSON.parse(await until(async () => { try { return await readFile(join(acceptance, `${token}.browser.json`), 'utf8') } catch (e) { if (e.code !== 'ENOENT') throw e } }, 'native Profile observation'))
const fault = async (stage, id) => writeFile(join(acceptance, `browser-${stage}-${id}`), '')
const query = (sql, ...args) => { const db = new DatabaseSync(join(data, 'bbar.db')); try { return db.prepare(sql).all(...args) } finally { db.close() } }
const seedPlugin = i => { const db = new DatabaseSync(join(data, 'bbar.db')); try { db.prepare('INSERT INTO plugins(id,manifest,root,enabled,source_type) VALUES(?,?,?,?,?)').run(ids[i], JSON.stringify(manifests[i]), fixtures[i], 1, 'package') } finally { db.close() } }
const server = createServer((req, res) => { res.setHeader('Content-Type', 'text/html'); res.end('<!doctype html><title>Profile storage probe</title><p id="same-origin">Profile storage probe</p>') })
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
const origin = `http://127.0.0.1:${server.address().port}`
async function navigate(c) { await c.send('Page.navigate', { url: `${origin}/probe` }); await until(() => c.evaluate('!!document.querySelector("#same-origin")'), 'same origin') }
const storage = async (c, value) => c.evaluate(`(async()=>{
  const db=await new Promise((resolve,reject)=>{const r=indexedDB.open('profile-probe',1);r.onupgradeneeded=()=>r.result.createObjectStore('data');r.onsuccess=()=>resolve(r.result);r.onerror=()=>reject(r.error)});
  const value=${JSON.stringify(value ?? null)};
  if(value!==null){localStorage.setItem('profile-key',value);document.cookie='profile_key='+value+'; path=/';await new Promise((resolve,reject)=>{const tx=db.transaction('data','readwrite');tx.objectStore('data').put(value,'key');tx.oncomplete=resolve;tx.onerror=()=>reject(tx.error)})}
  const indexed=await new Promise((resolve,reject)=>{const r=db.transaction('data').objectStore('data').get('key');r.onsuccess=()=>resolve(r.result??null);r.onerror=()=>reject(r.error)});db.close();
  return {local:localStorage.getItem('profile-key'),cookie:document.cookie,indexed};})()`)
try {
  await start()
  report.runtime = await main.send('Browser.getVersion')
  await settings.evaluate(`document.querySelector('[aria-label="插件共享主程序浏览器进程"]').click()`)
  await until(async () => (await details(ids[0])).browserRuntime.global, 'master switch saves through UI')
  await global(false)
  await main.invoke('open_settings', { destination: { page: 'plugins', pluginId: ids[0] } })
  await until(() => settings.evaluate(`!!document.querySelector('[aria-label="运行设置"]:not(:disabled)')`), 'runtime settings UI')
  await settings.evaluate(`document.querySelector('[aria-label="运行设置"]').click()`)
  await until(() => settings.evaluate('document.querySelectorAll(".browser-mode input").length===3'), 'tri-state choices')
  await settings.evaluate('document.querySelector(".browser-mode input[value=shared]").click()')
  await until(async () => (await details(ids[0])).runtimeSettings.browserProcessMode === 'shared', 'explicit UI choice saved')
  await global(true); await global(false)
  await until(() => settings.evaluate('document.querySelector(".browser-mode input[value=shared]").checked'), 'UI choice retained')
  await settings.evaluate('document.querySelector(".browser-mode input[value=inherit]").click()')
  await until(async () => (await details(ids[0])).runtimeSettings.browserProcessMode === 'inherit', 'UI reset to inherit')
  await writeFile(join(root, 'runtime-settings.png'), Buffer.from((await settings.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'))
  check('master switch and per-plugin three-state controls save and refresh through actual UI')
  for (const master of [false, true]) for (const choice of ['inherit', 'shared', 'isolated']) {
    await global(master); await mode(ids[0], choice)
    const a = await open(ids[0]), expected = choice === 'shared' || (choice === 'inherit' && master)
    const d = await details(ids[0]); assert.equal(d.runtimeSettings.browserProcessMode, choice); assert.equal(d.browserRuntime.actualShared, expected)
    assert.equal((await details('bbar.settings')).browserRuntime.actualShared, true)
    if (profile === 'debug') {
      const p = await observation(a.token), h = await observation(settingsToken)
      assert.equal(p.browserPid === h.browserPid, expected); assert.equal(p.name.startsWith('plugin_'), expected)
      if (expected) assert.notEqual(p.name, h.name)
      check(`global=${master}, mode=${choice}`, { ...d.browserRuntime, profile: p })
    } else {
      const browsers = snapshot().processes.filter(p => p.role === 'browser'); assert.equal(browsers.length, expected ? 1 : 2)
      check(`global=${master}, mode=${choice}`, d.browserRuntime)
    }
    await close(a.token)
  }
  await global(true); await mode(ids[0], 'shared'); await mode(ids[1], 'isolated'); await mode(ids[2], 'inherit')
  const count = (await main.invoke('get_sessions')).length
  await global(false)
  assert.equal((await main.invoke('get_sessions')).length, count)
  assert.equal((await details(ids[0])).runtimeSettings.browserProcessMode, 'shared')
  assert.equal((await details(ids[1])).runtimeSettings.browserProcessMode, 'isolated')
  assert.ok((await rpc('get_snapshot')).plugins.filter(p => ids.includes(p.id)).every(p => p.enabled))
  check('global change preserves explicit choices, enabled state and does not launch plugins')
  await mode(ids[0], 'inherit'); await global(true)
  let a = await open(ids[0]); await a.page.evaluate('document.querySelector("#input").value="未保存草稿"')
  await global(false)
  assert.equal((await details(ids[0])).browserRuntime.pending, true)
  assert.equal(await a.page.evaluate('document.querySelector("#input").value'), '未保存草稿')
  const child = await a.page.evaluate('bbar.windows.create({page:"index.html",visible:false,focus:false})')
  await page(child.id)
  await until(async () => (await main.invoke('get_session', { token: child.id })).runtime.state === 'ready', 'child initialized')
  if (profile === 'debug') assert.deepEqual(await observation(child.id), await observation(a.token))
  const second = await open(ids[0])
  assert.equal((await details(ids[0])).browserRuntime.actualShared, true)
  await global(true); assert.equal((await details(ids[0])).browserRuntime.pending, false)
  await main.invoke('session_action', { token: a.token, action: 'focus' })
  await main.invoke('detach_session', { token: a.token })
  await main.invoke('session_action', { token: a.token, action: 'minimize' }); await main.invoke('session_action', { token: a.token, action: 'focus' })
  assert.equal(await a.page.evaluate('document.querySelector("#input").value'), '未保存草稿')
  await global(false); await close(a.token)
  assert.equal((await details(ids[0])).browserRuntime.actualShared, true)
  await close(second.token); a = await open(ids[0]); assert.equal((await details(ids[0])).browserRuntime.actualShared, false)
  check('deferred switch, child/multiple pages, draft retention, detach and minimize')
  await closeAll()
  if (smoke) {
    await mode(ids[0], 'shared'); const before = await open(ids[0])
    const old = query('SELECT profile FROM plugin_webview_profiles WHERE plugin_id=?', ids[0])[0].profile
    await rpc('clear_plugin_data', { id: ids[0], scope: 'cache' })
    assert.ok(!(await main.invoke('get_sessions')).some(s => s.session.token === before.token))
    await open(ids[0])
    const other = await open(ids[1])
    assert.notEqual(query('SELECT profile FROM plugin_webview_profiles WHERE plugin_id=?', ids[0])[0].profile, old)
    assert.equal((await details(ids[0])).runtimeSettings.browserProcessMode, 'shared')
    assert.ok(await other.page.evaluate('!!window.bbar')); assert.ok((await main.invoke('get_snapshot')).version)
    await until(() => { const pending = query('SELECT * FROM plugin_webview_cleanup WHERE profile=?', old)[0]; return !pending || pending.requested === 1 }, 'profile cleanup requested')
    check('clear browser cache retires only that profile, retains policy and leaves host/other plugin usable')
    await closeAll()
    const db = new DatabaseSync(join(data, 'bbar.db'))
    db.prepare("UPDATE plugins SET source_type='directory' WHERE id=?").run(ids[3])
    db.prepare('INSERT INTO plugin_development(plugin_id,source_path) VALUES(?,?)').run(ids[3], fixtures[3])
    db.prepare('INSERT INTO plugin_auto_reload(plugin_id) VALUES(?)').run(ids[3]); db.close()
    await mode(ids[3], 'shared'); await global(false)
    const development = await open(ids[3])
    await development.page.evaluate('bbar.storage.set("reload", "retained")')
    const profileBefore = query('SELECT profile FROM plugin_webview_profiles WHERE plugin_id=?', ids[3])[0].profile
    await writeFile(join(fixtures[3], 'bbar.json'), JSON.stringify({ ...manifests[3], version: '0.1.1' }))
    await rpc('reload_plugin', { id: ids[3], automatic: true })
    assert.equal((await details(ids[3])).plugin.version, '0.1.1')
    assert.equal((await details(ids[3])).runtimeSettings.browserProcessMode, 'shared')
    assert.equal(query('SELECT profile FROM plugin_webview_profiles WHERE plugin_id=?', ids[3])[0].profile, profileBefore)
    const reloaded = (await main.invoke('get_sessions')).find(s => s.session.id === ids[3])
    assert.ok(reloaded); const reloadedPage = await page(reloaded.session.token)
    await until(async () => (await main.invoke('get_session', { token: reloaded.session.token })).runtime.state === 'ready', 'development reload ready')
    assert.equal(await reloadedPage.evaluate('bbar.storage.get("reload")'), 'retained')
    await rpc('set_plugin_auto_reload', { id: ids[3], enabled: false })
    check('development directory version reload preserves explicit mode, profile mapping and SDK data')
    await closeAll()
  }
  if (profile === 'debug') {
    await mode(ids[0], 'shared'); await mode(ids[1], 'shared'); await mode(ids[2], 'isolated')
    console.log('CHECK same-origin profile isolation')
    const pages = [await open(ids[0]), await open(ids[1]), await open(ids[2])]
    const same = await pages[0].page.evaluate('bbar.windows.create({page:"index.html",visible:false,focus:false})'), samePage = await page(same.id)
    await until(async () => (await main.invoke('get_session', { token: same.id })).runtime.state === 'ready', 'same profile child initialized')
    const native = await Promise.all([...pages.map(p => p.token), same.id, settingsToken].map(observation))
    assert.equal(native[0].browserPid, native[1].browserPid); assert.equal(native[0].browserPid, native[4].browserPid)
    assert.notEqual(native[0].name, native[1].name); assert.deepEqual(native[0], native[3]); assert.notEqual(native[2].browserPid, native[0].browserPid)
    await writeFile(join(acceptance, 'browser-origin'), origin)
    for (const p of pages) await navigate(p.page)
    await navigate(samePage)
    for (let i = 0; i < pages.length; i++) await storage(pages[i].page, `plugin${i}`)
    for (let i = 0; i < pages.length; i++) assert.deepEqual(await storage(pages[i].page), { local: `plugin${i}`, cookie: `profile_key=plugin${i}`, indexed: `plugin${i}` })
    assert.deepEqual(await storage(samePage), await storage(pages[0].page))
    check('same-origin cookies/localStorage/IndexedDB isolate profiles; same plugin shares its profile', native)
    await closeAll()
    await mode(ids[0], 'isolated'); a = await open(ids[0]); await a.page.evaluate('bbar.storage.set("mode-switch-sdk", {keep:true})')
    await navigate(a.page); assert.equal((await storage(a.page)).local, null); await storage(a.page, 'independent'); await closeAll()
    await mode(ids[0], 'shared'); a = await open(ids[0]); assert.deepEqual(await a.page.evaluate('bbar.storage.get("mode-switch-sdk")'), { keep: true })
    await navigate(a.page); assert.equal((await storage(a.page)).local, 'plugin0'); await closeAll()
    await mode(ids[0], 'isolated'); a = await open(ids[0]); await navigate(a.page); assert.equal((await storage(a.page)).local, 'independent'); await closeAll()
    await mode(ids[0], 'shared')
    check('mode switches retain separate browser stores and the same SDK data')
    await fault('unsupported', ids[0]); a = await open(ids[0]); assert.equal((await details(ids[0])).browserRuntime.actualShared, false); assert.match((await details(ids[0])).browserRuntime.reason, /不支持/)
    assert.notEqual((await observation(a.token)).browserPid, (await observation(settingsToken)).browserPid); await closeAll()
    await fault('create', ids[0]); a = await open(ids[0]); assert.equal((await details(ids[0])).browserRuntime.actualShared, false); assert.match((await details(ids[0])).browserRuntime.reason, /0x80070057/)
    const fallbackChild = await a.page.evaluate('bbar.windows.create({page:"index.html",visible:false,focus:false})'); assert.deepEqual(await observation(fallbackChild.id), await observation(a.token)); await closeAll()
    a = await open(ids[0]); await fault('create', ids[0]); await assert.rejects(() => a.page.evaluate('bbar.windows.create({page:"index.html",visible:false,focus:false})'))
    assert.equal((await details(ids[0])).browserRuntime.actualShared, true)
    check('unsupported and first creation failure fall back; existing shared child failure stays consistent')
    await a.page.evaluate('window.__BBAR_SYSTEM_SETTINGS__=true')
    await assert.rejects(() => a.page.invoke('management_request', { command: 'get_snapshot', args: {} }))
    await assert.rejects(() => a.page.invoke('get_plugin_details', { id: ids[1] }))
    await assert.rejects(() => a.page.invoke('set_plugin_runtime_settings', { id: ids[0], settings: { browserProcessMode: 'isolated' } }))
    await a.page.send('Page.navigate', { url: 'http://tauri.localhost/' }); await pause(500)
    assert.ok((await main.invoke('get_snapshot')).version)
    assert.equal((await targets(directories)).filter(t => t.url === 'http://tauri.localhost/').length, 1)
    check('ordinary plugin management forgery and host navigation denied')
    await closeAll()
    a = await open(ids[0]); const b = await open(ids[1]); await a.page.send('Page.crash', {}, 2000).catch(() => {})
    await pause(1000); assert.ok(await b.page.evaluate('!!document.querySelector("#input")')); assert.ok((await main.invoke('get_snapshot')).version)
    const reloaded = await main.invoke('session_action', { token: a.token, action: 'reload' }); await page(reloaded.token)
    await until(async () => (await main.invoke('get_session', { token: reloaded.token })).runtime.state === 'ready', 'renderer reload recovers')
    assert.equal((await details(ids[0])).browserRuntime.actualShared, true)
    check('renderer crash leaves host and another plugin usable, reload recovers'); await closeAll()
    a = await open(ids[0]); const old = await observation(a.token)
    await rpc('uninstall_plugin', { id: ids[0], removeData: false }); seedPlugin(0)
    assert.equal((await details(ids[0])).runtimeSettings.browserProcessMode, 'inherit')
    await global(true); a = await open(ids[0]); assert.equal((await observation(a.token)).name, old.name)
    await fault('delete', old.name); await rpc('uninstall_plugin', { id: ids[0], removeData: true })
    await until(() => query('SELECT * FROM plugin_webview_cleanup WHERE profile=?', old.name)[0]?.error, 'cleanup failure journal')
    seedPlugin(0); a = await open(ids[0]); assert.notEqual((await observation(a.token)).name, old.name)
    await until(() => query('SELECT * FROM plugin_webview_cleanup WHERE profile=?', old.name)[0]?.requested === 1, 'cleanup retry', 45000)
    check('retain/delete/reinstall use correct profiles and deletion failure retries', query('SELECT * FROM plugin_webview_cleanup'))
    await closeAll()
    await rpc('set_plugin_runtime_settings', { id: ids[0], settings: { ...(await details(ids[0])).runtimeSettings, runAtStartup: true } })
    await stop(); await start()
    await until(async () => (await details(ids[0])).browserRuntime.actualShared === true, 'startup shared')
    assert.equal((await details(ids[0])).runtimeSettings.browserProcessMode, 'inherit')
    await until(() => query('SELECT * FROM plugin_webview_cleanup WHERE profile=?', old.name).length === 0, 'post restart deletion', 45000)
    check('restart preserves policy, startup follows global, pending deletion completes')
    await rpc('set_plugin_runtime_settings', { id: ids[0], settings: { ...(await details(ids[0])).runtimeSettings, runAtStartup: false } }); await closeAll()
  }
  if (profile === 'release' && !smoke) {
    await global(true); await mode(ids[4], 'inherit')
    const owner = await open(ids[4])
    const browser = await owner.page.evaluate(`bbar.browser.create({url:${JSON.stringify(origin)},visible:false,reuse:'sharing-external'})`)
    await pause(1000)
    const groups = snapshot().processes.filter(p => p.role === 'browser')
    assert.equal(groups.length, 2)
    assert.ok(groups.some(p => p.profile?.includes('browser-profiles')))
    await owner.page.evaluate(`bbar.browser.close(${JSON.stringify(browser.id)})`)
    await closeAll()
    check('SDK external browser session keeps an independent browser process', groups)
    await mode(ids[0], 'shared'); const disabling = await open(ids[0])
    await rpc('set_plugin_enabled', { id: ids[0], enabled: false })
    assert.ok(!(await main.invoke('get_sessions')).some(s => s.session.token === disabling.token))
    await assert.rejects(() => open(ids[0]))
    await rpc('set_plugin_enabled', { id: ids[0], enabled: true })
    assert.equal((await details(ids[0])).runtimeSettings.browserProcessMode, 'shared')
    check('disabling closes shared pages; re-enabling retains explicit mode')
    for (const id of ids) await mode(id, 'inherit')
    for (let round = 1; round <= 3; round++) for (const master of round % 2 ? [false, true] : [true, false]) {
      await closeAll(); await global(master); await stop(); await start()
      let opened = []
      for (const n of [1, 3, 5]) {
        while (opened.length < n) opened.push(await open(ids[opened.length]))
        await pause(1500); const samples = []
        for (let i = 0; i < 3; i++) { samples.push(snapshot()); await pause(300) }
        assert.equal(samples.at(-1).processes.filter(p => p.role === 'browser').length, master ? 1 : n + 1)
        report.measurements.push({ round, shared: master, count: n, openMs: opened.map(p => p.openMs), samples }); console.log(`MEASURE round=${round} shared=${master} plugins=${n}`)
      }
    }
    await closeAll(); await global(true)
    const initial = snapshot()
    const cycles = []
    for (let i = 0; i < 50; i++) {
      const a = await open(ids[i % 5]); await close(a.token)
      if (i % 10 === 9) { await pause(1000); cycles.push({ cycle: i + 1, ...snapshot() }); console.log(`CYCLE ${i + 1}/50`) }
    }
    await pause(2000); const final = snapshot()
    assert.equal(final.processes.filter(p => p.role === 'browser').length, 1)
    assert.equal((await main.invoke('get_sessions')).length, 1)
    assert.equal(query('SELECT * FROM plugin_webview_profiles').length, 5)
    check('50 open/close cycles leave only settings and five stable profile mappings', { initial, cycles, final })
    const sharedA = await open(ids[0]), sharedB = await open(ids[1])
    await mode(ids[2], 'isolated'); const isolated = await open(ids[2])
    const browserProcesses = snapshot().processes.filter(p => p.role === 'browser')
    const sharedBrowser = browserProcesses.find(p => !p.profile?.includes('webviews'))
    assert.ok(sharedBrowser); assert.equal(browserProcesses.length, 2)
    // Fault injection only in this freshly created identifier/process tree.
    spawnSync('taskkill.exe', ['/PID', String(sharedBrowser.pid), '/T', '/F'], { windowsHide: true, encoding: 'utf8' })
    await pause(1500)
    const dead = await Promise.all([main, settings, sharedA.page, sharedB.page].map(c => c.send('Runtime.evaluate', { expression: '1' }, 1000).then(() => false, () => true)))
    assert.ok(dead.every(Boolean)); assert.equal(await isolated.page.evaluate('1+1'), 2)
    check('shared browser crash affects host/settings/shared plugins; independent plugin survives', { sharedPid: sharedBrowser.pid, inaccessible: dead })
  }
  report.passed = true
} catch (error) { report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1 }
finally {
  await stop(); server.close(); report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2)); console.log(`REPORT ${join(root, 'report.json')}`)
}
