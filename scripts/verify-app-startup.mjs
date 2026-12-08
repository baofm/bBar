import assert from 'node:assert/strict'
import { spawn, execFileSync } from 'node:child_process'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until } from './lib/webview-test.mjs'

const label = process.argv[2] ?? `run-${Date.now()}`
const expectedTitle = process.argv[3] ?? 'ChatGPT'
const output = resolve('artifacts/app-startup', label)
const data = join(output, `data-${Date.now()}`)
await mkdir(data, { recursive: true })
const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({
  theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F9', hideOnBlur: false,
  launchAtLogin: false, superPanel: { masterEnabled: false },
}))
db.close()
const measurements = []

const runs = label === 'before' ? ['first', 'restart', 'restart-again'] : ['first', 'restart', 'restart-again', 'outdated-cache', 'damaged-cache']
for (const run of runs) {
  if (run === 'outdated-cache') {
    const cache = JSON.parse(await readFile(join(data, 'apps-cache-v1.json'), 'utf8'))
    const stale = structuredClone(cache[0])
    stale.command.id = 'app:outdated-cache-probe'
    stale.command.title = 'BBarRemovedApplicationProbe'
    await writeFile(join(data, 'apps-cache-v1.json'), JSON.stringify([...cache.filter(entry => entry.command.title !== expectedTitle), stale]))
  } else if (run === 'damaged-cache') {
    await writeFile(join(data, 'apps-cache-v1.json'), '[{"command":')
  }
  const began = performance.now()
  const child = spawn(resolve('debug-review/bbar-test.exe'), [], {
    windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' },
  })
  let main, hostLog = ''
  child.stdout.on('data', bytes => { hostLog += bytes.toString() })
  child.stderr.on('data', bytes => { hostLog += bytes.toString() })
  try {
    const target = await until(async () => (await targets([data, join(process.env.LOCALAPPDATA, build.identifier)]))
      .find(t => t.type === 'page' && t.url === 'http://tauri.localhost/'), 'main webview', 30000)
    main = await connect(target)
    await until(() => main.evaluate('!!document.querySelector(".search-field input") && !!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), 'search input ready')
    const readyMs = Math.round(performance.now() - began)
    const initial = await main.invoke('get_snapshot')
    await main.invoke('set_window_hold', { enabled: true })
    const typed = performance.now()
    await main.evaluate(`(() => { const input = document.querySelector('.search-field input'); input.value = ${JSON.stringify(expectedTitle)}; input.dispatchEvent(new Event('input', { bubbles: true })); })()`)
    await until(() => main.evaluate(`Array.from(document.querySelectorAll('#grid-direct .command-tile')).some(e => e.textContent.trim() === ${JSON.stringify(expectedTitle)})`), 'application search result', 30000)
    const resultMs = Math.round(performance.now() - began)
    const inputToResultMs = Math.round(performance.now() - typed)
    await until(() => main.evaluate(`Array.from(document.querySelectorAll('#grid-direct .command-tile')).find(e => e.textContent.trim() === ${JSON.stringify(expectedTitle)})?.querySelector('img')?.naturalWidth >= 128`), 'high resolution icon', 30000)
    const iconMs = Math.round(performance.now() - began)
    const final = await main.invoke('get_snapshot')
    assert(final.commands.some(c => c.title === expectedTitle && c.kind === 'app'))
    assert(!final.commands.some(c => c.id === 'app:outdated-cache-probe'), 'Background scan must remove uninstalled apps from cached results')
    const measurement = { run, readyMs, resultMs, inputToResultMs, iconMs,
      availableWhenReady: initial.commands.some(c => c.title === expectedTitle && c.kind === 'app'),
      initialApps: initial.commands.filter(c => c.kind === 'app').length,
      finalApps: final.commands.filter(c => c.kind === 'app').length,
    }
    measurements.push(measurement)
    console.log(JSON.stringify(measurement))
    if (label !== 'before') {
      assert(inputToResultMs < 1500, 'Search must not wait several seconds for all application icons')
      if (run.startsWith('restart')) {
        assert(measurement.availableWhenReady, 'Cached apps must be available as soon as the search field is ready')
        assert(initial.commands.find(c => c.title === expectedTitle)?.icon, 'Restart must retain the high resolution icon')
      }
      await until(async () => {
        try {
          const cached = JSON.parse(await readFile(join(data, 'apps-cache-v1.json'), 'utf8'))
          return cached.some(entry => entry.command.title === expectedTitle && entry.command.icon)
        } catch (error) { if (error.code === 'ENOENT') return false; throw error }
      }, 'application catalog persisted')
    }
    const screenshot = await main.send('Page.captureScreenshot', { format: 'png' })
    await writeFile(join(output, `${run}.png`), Buffer.from(screenshot.data, 'base64'))
  } finally {
    main?.socket.close()
    execFileSync('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
    await writeFile(join(output, `${run}.log`), hostLog)
    await writeFile(join(output, 'report.json'), JSON.stringify({ build, data, expectedTitle, measurements }, null, 2))
  }
}
console.log(`Report: ${join(output, 'report.json')}`)
