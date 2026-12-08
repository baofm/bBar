import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { dirname, join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until } from './lib/webview-test.mjs'

// This check creates its own plugin registry and only runs an isolated Debug host.
const executable = resolve(process.argv[2] || 'debug-review/bbar-test.exe')
const build = JSON.parse(await readFile(join(dirname(executable), 'build.json'), 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const output = resolve(`artifacts/sub-input-keys/run-${Date.now()}`)
const data = join(output, 'data')
await mkdir(data, { recursive: true })
const defaults = ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Enter', 'ContextMenu', 'F5', 'Shift+F10']
const claimed = ['ArrowDown', 'Enter', 'Tab', 'Shift+Tab', 'Shift+ArrowDown', 'ArrowRight', 'Ctrl+C']
const report = { build, dataDir: data, scope: 'Isolated Tauri/WebView2 host, trusted CDP keyboard input, fixture plugins', checks: [] }
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec(`CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);
  CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL)`)
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({
  shortcut: 'Ctrl+Alt+Shift+F11', hideOnBlur: false, autoPasteSeconds: -1, launchAtLogin: false,
  superPanel: { masterEnabled: false },
}))
for (const mode of ['ordinary', 'claimed']) {
  const root = join(output, mode)
  await mkdir(root)
  const manifest = {
    schemaVersion: 2, id: `test.bbar.keys-${mode}`, name: `keys-${mode}`, version: '1.0.0',
    engines: { bbar: '>=0.1.3, <1.0.0', api: '2' }, main: 'index.html', permissions: [],
    instance: { mode: 'single' },
    features: [{ code: 'test', title: `keys-${mode}`, instructions: [{ id: 'open', label: `keys-${mode}`, trigger: { type: 'command' } }] }],
  }
  await writeFile(join(root, 'bbar.json'), JSON.stringify(manifest))
  await writeFile(join(root, 'index.html'), '<!doctype html><meta charset="utf-8"><h1>Keyboard fixture</h1><button>Plugin control</button><script src="app.js"></script>')
  await writeFile(join(root, 'app.js'), `window.received = []; window.latestInput = '';
    bbar.onSubInputChange(value => window.latestInput = value);
    document.addEventListener('bbar-sub-input-key', event => received.push({ ...event.detail, value: latestInput }));
    bbar.onReady(async () => {
      await bbar.setHeight(400);
      await bbar.configureSubInput({ visible: true, placeholder: 'key-review'${mode === 'claimed' ? ', forwardKeys: ' + JSON.stringify(claimed) : ''} });
    });`)
  db.prepare('INSERT INTO plugins VALUES(?,?,?,1,?)').run(manifest.id, JSON.stringify(manifest), root, 'directory')
}
db.close()

const host = spawn(executable, [], {
  windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'],
  env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' },
})
let logs = ''
host.stdout.on('data', value => logs += value)
host.stderr.on('data', value => logs += value)
const connections = []
const discover = () => {
  if (host.exitCode !== null) throw new Error(`Test host exited with code ${host.exitCode}: ${logs}`)
  return targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
}
async function connection(target) { const cdp = await connect(target); connections.push(cdp); return cdp }
const check = (name, evidence) => { report.checks.push({ name, evidence }); console.log(`PASS ${name}`) }
let main

async function open(mode) {
  await main.evaluate(`{
    const input = document.querySelector('.search-field input');
    input.value = ${JSON.stringify('keys-' + mode)}; input.dispatchEvent(new Event('input', { bubbles: true }));
  }`)
  await until(() => main.evaluate(`!![...document.querySelectorAll('.command-activate')].find(button => button.textContent.includes(${JSON.stringify('keys-' + mode)}) && button.getAttribute('aria-disabled') !== 'true')`), `search ${mode}`)
  await main.evaluate(`[...document.querySelectorAll('.command-activate')].find(button => button.textContent.includes(${JSON.stringify('keys-' + mode)})).click()`)
  const session = await until(async () => (await main.invoke('get_sessions')).find(item => item.session.id.endsWith(mode) && item.runtime.state === 'ready'), `ready ${mode}`)
  await main.invoke('session_action', { token: session.session.token, action: 'focus' })
  await until(async () => (await main.invoke('get_session', { token: session.session.token })).visible, 'plugin visible')
  const page = await connection(await until(async () => (await discover()).find(item => item.url.includes(session.session.token.slice(7))), `page ${mode}`))
  await until(() => main.evaluate('document.querySelector(".search-field input")?.placeholder === "key-review"'), 'plugin shell ready')
  return { page, token: session.session.token }
}

async function instrument(shell) {
  await shell.evaluate(`window.keyChecks = []; window.addEventListener('keydown', event => {
    keyChecks.push({ key: event.key, shift: event.shiftKey, prevented: event.defaultPrevented });
  });`)
}
async function press(shell, page, key, shift = false, caret = 2) {
  await page.evaluate('bbar.setSubInput("sample query")')
  await until(() => shell.evaluate('document.querySelector(".search-field input")?.value === "sample query"'), 'sub input value')
  await page.evaluate('bbar.focusSubInput()')
  await until(() => shell.evaluate('document.activeElement === document.querySelector(".search-field input")'), 'sub input focus')
  await page.evaluate('received = []')
  await shell.evaluate(`keyChecks = []; document.querySelector('.search-field input').setSelectionRange(${caret},${caret})`)
  const code = { Tab: 9, ArrowDown: 40, ArrowUp: 38, ArrowRight: 39, Enter: 13 }[key]
  const params = { key, code: key, windowsVirtualKeyCode: code, modifiers: shift ? 8 : 0 }
  await shell.send('Input.dispatchKeyEvent', { type: 'keyDown', ...params })
  await shell.send('Input.dispatchKeyEvent', { type: 'keyUp', ...params })
  return until(() => shell.evaluate(`(() => {
    if (!keyChecks.length) return null;
    const input = document.querySelector('.search-field input');
    return { ...keyChecks.at(-1), focused: document.activeElement === input, start: input.selectionStart, end: input.selectionEnd };
  })()`), 'key dispatched')
}

async function nativeEditing(shell, page, label) {
  for (const shift of [false, true]) {
    const state = await press(shell, page, 'Tab', shift)
    assert.equal(state.prevented, false)
    assert.equal(state.focused, false)
    check(`${label}: ${shift ? 'Shift+Tab' : 'Tab'} moves focus`, state)
  }
  for (const [key, caret, expected] of [['ArrowDown', 2, [2, 12]], ['ArrowUp', 8, [0, 8]]]) {
    const state = await press(shell, page, key, true, caret)
    assert.equal(state.prevented, false)
    assert.deepEqual([state.start, state.end], expected)
    assert.deepEqual(await page.evaluate('received'), [])
    check(`${label}: Shift+${key} selects text`, state)
  }
}

async function forwarded(shell, page, label) {
  for (const [key, shift] of [['Tab', false], ['Tab', true], ['ArrowDown', true], ['ArrowRight', false]]) {
    const state = await press(shell, page, key, shift, 12)
    assert.equal(state.prevented, true)
    assert.equal(state.focused, true)
    const received = await until(async () => (await page.evaluate('received'))[0], 'forwarded event')
    assert.equal(received.key, key)
    assert.equal(received.shiftKey, shift)
    assert.equal(received.value, 'sample query')
    check(`${label}: ${shift ? 'Shift+' : ''}${key} reaches the claiming plugin`, state)
  }
}

try {
  main = await connection(await until(async () => (await discover()).find(item => item.url === 'http://tauri.localhost/'), 'main host', 60000))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".boot-state")'), 'host ready')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold', { enabled: true })
  await instrument(main)
  const ordinary = await open('ordinary')
  assert.ok((await ordinary.page.evaluate('bbar.getCapabilities()')).features.includes('input.forwardKeys'))
  assert.deepEqual((await main.invoke('get_session', { token: ordinary.token })).subInputForwardKeys, defaults)
  await nativeEditing(main, ordinary.page, 'embedded default')
  await main.invoke('detach_session', { token: ordinary.token })
  const detached = await connection(await until(async () => (await discover()).find(item => item.url.includes('window=plugin')), 'detached shell'))
  await until(() => detached.evaluate('!!document.querySelector(".search-field input")'), 'detached input')
  await instrument(detached)
  await nativeEditing(detached, ordinary.page, 'detached default')

  const opted = await open('claimed')
  assert.deepEqual((await main.invoke('get_session', { token: opted.token })).subInputForwardKeys, claimed)
  await forwarded(main, opted.page, 'embedded opted in')
  await nativeEditing(detached, ordinary.page, 'other instance remains native')
  await ordinary.page.evaluate(`bbar.configureSubInput({ forwardKeys: ${JSON.stringify(claimed)} })`)
  await until(async () => (await detached.invoke('get_session')).subInputForwardKeys.includes('Tab'), 'detached configuration')
  await forwarded(detached, ordinary.page, 'detached opted in')

  await opted.page.evaluate('bbar.configureSubInput({ forwardKeys: [] })')
  await opted.page.evaluate('bbar.configureSubInput({ placeholder: "updated" })')
  assert.deepEqual((await main.invoke('get_session', { token: opted.token })).subInputForwardKeys, [])
  await until(() => main.evaluate('document.querySelector(".search-field input")?.placeholder === "updated"'), 'configuration rendered')
  await nativeEditing(main, opted.page, 'cleared configuration')
  await assert.rejects(main.invoke('forward_sub_input_key', {
    token: opted.token, value: 'sample query', event: { key: 'Tab', ctrlKey: false, shiftKey: false, altKey: false, metaKey: false },
  }), /未接管/)
  const before = await main.invoke('get_session', { token: opted.token })
  await assert.rejects(opted.page.evaluate('bbar.configureSubInput({ placeholder: "must not apply", forwardKeys: ["Escape"] })'))
  const after = await main.invoke('get_session', { token: opted.token })
  assert.equal(after.subInputPlaceholder, before.subInputPlaceholder)
  assert.deepEqual(after.subInputForwardKeys, [])
  check('invalid configuration is atomic and backend rejects unclaimed keys')
  report.passed = true
} catch (error) {
  report.passed = false
  report.error = error.stack
  if (main) {
    report.sessions = await main.invoke('get_sessions').catch(() => null)
    report.main = await main.evaluate('document.body.innerText').catch(() => null)
  }
  console.error(error)
  process.exitCode = 1
} finally {
  for (const cdp of connections) cdp.socket.close()
  if (host.exitCode === null) {
    const stopped = new Promise(resolve => host.once('close', resolve))
    spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
    await stopped
  }
  await writeFile(join(output, 'host.log'), logs)
  await writeFile(join(output, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`Report: ${join(output, 'report.json')}`)
}
