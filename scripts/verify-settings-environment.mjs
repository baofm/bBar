import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { access, mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { parseArgs } from 'node:util'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const { values } = parseArgs({ options: {
  build: { type: 'string' }, executable: { type: 'string' }, output: { type: 'string' }, shared: { type: 'boolean', default: false },
  rounds: { type: 'string', default: '3' },
  cycles: { type: 'string', default: '10' },
} })
assert.ok(values.build && values.output, 'Pass --build metadata.json --output report-directory [--shared]')
const build = JSON.parse(await readFile(values.build, 'utf8'))
assert.equal(build.profile, 'release')
assert.match(build.identifier, /^dev\.bbar\.perf\d+$/)
const executable = resolve(values.executable ?? build.executable ?? 'debug-review/debug-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const rounds = Number(values.rounds)
assert.ok(Number.isInteger(rounds) && rounds > 0 && rounds <= 10)
const cycles = Number(values.cycles)
assert.ok(Number.isInteger(cycles) && cycles > 0 && cycles <= 100)
const root = resolve(values.output), data = join(process.env.APPDATA, build.identifier)
await assert.rejects(access(join(root, 'report.json')), { code: 'ENOENT' })
await mkdir(root, { recursive: true })
await assert.rejects(access(data), { code: 'ENOENT' })
await mkdir(data, { recursive: true })
const fixture = resolve('tests/fixtures/ui-probe')
const manifest = JSON.parse(await readFile(join(fixture, 'bbar.json'), 'utf8'))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL); CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO metadata VALUES(?,?)').run('bundled-seeded', '1')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false }, theme: 'light' }))
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
db.close()
const directories = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const report = { build, shared: values.shared, cycles, startedAt: new Date().toISOString(), rounds: [], checks: [],
  scope: `Release, one isolated profile per build, same seeded settings/plugin and local app catalog; CDP enabled equally. Process-tree private working set includes host growth. ${rounds} launches reuse each profile; no build runs during measurement. Not a long-duration leak test.` }
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const median = values => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)]
let host, main, settings, token, output = '', clients = []
async function client(target) { const value = await connect(target); clients.push(value); return value }
async function page(sessionToken) {
  const target = await until(async () => (await targets(directories)).find(t => t.url.includes(sessionToken.slice(7))), `page ${sessionToken}`)
  const connection = await client(target)
  await until(() => connection.evaluate('!!document.querySelector(".sidebar")'), 'settings ready')
  return connection
}
async function open(destination = { page: 'settings' }) {
  const started = performance.now()
  const session = await main.invoke('open_settings', { destination })
  token = session.token
  settings = await page(token)
  return performance.now() - started
}
const rpc = (command, args = {}) => settings.invoke('management_request', { command, args })
function snapshot() {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/settings-process-snapshot.ps1'), '-RootProcessId', String(host.pid)], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
  return JSON.parse(result.stdout)
}
async function measure() {
  await pause(1500)
  const samples = []
  for (let i = 0; i < 3; i++) { samples.push(snapshot()); if (i < 2) await pause(500) }
  return { samples, privateWorkingSetMiB: median(samples.map(s => s.privateWorkingSetBytes)) / 1048576,
    privateCommitMiB: median(samples.map(s => s.privateCommitBytes)) / 1048576,
    processCount: samples.at(-1).processCount }
}
function verifyGroups(sample, expected) {
  const browsers = sample.processes.filter(p => p.role === 'browser')
  const gpu = sample.processes.filter(p => p.role === 'gpu-process')
  assert.equal(browsers.length, expected, JSON.stringify(browsers))
  assert.equal(gpu.length, expected, JSON.stringify(gpu))
  return browsers.map(p => ({ pid: p.pid, profile: p.profile }))
}
async function closeSettings() {
  const closingToken = token
  await main.invoke('session_action', { token: closingToken, action: 'close' })
  await until(async () => !(await main.invoke('get_sessions')).some(s => s.session.token === closingToken), 'settings closed')
  await until(async () => !(await targets(directories)).some(t => t.url.includes(closingToken.slice(7))), 'settings target removed')
}
async function stop() {
  clients.forEach(c => c.socket.close()); clients = []
  if (host && host.exitCode === null) {
    // WebView2 can exit child processes while taskkill enumerates the tree,
    // producing a nonzero status even after successfully terminating the host.
    spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, encoding: 'utf8' })
    await until(() => host.exitCode !== null || host.signalCode !== null, 'isolated host stopped')
  }
}
try {
  for (let round = 0; round < rounds; round++) {
    output = ''
    const env = { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }
    delete env.WEBVIEW2_USER_DATA_FOLDER
    host = spawn(executable, [], { windowsHide: true, env, stdio: ['ignore', 'pipe', 'pipe'] })
    host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
    try {
      main = await client(await until(async () => (await targets(directories)).find(t => t.url === 'http://tauri.localhost/'), 'host', 30000))
      await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), 'launcher ready')
      const initial = await until(async () => { const s = await main.invoke('get_snapshot'); return s.commands.some(c => c.kind === 'app' && c.icon) && s }, 'app catalog')
      assert.equal(toNamespacedPath(initial.dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
      const entry = { round: round + 1, appCount: initial.commands.filter(c => c.kind === 'app').length }
      report.rounds.push(entry)
      entry.launcher = await measure()
      const hostBrowser = verifyGroups(entry.launcher.samples.at(-1), 1)[0].pid
      entry.openMs = await open()
      entry.settings = await measure()
      const groups = verifyGroups(entry.settings.samples.at(-1), values.shared ? 1 : 2)
      assert.ok(groups.some(g => g.pid === hostBrowser))
      if (values.shared) assert.ok(groups.every(g => !g.profile.includes('bbar.settings')))
      check(`round ${round + 1}: browser and GPU process sharing`, groups)
      await closeSettings()
      entry.closed = await measure()
      verifyGroups(entry.closed.samples.at(-1), 1)
      assert.ok((await main.invoke('search_commands', { query: '设置' })).length)
      entry.reopenMs = await open({ page: 'data' })
      await until(() => settings.evaluate('document.querySelector(".manager-content")?.dataset.page === "data"'), 'reopen destination')
      await main.invoke('detach_session', { token })
      await until(async () => (await main.invoke('get_session', { token })).lifecycle === 'detached', 'detached settings')
      assert.equal((await rpc('get_snapshot')).version, initial.version)
      entry.detached = await measure()
      verifyGroups(entry.detached.samples.at(-1), values.shared ? 1 : 2)
      check(`round ${round + 1}: close, recreate and detach preserve host and management`)
      if (round === rounds - 1) {
        await main.invoke('open_settings', { destination: { page: 'settings' } })
        assert.equal((await main.invoke('get_sessions')).filter(s => s.session.id === 'bbar.settings').length, 1)
        await rpc('patch_settings', { change: { theme: 'dark' } })
        await until(() => main.evaluate('document.documentElement.dataset.theme === "dark"'), 'theme sync')
        await rpc('patch_settings', { change: { theme: 'light' } })
        check('singleton reuse and detached settings save synchronize with host')
        await main.invoke('session_action', { token, action: 'minimize' })
        await until(async () => !(await main.invoke('get_session', { token })).visible, 'minimized settings')
        await main.invoke('session_action', { token, action: 'focus' })
        await until(async () => (await main.invoke('get_session', { token })).visible, 'restored settings')
        assert.ok((await rpc('get_snapshot')).version)
        check('detached minimize and restore preserve settings management')
        for (const pageName of ['plugins', 'apps', 'functions', 'shortcuts', 'running', 'schedules', 'panel-settings', 'data', 'updates', 'settings']) {
          await main.invoke('open_settings', { destination: { page: pageName } })
          await until(() => settings.evaluate(`document.querySelector('.manager-content')?.dataset.page === ${JSON.stringify(pageName)}`), `settings page ${pageName}`)
          assert.ok(await settings.evaluate('!!document.querySelector(".manager-content h1")'))
        }
        check('all ten settings pages render after sharing/reparenting')
        await main.evaluate('localStorage.setItem("settings-environment-probe", "host"); document.cookie="settings_environment_probe=host; path=/"')
        assert.equal(await settings.evaluate('localStorage.getItem("settings-environment-probe")'), null)
        assert.equal(await settings.evaluate('document.cookie.includes("settings_environment_probe=host")'), false)
        await settings.evaluate('localStorage.setItem("settings-environment-probe", "settings"); document.cookie="settings_environment_probe=settings; path=/"')
        assert.equal(await main.evaluate('localStorage.getItem("settings-environment-probe")'), 'host')
        assert.ok(await main.evaluate('document.cookie.includes("settings_environment_probe=host")'))
        check('host and settings localStorage and cookies remain separated by origin')
        await assert.rejects(() => settings.invoke('get_snapshot'))
        await assert.rejects(() => rpc('save_settings'))
        const command = (await main.invoke('get_snapshot')).commands.find(c => c.id === `plugin:${manifest.id}:main:open`)
        assert.ok(command)
        const executed = await main.invoke('execute_command', { id: command.id, query: '' })
        const target = await until(async () => (await targets(directories)).find(t => t.url.includes(executed.plugin.token.slice(7))), 'ordinary plugin')
        const ordinary = await client(target)
        await ordinary.evaluate('window.__BBAR_SYSTEM_SETTINGS__=true')
        await assert.rejects(() => ordinary.invoke('management_request', { command: 'get_snapshot', args: {} }))
        await assert.rejects(() => ordinary.invoke('open_settings', { destination: { page: 'settings' } }))
        assert.equal(await ordinary.evaluate('localStorage.getItem("settings-environment-probe")'), null)
        const ordinaryProcesses = snapshot()
        verifyGroups(ordinaryProcesses, values.shared ? 2 : 3)
        assert.ok(ordinaryProcesses.processes.some(p => p.role === 'browser' && p.profile.includes(manifest.id)))
        check('ordinary plugin retains independent profile and cannot forge management identity')
        await main.invoke('session_action', { token: executed.plugin.token, action: 'close' })
        // Same-origin navigation is allowed; navigation into the privileged host origin is not.
        const originalUrl = await settings.evaluate('location.href')
        await settings.send('Page.navigate', { url: 'http://tauri.localhost/' })
        await pause(300)
        // A cancelled navigation can also trigger the existing native load
        // failure handler, which removes the view. Check host-owned state and
        // CDP targets rather than evaluating inside a potentially closed view.
        const navigationState = await main.invoke('get_session', { token })
        const navigationTargets = await targets(directories)
        const remaining = navigationTargets.find(t => t.url.includes(token.slice(7)))
        if (remaining) assert.equal(remaining.url, originalUrl)
        assert.equal(navigationTargets.filter(t => t.url === 'http://tauri.localhost/').length, 1)
        assert.ok(['ready', 'failed'].includes(navigationState.runtime.state))
        check('settings cannot navigate into the host origin', navigationState.runtime)
        await closeSettings()
        entry.cycles = []
        for (let i = 0; i < cycles; i++) {
          await open({ page: i % 2 ? 'plugins' : 'settings' })
          await closeSettings()
          if (i === 0 || (i + 1) % 10 === 0 || i === cycles - 1) entry.cycles.push({ cycle: i + 1, ...snapshot() })
        }
        verifyGroups(entry.cycles.at(-1), 1)
        check(`${cycles} close/reopen cycles remove old settings targets and retain one host browser`)
        await open()
        const crashingToken = token
        void settings.send('Page.crash', {}, 2000).catch(() => {})
        const failed = await until(async () => { const s = await main.invoke('get_session', { token: crashingToken }); return s.runtime.state === 'failed' && s }, 'renderer crash reported', 15000)
        assert.equal(failed.runtime.kind, 'crash')
        assert.ok((await main.invoke('search_commands', { query: '设置' })).length)
        await main.invoke('session_action', { token: crashingToken, action: 'reload' })
        const recovered = await until(async () => (await main.invoke('get_sessions')).find(s => s.session.id === 'bbar.settings' && s.session.token !== crashingToken && s.runtime.state === 'ready'), 'settings recovered')
        token = recovered.session.token
        settings = await page(token)
        assert.ok((await rpc('get_snapshot')).version)
        check('settings renderer crash leaves host responsive and settings can reload')
      }
      await closeSettings()
      console.log(JSON.stringify({ round: round + 1, launcherMiB: entry.launcher.privateWorkingSetMiB, settingsMiB: entry.settings.privateWorkingSetMiB, openMs: entry.openMs }))
    } finally {
      await stop()
      await writeFile(join(root, `round-${round + 1}.log`), output)
    }
  }
  report.summary = Object.fromEntries(['launcher', 'settings', 'closed', 'detached'].map(stage => [stage, {
    privateWorkingSetMiB: median(report.rounds.map(r => r[stage].privateWorkingSetMiB)),
    privateCommitMiB: median(report.rounds.map(r => r[stage].privateCommitMiB)),
    processCount: median(report.rounds.map(r => r[stage].processCount)),
  }]))
  report.summary.openMs = median(report.rounds.map(r => r.openMs))
  report.summary.reopenMs = median(report.rounds.map(r => r.reopenMs))
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; process.exitCode = 1; console.error(error)
} finally {
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(JSON.stringify({ passed: report.passed, summary: report.summary, report: join(root, 'report.json') }))
}
