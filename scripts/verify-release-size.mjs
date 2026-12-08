import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile, access } from 'node:fs/promises'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'
import { resolve, join, toNamespacedPath } from 'node:path'
import { connect, connectSettings, targets, until, pause } from './lib/webview-test.mjs'

// Run after build-test-host.mjs --release-performance. Each build uses a fresh
// application identifier, so Release ignores BBAR_DATA_DIR without touching user data.
assert.ok(process.argv[2], 'Pass the directory containing an isolated Release build.json and bbar-test.exe')
const buildRoot = resolve(process.argv[2]), build = JSON.parse(await readFile(join(buildRoot, 'build.json'), 'utf8'))
assert.equal(build.profile, 'release')
assert.match(build.identifier, /^dev\.bbar\.perf\d+$/)
const executable = join(buildRoot, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const data = join(process.env.APPDATA, build.identifier)
await assert.rejects(access(data), { code: 'ENOENT' })
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const report = {
  build, startedAt: new Date().toISOString(), startupMs: [], settingsMs: [], searchSamples: [], checks: [],
  definitions: {
    startup: 'Five process starts using one isolated profile; round one has a new database, later rounds reuse the app cache. Includes CDP discovery and polling. OS caches are not cleared.',
    search: '300 IPC calls after the app catalog is available, using six repeated queries; includes serialization and IPC time. No concurrent build should run during measurement.',
    settings: 'Time from open_settings to the settings sidebar becoming available, including CDP discovery and polling.',
    scope: 'Local comparison, not a statistical performance guarantee or full desktop regression.',
  },
}
const summary = values => { const s = [...values].sort((a,b) => a-b); return { count:s.length, p50:s[Math.ceil(s.length*.5)-1], p95:s[Math.ceil(s.length*.95)-1], max:s.at(-1) } }
const directories = [data, join(process.env.LOCALAPPDATA, build.identifier)]
try {
  for (let round = 0; round < 5; round++) {
    const started = performance.now(), clients = []
    const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore','pipe','pipe'] })
    let log = ''
    host.stdout.on('data', b => log += b); host.stderr.on('data', b => log += b)
    try {
      const main = await connect(await until(async () => (await targets(directories)).find(t => t.url === 'http://tauri.localhost/'), 'release host', 30000)); clients.push(main)
      await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), 'launcher ready')
      report.startupMs.push(performance.now() - started)
      assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
      await until(async () => (await main.invoke('get_snapshot')).commands.some(c => c.kind === 'app' && c.icon), 'app catalog')
      await pause(500)
      const samples = await main.evaluate(`(async () => {
        const samples = [], queries = ['设置', 'jsb', 'notepad', '1+2', 'bbar', 'zzzz-no-match'];
        for (let i = 0; i < 60; i++) {
          const query = queries[i % queries.length], start = performance.now();
          const result = await window.__TAURI_INTERNALS__.invoke('search_commands', { query });
          samples.push({ query, ms: performance.now() - start, results: result.length });
        }
        return samples;
      })()`)
      assert.ok(samples.some(s => s.query === '设置' && s.results > 0))
      report.searchSamples.push(...samples)
      const settingsStart = performance.now()
      const settings = await connectSettings(main, directories); clients.push(settings)
      report.settingsMs.push(performance.now() - settingsStart)
      const snapshot = await settings.invoke('get_snapshot')
      assert.ok(snapshot.commands.every(c => c.icon === null))
      await settings.invoke('patch_settings', { change: { showRecent: !snapshot.settings.showRecent } })
      await until(() => settings.evaluate(`document.querySelector('[aria-label="显示最近使用"]').getAttribute('aria-checked') === '${!snapshot.settings.showRecent}'`), 'settings saved')
      await settings.evaluate(`[...document.querySelectorAll('.sidebar nav button')].find(b => b.textContent.includes('本地应用')).click()`)
      await until(() => settings.evaluate('[...document.querySelectorAll(".application-open img")].some(i => i.complete && i.naturalWidth > 0)'), 'app icons')
      report.checks.push(`round ${round + 1}: startup, search, settings save, app icons`)
      console.log(JSON.stringify({ round:round+1, startupMs:report.startupMs.at(-1), settingsMs:report.settingsMs.at(-1), search:summary(samples.map(s=>s.ms)) }))
    } finally {
      clients.forEach(c => c.socket.close())
      if (host.exitCode === null) {
        const exited = new Promise(resolve => host.once('exit', resolve))
        const stopped = spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, encoding: 'utf8' })
        assert.equal(stopped.status, 0, stopped.stderr)
        await exited
      }
      await writeFile(join(buildRoot, `smoke-${round}.log`), log)
      await pause(250)
    }
  }
  report.startup = summary(report.startupMs)
  report.settings = summary(report.settingsMs)
  report.search = summary(report.searchSamples.map(s => s.ms))
  report.passed = true
} catch (error) { report.passed = false; report.error = error.stack; process.exitCode = 1; console.error(error) }
finally {
  report.finishedAt = new Date().toISOString()
  await writeFile(join(buildRoot, 'smoke.json'), JSON.stringify(report, null, 2))
  console.log(JSON.stringify({ passed:report.passed, startup:report.startup, settings:report.settings, search:report.search }))
}
