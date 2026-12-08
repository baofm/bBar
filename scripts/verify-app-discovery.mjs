import assert from 'node:assert/strict'
import { spawn, execFileSync } from 'node:child_process'
import { mkdir, mkdtemp, readFile, rename, rm, rmdir, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until } from './lib/webview-test.mjs'

const output = resolve(`artifacts/app-discovery/live-${Date.now()}`)
const data = join(output, 'data')
await mkdir(data, { recursive: true })
const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({
  theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F9', hideOnBlur: false,
  launchAtLogin: false, superPanel: { masterEnabled: false },
}))
db.close()

const child = spawn(resolve('debug-review/bbar-test.exe'), [], {
  windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'],
  env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' },
})
let hostOutput = ''
child.stdout.on('data', bytes => { hostOutput += bytes.toString() })
child.stderr.on('data', bytes => { hostOutput += bytes.toString() })
const probe = `BBarDiscoveryProbe${Date.now()}`
const checks = []
let main, directory, original, renamed
try {
  const target = await until(async () => (await targets([data, join(process.env.LOCALAPPDATA, build.identifier)]))
    .find(t => t.type === 'page' && t.url === 'http://tauri.localhost/'), 'main webview', 30000)
  main = await connect(target)
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), 'launcher ready')
  await main.invoke('set_window_hold', { enabled: true })
  const apps = async () => (await main.invoke('get_snapshot')).commands.filter(c => c.kind === 'app')
  const startup = await until(async () => { const value = await apps(); return value.length && value }, 'initial discovery', 30000)
  const expectedTitle = process.argv[2] ?? startup[0].title
  const expectedApp = startup.find(c => c.title === expectedTitle)
  assert(expectedApp, `Installed app ${expectedTitle} must be discoverable without manual refresh`)
  checks.push({ name: `${expectedTitle} discovered on startup`, passed: true, command: expectedApp.id })

  const query = async text => {
    await main.evaluate(`(() => { const input = document.querySelector('.search-field input'); input.value = ${JSON.stringify(text)}; input.dispatchEvent(new Event('input', { bubbles: true })); })()`)
    await until(() => main.evaluate('document.querySelector(".launcher-content").getAttribute("aria-busy") === "false"'), 'search settled')
  }
  const titles = () => main.evaluate('Array.from(document.querySelectorAll("#grid-direct .command-tile")).map(e => e.textContent.trim())')
  await query(expectedTitle)
  await until(async () => (await titles()).includes(expectedTitle), 'installed application search result')
  await main.evaluate(`window.__appDiscoveryFrames = { stopped: false, empty: 0 }; (() => { const tick = () => { if (window.__appDiscoveryFrames.stopped) return; if (!Array.from(document.querySelectorAll('#grid-direct .command-tile')).some(e => e.textContent.trim() === ${JSON.stringify(expectedTitle)})) window.__appDiscoveryFrames.empty++; requestAnimationFrame(tick); }; requestAnimationFrame(tick); })()`)

  const programs = join(process.env.APPDATA, 'Microsoft/Windows/Start Menu/Programs')
  directory = await mkdtemp(join(programs, 'bBar-discovery-test-'))
  original = join(directory, `${probe}.lnk`)
  renamed = join(directory, `${probe}Renamed.lnk`)
  const started = Date.now()
  execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
    '$link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:BBAR_PROBE_SHORTCUT); $link.TargetPath = Join-Path $env:SystemRoot "System32/calc.exe"; $link.Save()'], {
    windowsHide: true, stdio: 'pipe', env: { ...process.env, BBAR_PROBE_SHORTCUT: original },
  })
  await until(async () => (await apps()).some(c => c.title === probe), 'new shortcut automatically discovered', 30000)
  assert((await titles()).includes(expectedTitle))
  const emptyFrames = await main.evaluate('window.__appDiscoveryFrames.stopped = true; window.__appDiscoveryFrames.empty')
  assert.equal(emptyFrames, 0, 'Existing results should stay visible during background scans')
  checks.push({ name: 'New shortcut discovered without restart or manual refresh', passed: true, elapsedMs: Date.now() - started, emptyFrames })

  const iconBefore = await until(async () => (await apps()).find(c => c.title === probe)?.icon, 'probe icon loaded')
  const multiQuery = process.argv[3] ?? 'vs'
  await query(multiQuery)
  await until(async () => (await titles()).length >= 2, 'multiple keyboard-selectable results')
  await main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'ArrowRight', code: 'ArrowRight', windowsVirtualKeyCode: 39 })
  await main.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'ArrowRight', code: 'ArrowRight', windowsVirtualKeyCode: 39 })
  const selected = () => main.evaluate('document.querySelector("#grid-direct .command-tile.selected")?.textContent.trim()')
  const second = (await titles())[1]
  await until(async () => (await selected()) === second, 'second result selected with keyboard')
  execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
    '$link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:BBAR_PROBE_SHORTCUT); $link.IconLocation = (Join-Path $env:SystemRoot "explorer.exe") + ",0"; $link.Save()'], {
    windowsHide: true, stdio: 'pipe', env: { ...process.env, BBAR_PROBE_SHORTCUT: original },
  })
  await until(async () => {
    const icon = (await apps()).find(c => c.title === probe)?.icon
    return icon && icon !== iconBefore
  }, 'changed shortcut icon loaded in background', 30000)
  await main.evaluate('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))')
  assert.equal(await selected(), second, 'Icon updates must preserve keyboard selection')
  checks.push({ name: 'Background icon changes preserve keyboard selection', passed: true })

  await query(probe)
  await until(async () => (await titles()).includes(probe), 'new shortcut searchable')
  const manualRefresh = main.invoke('refresh_apps')
  await rename(original, renamed)
  await manualRefresh
  await until(async () => {
    const value = await apps()
    return value.some(c => c.title === `${probe}Renamed`) && !value.some(c => c.title === probe)
  }, 'rename wins over concurrent manual refresh', 30000)
  await until(async () => (await titles()).includes(`${probe}Renamed`), 'active query updated after rename')
  checks.push({ name: 'Rename updates active search during concurrent manual refresh', passed: true })

  await rm(renamed)
  await until(async () => !(await apps()).some(c => c.title.startsWith(probe)), 'removed shortcut disappears automatically', 30000)
  await until(async () => (await titles()).length === 0, 'removed shortcut disappears from active search')
  checks.push({ name: 'Removed shortcut disappears without restart', passed: true })
  await query(expectedTitle)
  await until(async () => (await titles()).includes(expectedTitle), 'installed application remains available')
  await until(() => main.evaluate('!!document.querySelector("#grid-direct img")'), 'application icon hydrated')
  await main.evaluate('Promise.all(Array.from(document.querySelectorAll("#grid-direct img")).map(image => image.decode()))')
  const dimensions = await main.evaluate(`(() => { const image = document.querySelector('#grid-direct img'); return { width: image.naturalWidth, height: image.naturalHeight }; })()`)
  assert(dimensions.width >= 128)
  const screenshot = await main.send('Page.captureScreenshot', { format: 'png' })
  await writeFile(join(output, 'search.png'), Buffer.from(screenshot.data, 'base64'))
  assert(!/监听.*失败|无法监听应用目录/.test(hostOutput), hostOutput)
  checks.push({ name: 'Windows watchers initialized and application icon retained', passed: true, dimensions })
  console.log(JSON.stringify({ output, checks }, null, 2))
} catch (error) {
  checks.push({ name: 'verification error', passed: false, error: error.stack })
  throw error
} finally {
  if (original) await rm(original, { force: true })
  if (renamed) await rm(renamed, { force: true })
  if (directory) await rmdir(directory)
  main?.socket.close()
  execFileSync('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  await writeFile(join(output, 'report.json'), JSON.stringify({ build, checks }, null, 2))
  await writeFile(join(output, 'host.log'), hostOutput)
}
