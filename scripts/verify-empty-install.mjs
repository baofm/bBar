import assert from 'node:assert/strict'
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, openPluginManager } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/empty-install/run-${Date.now()}`)
const data = join(root, 'data')
await mkdir(data, { recursive: true })
assert.deepEqual(await readdir(data), [], '必须从没有数据库和初始化标记的空目录启动')
const profile = join(process.env.LOCALAPPDATA, build.identifier)
const env = { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }
const report = { build, dataDir: data, startedAt: new Date().toISOString(), checks: [] }
let child, main, output = ''
const native = (script, args) => {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve(script), '-ProcessId', String(child.pid), ...args], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout
}
const stop = () => {
  main?.socket.close()
  main = undefined
  if (child?.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true })
  child = undefined
}
try {
  for (const cycle of ['首次启动', '再次启动']) {
    child = spawn(executable, [], { windowsHide: true, env, stdio: ['ignore', 'pipe', 'pipe'] })
    child.stdout.on('data', chunk => output += chunk)
    child.stderr.on('data', chunk => output += chunk)
    main = await connect(await until(async () => (await targets([data, profile])).find(target => target.type === 'page' && target.url === 'http://tauri.localhost/'), '主窗口'))
    await until(() => main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'), '主界面就绪')
    const snapshot = await main.invoke('get_snapshot')
    assert.equal(snapshot.dataDir, toNamespacedPath(data))
    assert.equal(snapshot.version, build.version)
    assert.deepEqual(snapshot.plugins, [])
    assert.ok(snapshot.commands.every(command => !command.id.startsWith('plugin:')))
    assert.deepEqual(await main.invoke('get_sessions'), [])
    if (cycle === '再次启动') assert.ok(!snapshot.pinnedIds.includes('builtin:settings'), '重启不能重置用户取消的默认固定项')
    const db = new DatabaseSync(join(data, 'bbar.db'), { readOnly: true })
    assert.equal(db.prepare('SELECT COUNT(*) AS count FROM plugins').get().count, 0)
    db.close()
    await openPluginManager(main)
    await until(() => main.evaluate('!!document.querySelector(".plugins-page .plugin-empty")'), '插件管理空状态')
    assert.equal(await main.evaluate('document.querySelectorAll(".plugin-card").length'), 0)
    if (cycle === '首次启动') {
      const activate = spawn(executable, [], { windowsHide: true, env, stdio: 'ignore' })
      await until(() => activate.exitCode !== null, '单实例唤出')
      const windows = [JSON.parse(native('scripts/window-test-native.ps1', ['-Action', 'list']))].flat()
      const window = windows.find(window => window.Title === 'bBar')
      assert.equal(window.Visible, true)
      native('scripts/window-input-native.ps1', ['-WindowHandle', String(window.Handle), '-Action', 'focus'])
      native('scripts/window-input-native.ps1', ['-WindowHandle', String(window.Handle), '-Action', 'screenshot', '-OutputPath', join(root, 'empty-plugins.png')])
      await main.invoke('set_pinned', { id: 'builtin:settings', pinned: false })
    }
    report.checks.push({ name: `${cycle}插件列表、数据库和插件会话均为空`, status: 'passed' })
    console.log(`PASS ${cycle}：0 个插件`)
    stop()
  }
  report.passed = true
} catch (error) {
  report.passed = false
  report.error = error.stack
  console.error(error)
  process.exitCode = 1
} finally {
  stop()
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`报告：${join(root, 'report.json')}`)
}
