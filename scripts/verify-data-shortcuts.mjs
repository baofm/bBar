import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { DatabaseSync } from 'node:sqlite'
import { join, resolve } from 'node:path'
import { connect, targets, until } from './lib/webview-test.mjs'

const buildDir = resolve('debug-review')
const build = JSON.parse(await readFile(join(buildDir, 'build.json'), 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
assert.equal(build.profile, 'debug')
const executable = join(buildDir, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/data-shortcuts/${Date.now()}`), data = join(root, 'data'), fixture = join(root, 'plugin')
await mkdir(data, { recursive: true }); await mkdir(fixture)
const probe = join(root, 'shortcut-available.exe')
const compiled = spawnSync('rustc', ['--edition=2024', resolve('tests/fixtures/shortcut-available.rs'), '-o', probe], { windowsHide: true, encoding: 'utf8' })
assert.equal(compiled.status, 0, compiled.stderr)
const available = key => {
  const result = spawnSync(probe, [String(key)], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  assert.match(result.stdout.trim(), /^(true|false)$/)
  return result.stdout.trim() === 'true'
}
const keyA = 0x77, keyB = 0x78, shortcutA = 'Ctrl+Alt+Shift+F8', shortcutB = 'Ctrl+Alt+Shift+F9'
assert.ok(available(keyA) && available(keyB), '测试快捷键必须未被其他程序占用')
const manifest = {
  schemaVersion: 2, id: 'test.data-shortcuts', name: '数据快捷键回归', version: '1.0.0',
  engines: { bbar: '>=0.1.9', api: '2' }, main: 'index.html', permissions: [],
  features: [{ code: 'probe', title: '数据快捷键回归', instructions: [{ id: 'open', label: '数据快捷键回归', trigger: { type: 'command' } }] }],
}
const commandId = `plugin:${manifest.id}:probe:open`
const preference = shortcut => ({ enabled: true, aliases: [], shortcut, inputMode: 'none' })
await writeFile(join(fixture, 'bbar.json'), JSON.stringify(manifest))
await writeFile(join(fixture, 'index.html'), '<html><body>数据快捷键回归</body></html>')
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');CREATE TABLE instruction_preferences(plugin_id TEXT NOT NULL,command_id TEXT NOT NULL,enabled INTEGER NOT NULL,aliases TEXT NOT NULL,routing TEXT NOT NULL,PRIMARY KEY(plugin_id,command_id));CREATE TABLE restore_points(id TEXT PRIMARY KEY,created_at INTEGER NOT NULL,backup TEXT NOT NULL,removed_ids TEXT NOT NULL)")
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.prepare('INSERT INTO instruction_preferences VALUES(?,?,?,?,?)').run(manifest.id, commandId, 1, '[]', JSON.stringify(preference(shortcutB)))
const backup = { formatVersion: 4, appVersion: '0.1.9', createdAt: Math.floor(Date.now() / 1000), settings: null, pinnedIds: null, plugins: [],
  pluginData: [{ pluginId: manifest.id, dataVersion: 0, entries: {}, preferences: { [commandId]: preference(shortcutA) } }] }
db.prepare('INSERT INTO restore_points VALUES(?,?,?,?)').run('fixture', backup.createdAt, JSON.stringify(backup), '[]')
db.close()
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = '', main
host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
const report = { build, checks: [], startedAt: new Date().toISOString() }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const check = (name, aFree, bFree) => {
  assert.equal(available(keyA), aFree, `${name}: A`); assert.equal(available(keyB), bFree, `${name}: B`)
  report.checks.push(name); console.log(`PASS ${name}`)
}
try {
  main = await connect(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('bbar-plugin.') && !t.url.includes('window=')), '测试主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '宿主就绪')
  check('初始仅注册 B', true, false)
  const restored = await main.invoke('undo_restore', { id: 'fixture' })
  assert.deepEqual(restored.warnings, [])
  check('仅恢复插件数据：释放 B，注册 A', false, true)
  const undone = await main.invoke('undo_restore', { id: restored.checkpointId })
  assert.deepEqual(undone.warnings, [])
  check('撤销恢复：释放 A，重新注册 B', true, false)
  await main.invoke('clear_plugin_data', { id: manifest.id, scope: 'kv' })
  check('清理 SDK 数据：释放 B', true, true)
  await main.invoke('set_instruction_routing', { id: manifest.id, commandId, shortcut: shortcutB, panel: false, order: 0, inputMode: 'none' })
  check('清理后可重新设置 B', true, false)
  await main.invoke('clear_plugin_data', { id: manifest.id, scope: 'all' })
  check('清理全部插件数据：释放 B', true, true)
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'; report.error = error.stack; process.exitCode = 1; console.error(error)
} finally {
  main?.socket.close()
  if (host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  await writeFile(join(root, 'host.log'), output)
  console.log(`报告：${join(root, 'report.json')}`)
}
