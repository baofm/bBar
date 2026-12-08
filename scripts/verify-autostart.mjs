import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/autostart/run-${Date.now()}`)
const data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({
  shortcut: 'Ctrl+Alt+Shift+F10', launchAtLogin: true, hideOnBlur: false,
  superPanel: { masterEnabled: false },
}))
db.close()

function powershell(script, variables = {}) {
  const source = `$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
$entryName = $env:BBAR_TEST_AUTOSTART_NAME
$runPath = 'Software\\Microsoft\\Windows\\CurrentVersion\\Run'
$approvedPath = 'Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run'
${script}`
  const result = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(source, 'utf16le').toString('base64')], {
    windowsHide: true, encoding: 'utf8',
    env: { ...process.env, BBAR_TEST_AUTOSTART_NAME: build.identifier, ...variables },
  })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout.trim()
}

function registrations(name = build.identifier) {
  return JSON.parse(powershell(`
$entries = foreach ($hive in @('HKCU:', 'HKLM:')) {
  $run = Get-Item -LiteralPath "$hive\\$runPath"
  $approved = if (Test-Path -LiteralPath "$hive\\$approvedPath") { (Get-Item -LiteralPath "$hive\\$approvedPath").GetValue($entryName, $null) } else { $null }
  [PSCustomObject]@{ hive = $hive; command = $run.GetValue($entryName, $null); approved = $approved }
}
ConvertTo-Json -InputObject @($entries) -Depth 4 -Compress`, { BBAR_TEST_AUTOSTART_NAME: name }))
}

function removeRegistrations() {
  powershell(`
foreach ($hive in @('HKCU:', 'HKLM:')) {
  foreach ($path in @($runPath, $approvedPath)) {
    $key = "$hive\\$path"
    if ((Test-Path -LiteralPath $key) -and $null -ne (Get-Item -LiteralPath $key).GetValue($entryName, $null)) {
      Remove-ItemProperty -LiteralPath $key -Name $entryName
    }
  }
}`)
}

function registered() {
  const entries = registrations().filter(entry => entry.command !== null)
  assert.equal(entries.length, 1, JSON.stringify(entries))
  assert.equal(entries[0].command, `${executable} --background`)
  return entries[0]
}

let host, main, hostLog = ''
const env = { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }
const report = { build, startedAt: new Date().toISOString(), checks: [] }
const check = name => { report.checks.push(name); console.log(`PASS ${name}`) }
const installedBefore = registrations('bBar')
assert(registrations().every(entry => entry.command === null && entry.approved === null), '测试 identifier 不得占用既有启动项')

async function start() {
  host = spawn(executable, ['--background'], { windowsHide: true, env, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => { hostLog += bytes })
  host.stderr.on('data', bytes => { hostLog += bytes })
  const target = await until(async () => {
    assert.equal(host.exitCode, null, hostLog)
    return (await targets([data, join(process.env.LOCALAPPDATA, build.identifier)]))
      .find(target => target.type === 'page' && target.url === 'http://tauri.localhost/')
  }, '后台主页面', 30000)
  main = await connect(target)
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '主页面就绪')
  return main.invoke('get_snapshot')
}

async function stop() {
  main?.socket.close()
  main = undefined
  if (host?.exitCode === null && host.signalCode === null) {
    const result = spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, encoding: 'utf8' })
    assert.equal(result.status, 0, result.stderr)
    await until(() => host.exitCode !== null || host.signalCode !== null, '测试宿主退出')
  }
}

function mainWindow() {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', 'list'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  const windows = [JSON.parse(result.stdout)].flat().filter(window => window.Title === 'bBar')
  assert.equal(windows.length, 1)
  return windows[0]
}

async function secondLaunch(args) {
  const child = spawn(executable, args, { windowsHide: true, env, stdio: 'ignore' })
  try {
    await until(() => child.exitCode !== null || child.signalCode !== null, '第二实例退出', 10000)
    assert.equal(child.exitCode, 0)
    await main.invoke('get_snapshot')
  } finally {
    if (child.exitCode === null && child.signalCode === null) child.kill()
  }
}

try {
  let snapshot = await start()
  assert.equal(snapshot.settings.launchAtLogin, true)
  assert.equal(snapshot.autostartError, null)
  registered()
  assert.equal(mainWindow().Visible, false)
  check('已保存开启但 Run 项缺失：启动自动恢复，后台主窗保持隐藏')

  await secondLaunch(['--background'])
  assert.equal(mainWindow().Visible, false)
  await secondLaunch([])
  await until(() => mainWindow().Visible, '手动启动唤起已有实例')
  await main.invoke('hide_window')
  assert.equal(mainWindow().Visible, false)
  check('重复后台启动不弹窗；手动启动仍唤起已有实例')

  removeRegistrations()
  snapshot = await main.invoke('save_settings', { settings: snapshot.settings, retryAutostart: true })
  registered()
  assert.equal(snapshot.autostartError, null)
  check('设置值保持开启时可显式重试，重新登记缺失的启动项')

  const entry = registered()
  await stop()
  powershell(`
$key = "$($env:BBAR_TEST_AUTOSTART_HIVE)\\$runPath"
Set-ItemProperty -LiteralPath $key -Name $entryName -Value 'C:\\bBar-missing\\bbar.exe --background'`, { BBAR_TEST_AUTOSTART_HIVE: entry.hive })
  snapshot = await start()
  registered()
  assert.equal(mainWindow().Visible, false)
  check('旧启动路径失效：重启更新为当前可执行文件路径和后台参数')

  snapshot = await main.invoke('save_settings', { settings: { ...snapshot.settings, launchAtLogin: false } })
  assert.equal(snapshot.settings.launchAtLogin, false)
  assert(registrations().every(entry => entry.command === null))
  await stop()
  snapshot = await start()
  assert.equal(snapshot.settings.launchAtLogin, false)
  assert(registrations().every(entry => entry.command === null))
  check('关闭开机启动删除注册项，重启后保持关闭')

  snapshot = await main.invoke('save_settings', { settings: { ...snapshot.settings, launchAtLogin: true } })
  registered()
  assert.equal(snapshot.settings.launchAtLogin, true)
  assert.equal(snapshot.autostartError, null)
  check('重新开启立即登记，返回的设置与系统启动项一致')

  assert.deepEqual(registrations('bBar'), installedBefore)
  check('测试宿主使用独立 identifier，不改动日常安装版启动项')
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'
  report.error = error.stack
  process.exitCode = 1
  console.error(error)
} finally {
  await stop()
  removeRegistrations()
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'host.log'), hostLog)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`结果：${join(root, 'report.json')}`)
}
