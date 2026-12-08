import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile, cp, copyFile, readdir, unlink, rename } from 'node:fs/promises'
import { spawn, spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { join, resolve, toNamespacedPath } from 'node:path'
import { openPluginManager, connect, targets, until } from './lib/webview-test.mjs'

// Explicit Debug feature + isolated identifier are both required by the Rust checkpoints.
const buildRoot = resolve('debug-review')
const build = JSON.parse(await readFile(join(buildRoot, 'build.json'), 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
assert.ok(build.features.includes('acceptance-tests'), 'Build with --review --acceptance-tests')
const executable = join(buildRoot, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const cli = resolve('bbar-plugin-dev/target/debug/bbar-plugin.exe')
const root = resolve(`artifacts/install-recovery/run-${Date.now()}`)
const data = join(root, 'data')
const checkpointDirectory = join(data, '.acceptance')
await mkdir(checkpointDirectory, { recursive: true })
const normalize = path => toNamespacedPath(path).toLowerCase()
const baseManifest = JSON.parse(await readFile('tests/fixtures/window-probe/bbar.json', 'utf8'))
const permissions = ['storage:plugin']
const extraPermissions = [...permissions, 'clipboard:write']
let packageSerial = 0
async function fixture(id, version, allowed = permissions) {
  const directory = join(root, `source-${++packageSerial}`)
  await cp('tests/fixtures/window-probe', directory, { recursive: true })
  const manifest = {
    ...baseManifest, id, name: id, version, permissions: allowed,
    features: [{ code: 'edit', title: id, commands: [id], matches: [] }],
  }
  await writeFile(join(directory, 'bbar.json'), JSON.stringify(manifest))
  await writeFile(join(directory, 'version.txt'), version)
  return { directory, manifest }
}
async function packageFor(id, version, allowed = permissions) {
  const source = await fixture(id, version, allowed)
  const path = join(root, `package-${packageSerial}.bbar`)
  const result = spawnSync(cli, ['pack', source.directory, '--out', path], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return { ...source, path }
}

// This fixture represents registration left by an older host, before crossing its upper bound.
// It is seeded before launch; all recovery/management below uses actual host commands.
const compatibilityId = 'test.bbar.compat-upper'
const compatibility = await fixture(compatibilityId, '1.0.0')
compatibility.manifest.engines = { bbar: `>=0.1.0-alpha.24, <${build.version}`, api: '1' }
await writeFile(join(compatibility.directory, 'bbar.json'), JSON.stringify(compatibility.manifest))
const compatibilityValue = { originalHostData: true, text: '升级前的数据' }
const seed = new DatabaseSync(join(data, 'bbar.db'))
seed.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE plugin_kv(plugin_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(plugin_id,key));
CREATE TABLE plugin_data_meta(plugin_id TEXT PRIMARY KEY,revision TEXT NOT NULL,data_version INTEGER NOT NULL);
INSERT INTO metadata VALUES('bundled-seeded','1');`)
seed.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(compatibilityId, JSON.stringify(compatibility.manifest), compatibility.directory, 1, 'package')
seed.prepare('INSERT INTO plugin_kv VALUES(?,?,?)').run(compatibilityId, 'sentinel', JSON.stringify(compatibilityValue))
seed.prepare('INSERT INTO plugin_data_meta VALUES(?,?,?)').run(compatibilityId, 'before-host-upgrade', 0)
seed.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F11', launchAtLogin: false, hideOnBlur: true }))
seed.close()

const environmentResult = spawnSync('powershell.exe', ['-NoProfile', '-Command', "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false);$os=Get-CimInstance Win32_OperatingSystem;$hardware=Get-CimInstance Win32_ComputerSystem;$edge=(Get-ChildItem -LiteralPath 'C:\\Program Files (x86)\\Microsoft\\EdgeWebView\\Application' -Directory|Where-Object Name -match '^\\d+\\.'|Sort-Object Name -Descending|Select-Object -First 1).Name;@{os=$os.Caption;version=$os.Version;architecture=$os.OSArchitecture;memoryBytes=$hardware.TotalPhysicalMemory;webview2=$edge}|ConvertTo-Json -Compress"], { windowsHide: true, encoding: 'utf8' })
assert.equal(environmentResult.status, 0, environmentResult.stderr)
const report = {
  build, executable, dataDir: data, startedAt: new Date().toISOString(),
  environment: JSON.parse(environmentResult.stdout.replace(/^\uFEFF/, '')),
  fixture: { compatibility: 'pre-registered older-host record, seeded before launch', upperBound: compatibility.manifest.engines.bbar },
  checks: [], launches: [], terminations: [],
}
let child
let main
let output = ''
const connections = []
const check = (name, detail) => { report.checks.push({ name, status: 'passed', detail }); console.log(`PASS ${name}`) }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
async function openConnection(target) {
  const connection = await connect(target)
  connections.push(connection)
  return connection
}
function nativeWindow(action, args = []) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(child.pid), '-Action', action, '-FunctionKey', '11', ...args], { windowsHide: true, encoding: 'utf8' })
  assert.ok(result.status === 0 || result.status === 2, result.stderr || result.stdout)
  return result
}
function show() { assert.equal(nativeWindow('show-main').status, 0) }
async function selectFile(title, path) {
  await until(() => nativeWindow('select-file', ['-DialogTitle', title, '-FilePath', path]).status === 0, title)
}
async function outcome(command, args) {
  return main.evaluate(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)},${JSON.stringify(args)}).then(value=>({ok:true,value}),error=>({ok:false,error:typeof error==='string'?error:JSON.stringify(error)}))`)
}
async function rejected(command, args, pattern) {
  const result = await outcome(command, args)
  assert.equal(result.ok, false, `${command} unexpectedly succeeded`)
  assert.match(result.error, pattern)
  return result.error
}
async function start() {
  assert.ok(!child || child.exitCode !== null || child.signalCode !== null, 'Prior host must exit before restart')
  child = spawn(executable, ['--background'], {
    windowsHide: true,
    env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  child.stdout.on('data', chunk => output += chunk)
  child.stderr.on('data', chunk => output += chunk)
  report.launches.push({ pid: child.pid, at: new Date().toISOString() })
  main = await openConnection(await until(async () => (await discover()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')), '隔离验收宿主'))
  await until(() => main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'), '主界面')
  const snapshot = await main.invoke('get_snapshot')
  assert.equal(normalize(snapshot.dataDir), normalize(data))
  assert.equal(snapshot.version, build.version)
  assert.equal(snapshot.settings.shortcut, 'Ctrl+Alt+Shift+F11')
  assert.equal(snapshot.shortcutError, null)
  assert.deepEqual(await main.invoke('get_sessions'), [])
  await main.invoke('set_window_hold', { enabled: true })
  report.scale = await main.evaluate('devicePixelRatio')
  show()
  return snapshot
}
async function stop(reason) {
  for (const connection of connections.splice(0)) connection.socket.close()
  if (!child || child.exitCode !== null || child.signalCode !== null) return
  const pid = child.pid
  // ChildProcess owns the exact spawned process handle; do not taskkill /T or match names.
  assert.equal(child.kill('SIGKILL'), true)
  await until(() => child.exitCode !== null || child.signalCode !== null, '当前隔离宿主退出')
  report.terminations.push({ pid, reason, method: 'ChildProcess.kill(SIGKILL), host only', at: new Date().toISOString() })
}
async function preview(path) {
  show()
  const choosing = main.invoke('choose_plugin', { kind: 'package' })
  void choosing.catch(() => {})
  await selectFile('安装 bBar 插件', path)
  const inspection = await choosing
  assert.ok(inspection.token && inspection.digest)
  return inspection
}
const install = inspection => main.invoke('install_plugin', { token: inspection.token, approvedPermissions: inspection.plugin.permissions })
async function open(id) {
  show()
  const result = await main.invoke('execute_command', { id: `plugin:${id}:edit`, query: '' })
  const token = result.plugin.token
  await until(async () => (await main.invoke('get_session', { token })).runtime.state === 'ready', '插件就绪')
  const connection = await openConnection(await until(async () => (await discover()).find(target => target.url.includes(token.slice(7))), '插件调试连接'))
  await until(() => connection.evaluate('!!window.windowProbe'), '插件脚本')
  return { token, connection }
}
const close = page => main.invoke('session_action', { token: page.token, action: 'close' })
function withDatabase(action) {
  const db = new DatabaseSync(join(data, 'bbar.db'), { readOnly: true })
  try { return action(db) } finally { db.close() }
}
function state(id) {
  return withDatabase(db => ({
    plugin: db.prepare('SELECT manifest,root,enabled,source_type FROM plugins WHERE id=?').get(id) || null,
    entries: db.prepare('SELECT key,value FROM plugin_kv WHERE plugin_id=? ORDER BY key').all(id),
    metadata: db.prepare('SELECT revision,data_version FROM plugin_data_meta WHERE plugin_id=?').get(id) || null,
    history: db.prepare('SELECT v.id,v.manifest,v.root,d.snapshot FROM plugin_versions v LEFT JOIN plugin_version_data d ON d.version_id=v.id WHERE v.plugin_id=? ORDER BY v.rowid').all(id),
  }))
}
async function directories(path) {
  try { return (await readdir(path, { withFileTypes: true })).filter(entry => entry.isDirectory()).map(entry => join(path, entry.name)) }
  catch (error) { if (error.code === 'ENOENT') return []; throw error }
}
async function managedRoots() {
  return (await Promise.all((await directories(join(data, 'plugins'))).map(directories))).flat().map(normalize).sort()
}
async function assertRecoveredFilesystem() {
  const retained = withDatabase(db => db.prepare('SELECT root FROM plugins UNION SELECT root FROM plugin_versions').all()).map(row => normalize(row.root))
  const managed = normalize(join(data, 'plugins')) + '\\'
  assert.deepEqual(await managedRoots(), retained.filter(path => path.startsWith(managed)).sort())
  assert.deepEqual(await directories(join(data, 'staging')), [])
  for (const path of retained) {
    const manifest = JSON.parse(await readFile(join(path, 'bbar.json'), 'utf8'))
    assert.equal(await readFile(join(path, 'version.txt'), 'utf8'), manifest.version)
  }
}

try {
  const initial = await start()
  const incompatible = initial.plugins.find(plugin => plugin.id === compatibilityId)
  assert.match(incompatible.issue, /需要 bBar/)
  assert.equal(initial.commands.some(command => command.id.startsWith(`plugin:${compatibilityId}:`)), false)
  const enabledError = await rejected('set_plugin_enabled', { id: compatibilityId, enabled: true }, /需要 bBar/)
  const executeError = await rejected('execute_command', { id: `plugin:${compatibilityId}:edit`, query: '' }, /不存在或已停用/)
  await openPluginManager(main)
  await until(() => main.evaluate('!!document.querySelector(".plugin-development-alert")'), '不兼容管理提示')
  const management = await main.evaluate(`(()=>{const card=[...document.querySelectorAll('.plugin-card')].find(card=>card.textContent.includes(${JSON.stringify(compatibilityId)}));return {text:card.textContent,openDisabled:[...card.querySelectorAll('button')].find(button=>button.textContent.trim()==='打开').disabled}})()`)
  assert.equal(management.openDisabled, true)
  assert.match(management.text, /需要 bBar/)
  await writeFile(join(root, 'incompatible-management.png'), Buffer.from((await main.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'))
  const exportedPath = join(root, 'incompatible-data.json')
  const exporting = main.invoke('export_plugin_data', { id: compatibilityId, raw: false }); void exporting.catch(() => {})
  await selectFile('导出插件 SDK 数据备份', exportedPath)
  assert.equal(normalize(await exporting), normalize(exportedPath))
  const exported = JSON.parse(await readFile(exportedPath, 'utf8'))
  assert.deepEqual(exported.pluginData.find(item => item.pluginId === compatibilityId).entries.sentinel, compatibilityValue)
  const replacement = await packageFor(compatibilityId, '2.0.0')
  await install(await preview(replacement.path))
  assert.equal((await main.invoke('get_plugin_details', { id: compatibilityId })).plugin.issue, null)
  const repaired = await open(compatibilityId)
  assert.deepEqual(await repaired.connection.evaluate('bbar.storage.get("sentinel")'), compatibilityValue)
  await close(repaired)
  check('已登记插件越过 engines 上限后启动标记不兼容、启用/执行拒绝，管理可导出数据并换包恢复', { enabledError, executeError, management, oldHostFixture: true })

  const id = 'test.bbar.install-recovery'
  const firstPackage = await packageFor(id, '1.0.0')
  const nextPackage = await packageFor(id, '2.0.0', extraPermissions)
  const selectedPath = join(root, 'selected-package.bbar')
  await copyFile(firstPackage.path, selectedPath)
  const approved = await preview(selectedPath)
  await copyFile(nextPackage.path, selectedPath)
  await install(approved)
  let installed = await main.invoke('get_plugin_details', { id })
  assert.equal(installed.plugin.version, '1.0.0')
  assert.deepEqual(installed.plugin.permissions, permissions)
  assert.equal(await readFile(join(installed.installedPath, 'version.txt'), 'utf8'), '1.0.0')
  await rejected('install_plugin', { token: approved.token, approvedPermissions: permissions }, /预览已失效/)
  check('预览后原路径替换成新版本/新增权限的包，仍安装原获准快照；同 token 不可重用', { preview: approved.plugin.version, installed: installed.plugin.version, digest: approved.digest })

  const oldPage = await open(id)
  const oldIdentity = await oldPage.connection.evaluate('window.windowProbe.identity')
  await oldPage.connection.evaluate('document.querySelector("#draft").value="keep-old-page";bbar.storage.set("sentinel",{value:42})')
  const assertOldPage = async () => {
    assert.equal((await main.invoke('get_session', { token: oldPage.token })).runtime.state, 'ready')
    assert.equal(await oldPage.connection.evaluate('window.windowProbe.identity'), oldIdentity)
    assert.equal(await oldPage.connection.evaluate('document.querySelector("#draft").value'), 'keep-old-page')
    assert.equal((await main.invoke('get_plugin_details', { id })).plugin.version, '1.0.0')
  }
  const cancel = await preview(nextPackage.path)
  await main.invoke('cancel_plugin_install', { token: cancel.token })
  await rejected('install_plugin', { token: cancel.token, approvedPermissions: extraPermissions }, /预览已失效/)
  await assertOldPage()
  const denied = await preview(nextPackage.path)
  await rejected('install_plugin', { token: denied.token, approvedPermissions: permissions }, /尚未批准/)
  await assertOldPage()
  const expired = await preview(nextPackage.path)
  const current = await preview(nextPackage.path)
  await rejected('install_plugin', { token: expired.token, approvedPermissions: extraPermissions }, /预览已失效/)
  await main.invoke('cancel_plugin_install', { token: expired.token })
  assert.equal((await directories(join(data, 'staging'))).length, 1)
  await main.invoke('cancel_plugin_install', { token: current.token })
  assert.deepEqual(await directories(join(data, 'staging')), [])
  await assertOldPage()
  await close(oldPage)
  check('取消、新预览使旧 token 失效，拒绝新增权限保留旧版、原页面与草稿；暂存及时释放')

  const casePackage = await packageFor(id.toUpperCase(), '9.0.0')
  const collision = outcome('choose_plugin', { kind: 'package' })
  await selectFile('安装 bBar 插件', casePackage.path)
  const collisionResult = await collision
  assert.equal(collisionResult.ok, false)
  assert.match(collisionResult.error, /大小写|冲突/)
  assert.equal((await main.invoke('get_plugin_details', { id })).plugin.version, '1.0.0')
  check('真实安装预览拒绝仅大小写不同的 ID，原版本与数据保留', collisionResult)

  const pendingAtExit = await preview(nextPackage.path)
  assert.equal((await directories(join(data, 'staging'))).length, 1)
  await stop('preview abandoned by host termination')
  await start()
  await rejected('install_plugin', { token: pendingAtExit.token, approvedPermissions: extraPermissions }, /预览已失效/)
  await assertRecoveredFilesystem()
  check('宿主退出使未消费 token 失效，重启回收预览暂存并保留已安装版本')

  await install(await preview(nextPackage.path))
  const thirdPackage = await packageFor(id, '3.0.0', extraPermissions)
  const superseded = await preview(thirdPackage.path)
  const history = await main.invoke('get_plugin_history', { id })
  const firstVersion = history.find(entry => entry.version === '1.0.0')
  await main.invoke('rollback_plugin', { id, historyId: firstVersion.id, approvedPermissions: firstVersion.permissions, restoreData: false })
  await rejected('install_plugin', { token: superseded.token, approvedPermissions: extraPermissions }, /目标插件已发生变化/)
  assert.equal((await main.invoke('get_plugin_details', { id })).plugin.version, '1.0.0')
  assert.deepEqual(await directories(join(data, 'staging')), [])
  check('预览期间目标经管理操作换版，旧确认被拒绝且暂存释放')

  for (const mode of ['fresh', 'update']) for (const phase of ['before-publish', 'after-publish', 'before-commit', 'after-commit']) {
    const crashId = `test.bbar.crash-${mode}-${phase}`
    let baselinePage
    if (mode === 'update') {
      const baseline = await packageFor(crashId, '1.0.0')
      await install(await preview(baseline.path))
      baselinePage = await open(crashId)
      await baselinePage.connection.evaluate('bbar.storage.set("sentinel",{value:42,text:"升级中断仍保留"})')
    }
    const candidate = await packageFor(crashId, '2.0.0', extraPermissions)
    const inspection = await preview(candidate.path)
    const before = state(crashId)
    const arm = join(checkpointDirectory, 'armed.json')
    await writeFile(join(checkpointDirectory, 'armed.tmp'), JSON.stringify({ phase, pluginId: crashId }))
    await rename(join(checkpointDirectory, 'armed.tmp'), arm)
    await main.evaluate(`window.__acceptanceInstall={pending:true};window.__TAURI_INTERNALS__.invoke('install_plugin',${JSON.stringify({ token: inspection.token, approvedPermissions: extraPermissions })}).then(value=>window.__acceptanceInstall={ok:true,value},error=>window.__acceptanceInstall={ok:false,error:String(error)});void 0`)
    const marker = await until(async () => {
      try { return JSON.parse(await readFile(join(checkpointDirectory, 'reached.json'), 'utf8')) }
      catch (error) { if (error.code === 'ENOENT') return null; throw error }
    }, `${mode} ${phase} 精确中断点`)
    assert.deepEqual(marker, { phase, pluginId: crashId, pid: child.pid })
    const publishedBeforeRestart = await managedRoots()
    const stagingBeforeRestart = await directories(join(data, 'staging'))
    await writeFile(join(root, `${mode}-${phase}-checkpoint.json`), JSON.stringify({ marker, before, publishedBeforeRestart, stagingBeforeRestart }, null, 2))
    await stop(`${mode}:${phase}`)
    await unlink(arm)
    await unlink(join(checkpointDirectory, 'reached.json'))
    await start()
    const after = state(crashId)
    const committed = phase === 'after-commit'
    if (!committed) assert.deepEqual(after, before)
    else {
      assert.equal(JSON.parse(after.plugin.manifest).version, '2.0.0')
      assert.deepEqual(JSON.parse(after.plugin.manifest).permissions, extraPermissions)
      assert.deepEqual(after.entries, before.entries)
      if (mode === 'update') assert.deepEqual(after.metadata, before.metadata)
      else {
        assert.equal(after.metadata.data_version, 0)
        assert.match(after.metadata.revision, /^[0-9a-f-]{36}$/)
      }
      assert.equal(after.history.length, mode === 'update' ? 1 : 0)
      if (mode === 'update') {
        assert.equal(after.history[0].root, before.plugin.root)
        assert.equal(JSON.parse(after.history[0].manifest).version, '1.0.0')
        assert.deepEqual(JSON.parse(after.history[0].snapshot).entries.sentinel, { value: 42, text: '升级中断仍保留' })
      }
    }
    await assertRecoveredFilesystem()
    if (after.plugin) {
      const record = JSON.parse(after.plugin.manifest)
      const registered = (await main.invoke('get_snapshot')).plugins.find(plugin => plugin.id === crashId)
      assert.equal(registered.version, record.version)
      assert.equal(registered.issue, null)
      assert.deepEqual(registered.permissions, record.permissions)
      assert.equal(await readFile(join(after.plugin.root, 'version.txt'), 'utf8'), record.version)
      const running = await open(crashId)
      if (mode === 'update') assert.deepEqual(await running.connection.evaluate('bbar.storage.get("sentinel")'), { value: 42, text: '升级中断仍保留' })
      await close(running)
    }
    await writeFile(join(root, `${mode}-${phase}-recovered.json`), JSON.stringify(after, null, 2))
    check(`${mode} / ${phase} 仅结束宿主后重启：登记、权限、文件、历史与数据一致，暂存/孤立目录已回收`, { marker, committed, version: after.plugin ? JSON.parse(after.plugin.manifest).version : null, historyCount: after.history.length })
  }
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'
  report.error = error.stack || String(error)
  console.error(report.error)
  process.exitCode = 1
} finally {
  await stop('runner cleanup')
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`Report: ${join(root, 'report.json')}`)
}
