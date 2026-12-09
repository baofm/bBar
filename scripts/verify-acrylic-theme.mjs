import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { reviewBuild } from './lib/test-host.mjs'
import { connect, connectSettings, targets, until, pause } from './lib/webview-test.mjs'

const { build, executable } = await reviewBuild()
const root = resolve(`artifacts/settings-acrylic/${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO metadata VALUES(?,?)').run('bundled-seeded', '1')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', hideOnBlur: false, launchAtLogin: false, shortcut: 'Ctrl+Alt+Shift+F10', superPanel: { masterEnabled: false } }))
db.close()
const directories = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const report = { build, checks: [] }, clients = []
let host, backdrop, main, settings, output = ''
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const saved = async () => (await main.invoke('get_snapshot')).settings
async function client(target) { const connection = await connect(target); clients.push(connection); return connection }
const styles = `(() => { const bg = selector => { const el = document.querySelector(selector); return el ? getComputedStyle(el).backgroundColor : null }; return { material: document.documentElement.dataset.material, theme: document.documentElement.dataset.theme, color: document.documentElement.dataset.themeColor || 'ocean', root: bg('html'), body: bg('body'), shell: bg('.app-shell'), viewport: bg('.plugin-viewport'), bar: bg('.topbar'), settings: bg('.settings-plugin'), opacity: document.documentElement.style.getPropertyValue('--acrylic-opacity') } })()`
function native(script, args = []) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', script), '-ProcessId', String(host.pid), ...args], { windowsHide: true, encoding: 'utf8', timeout: 15000 })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout
}
function windowHandle(detached = false) {
  const windows = [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat()
  return windows.find(window => detached ? window.Title.includes('bBar 设置') : window.Title === 'bBar').Handle
}
async function startBackdrop(handle, name) {
  const directory = join(root, name)
  backdrop = spawn('powershell.exe', ['-STA', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-material-probe.ps1'), '-ProcessId', String(host.pid), '-WindowHandle', String(handle), '-OutputDirectory', directory, '-Action', 'backdrop'], { windowsHide: true, stdio: 'ignore' })
  backdrop.directory = directory
  await until(async () => { try { return await readFile(join(directory, 'ready'), 'utf8') } catch { return false } }, 'native backdrop')
}
async function stopBackdrop() {
  if (!backdrop) return
  await writeFile(join(backdrop.directory, 'stop'), 'stop')
  await until(() => backdrop.exitCode !== null, 'native backdrop stopped')
  backdrop = undefined
}
async function capture(name, handle) {
  const result = JSON.parse(native('window-material-probe.ps1', ['-WindowHandle', String(handle), '-OutputDirectory', join(root, name)]))
  assert.equal(result.backdrop, 3)
  return result
}
async function verifyLayers(shell = main) {
  await until(() => shell.evaluate('!!document.querySelector(".settings-open")'), 'settings shell ready')
  const hostStyle = await shell.evaluate(styles), pageStyle = await settings.evaluate(styles)
  for (const value of [hostStyle, pageStyle]) {
    assert.equal(value.material, 'acrylic')
    assert.equal(value.root, 'rgba(0, 0, 0, 0)')
    assert.equal(value.body, 'rgba(0, 0, 0, 0)')
  }
  assert.equal(hostStyle.shell, 'rgba(0, 0, 0, 0)')
  assert.equal(hostStyle.viewport, 'rgba(0, 0, 0, 0)')
  assert.equal(hostStyle.bar, pageStyle.settings)
  assert.equal(hostStyle.opacity, pageStyle.opacity)
  return { host: hostStyle, page: pageStyle }
}
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => output += bytes); host.stderr.on('data', bytes => output += bytes)
  main = await client(await until(async () => (await targets(directories)).find(t => t.url === 'http://tauri.localhost/'), 'main webview', 30000))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), 'launcher ready')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold', { enabled: true })
  await main.evaluate('document.querySelector(".brand-button").click()')
  await until(() => main.evaluate('!!document.querySelector(".settings-open")'), 'settings opened from launcher')
  settings = await connectSettings(main, directories); clients.push(settings)
  await until(() => settings.evaluate('!!document.querySelector("#acrylic-transparency")'), 'appearance controls')
  const handle = windowHandle()
  await settings.invoke('patch_settings', { change: { acrylicTransparency: 60 } })
  await settings.invoke('patch_settings', { change: { floatingBall: true } })
  const ball = await client(await until(async () => (await targets(directories)).find(t => t.url.includes('window=floating-ball')), 'floating ball'))
  assert.equal((await ball.invoke('get_window_appearance')).material, 'solid')
  const token = (await main.invoke('get_sessions')).find(entry => entry.session.id === 'bbar.settings').session.token
  const rounds = Number(process.env.ACRYLIC_ROUNDS || 16)
  async function runRounds(mode, shell, handle) {
    await startBackdrop(handle, `${mode}-backdrop`)
    for (let round = 0; round < rounds; round++) {
      const themeColor = ['ocean','neutral','emerald','amber'][Math.floor(round / 4) % 4]
      const amount = [45,70,90,100][round % 4]
      await settings.invoke('patch_settings', { change: { themeColor } })
      await settings.evaluate(`document.querySelectorAll('.theme-choice')[1].click()`)
      await until(async () => (await saved()).theme === 'light', 'light theme saved')
      await until(() => settings.evaluate('!document.querySelector("#acrylic-transparency").disabled'), 'slider enabled')
      await settings.evaluate(`(async () => {
        const slider = document.querySelector('#acrylic-transparency'); slider.focus();
        for (const value of [0,80,20,95,10,${amount}]) {
          slider.value = value; slider.dispatchEvent(new Event('input', { bubbles: true }));
          await new Promise(resolve => setTimeout(resolve, 8));
        }
        slider.dispatchEvent(new Event('${round % 2 ? 'blur' : 'change'}', { bubbles: true }));
        document.querySelectorAll('.theme-choice')[0].click();
      })()`)
      await until(async () => { const s = await saved(); return s.theme === 'dark' && s.acrylicTransparency === amount }, 'dark and transparency saved')
      await pause(300)
      const layers = await verifyLayers(shell)
      assert.ok(Math.abs(Number(layers.host.opacity) - (1-amount/100)) < .0001, JSON.stringify(layers))
      const nativeState = await capture(`${mode}-${String(round).padStart(2,'0')}-${themeColor}-${amount}`, handle)
      assert.equal(nativeState.foreground, handle, 'capture must not activate or refocus the window')
      assert.ok(nativeState.backdropContrast > 70, `Visible acrylic lost: ${JSON.stringify(nativeState)}`)
      assert.equal((await ball.invoke('get_window_appearance')).material, 'solid')
      check(`${mode} round ${round + 1}: light / slider ${amount} / dark`, { color: themeColor, layers, native: nativeState })
    }
    await stopBackdrop()
  }
  await runRounds('embedded', main, handle)
  await main.invoke('detach_session', { token })
  const shell = await client(await until(async () => (await targets(directories)).find(t => t.url.includes('window=plugin')), 'detached shell'))
  await verifyLayers(shell)
  await runRounds('detached', shell, windowHandle(true))
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; process.exitCode = 1; console.error(error)
  if (main) report.hostStyles = await main.evaluate(styles).catch(() => null)
  if (settings) report.pageStyles = await settings.evaluate(styles).catch(() => null)
} finally {
  if (backdrop) { await writeFile(join(backdrop.directory, 'stop'), 'stop'); backdrop.kill() }
  clients.forEach(connection => connection.socket.close())
  if (host && host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, encoding: 'utf8' })
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`Report: ${join(root, 'report.json')}`)
}
