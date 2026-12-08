// Isolated Release A/B measurement and executable-level worker/MCP acceptance.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { access, mkdir, readFile, writeFile, unlink } from 'node:fs/promises'
import { createHash } from 'node:crypto'
import { join, resolve } from 'node:path'
import { parseArgs } from 'node:util'
import { DatabaseSync } from 'node:sqlite'
import { Client } from '@modelcontextprotocol/sdk/client/index.js'
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js'
import { connect, connectSettings, targets, until, pause } from './lib/webview-test.mjs'

const { values } = parseArgs({ options: {
  build: { type: 'string' }, output: { type: 'string' }, schemas: { type: 'string' },
  workers: { type: 'boolean', default: false },
  resume: { type: 'boolean', default: false },
} })
assert.ok(values.build && values.output && values.schemas, 'Pass --build <directory> --output <directory> --schemas <json array>')
const buildRoot = resolve(values.build), root = resolve(values.output)
const build = JSON.parse(await readFile(join(buildRoot, 'build.json'), 'utf8'))
assert.equal(build.profile, 'release')
assert.match(build.identifier, /^dev\.bbar\.perf\d+$/)
const executable = join(buildRoot, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const data = join(process.env.APPDATA, build.identifier), local = join(process.env.LOCALAPPDATA, build.identifier)
if (!values.resume) {
  await assert.rejects(access(data), { code: 'ENOENT' })
  await assert.rejects(access(join(root, 'report.json')), { code: 'ENOENT' })
}
await mkdir(root, { recursive: true }); await mkdir(data, { recursive: true })
const schemas = JSON.parse(await readFile(values.schemas, 'utf8'))
assert.ok(schemas.length > 0 && schemas.length <= 50)
const plugin = join(root, 'plugin'), id = 'test.memory.schemas', commandId = `plugin:${id}:main:open`
await mkdir(plugin, { recursive: true })
const manifest = {
  schemaVersion: 2, id, name: 'Memory acceptance', version: '1.0.0', main: 'index.html',
  engines: { bbar: '>=0.2.0, <1.0.0', api: '2' }, permissions: ['tools:register'],
  features: [{ code: 'main', title: 'Memory acceptance', background: true, instructions: [{ id: 'open', label: 'Memory acceptance', trigger: { type: 'command' } }] }],
  tools: schemas.map((inputSchema, index) => ({ name: `sample${index}`, title: `Sample ${index}`, description: 'Memory measurement schema', commandId, inputSchema })),
}
await writeFile(join(plugin, 'bbar.json'), JSON.stringify(manifest))
await writeFile(join(plugin, 'index.html'), '<!doctype html><meta charset="utf-8"><script src="app.js"></script>')
await writeFile(join(plugin, 'app.js'), `bbar.tools.onCall(async({arguments:args,signal})=>{if(args.wait)await new Promise((resolve,reject)=>{const timer=setTimeout(resolve,30000);signal.addEventListener('abort',()=>{clearTimeout(timer);reject(new Error('cancelled'))},{once:true})});return args.bad?{text:1}:{text:args.text}});`)
const db = new DatabaseSync(join(data, 'bbar.db'))
if (!values.resume) {
  db.exec('CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL); CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL)')
  db.prepare('INSERT INTO metadata VALUES(?,?)').run('bundled-seeded', '1')
  db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(id, JSON.stringify(manifest), plugin, 1, 'package')
} else db.prepare('UPDATE plugins SET manifest=? WHERE id=?').run(JSON.stringify(manifest), id)
db.close()
const schemaSha256 = createHash('sha256').update(JSON.stringify(schemas)).digest('hex')
const report = values.resume ? JSON.parse(await readFile(join(root, 'report.json'), 'utf8')) : { build, schemaCount: schemas.length, schemaSha256, startedAt: new Date().toISOString(), checks: [], rounds: [], scope: 'Same schema sample and machine app catalog. Three native idle samples after startup scan and 15 seconds hidden, fresh then cached profile. CDP/MCP acceptance is separate from idle samples. Not a long-duration leak or cross-platform test.' }
assert.equal(report.build.sha256, build.sha256); assert.equal(report.schemaSha256, schemaSha256)
if (values.resume) { report.previousAttempts ??= []; report.previousAttempts.push({ error: report.error, finishedAt: report.finishedAt }); delete report.error }
let host, main, settings, agent, log = ''
const connections = []
const testPrograms = join(root, 'programdata', 'Microsoft/Windows/Start Menu/Programs')
await mkdir(testPrograms, { recursive: true })
const check = name => { report.checks.push(name); console.log(`PASS ${name}`) }
function ps(file, args) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve(file), ...args], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return JSON.parse(result.stdout.replace(/^\uFEFF/, ''))
}
function start(debug = false) {
  log = ''
  const env = { ...process.env }
  delete env.BBAR_DATA_DIR; delete env.WEBVIEW2_USER_DATA_FOLDER; delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
  if (debug) {
    env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=0'
    env.PROGRAMDATA = join(root, 'programdata')
  }
  host = spawn(executable, ['--background'], { windowsHide: true, env, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => log += bytes); host.stderr.on('data', bytes => log += bytes)
}
async function stop() {
  await agent?.close().catch(() => {}); agent = undefined
  for (const connection of connections.splice(0)) connection.socket.close()
  if (host?.exitCode === null) {
    spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
    await until(() => host.exitCode !== null || host.signalCode !== null, 'host exit')
  }
  await writeFile(join(root, `host-${Date.now()}.log`), log)
}
async function worker(requests) {
  const child = spawn(executable, ['--bbar-internal-worker-v1'], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] })
  const chunks = [], errors = []
  child.stdout.on('data', b => chunks.push(b)); child.stderr.on('data', b => errors.push(b))
  const timer = setTimeout(() => child.kill(), 15000)
  try {
    for (const request of requests) {
      const bytes = Buffer.from(JSON.stringify(request)), prefix = Buffer.alloc(4)
      prefix.writeUInt32LE(bytes.length); child.stdin.write(prefix); child.stdin.write(bytes)
    }
    child.stdin.end()
    const code = await new Promise(resolve => child.once('exit', resolve))
    assert.equal(code, 0, Buffer.concat(errors).toString())
    const bytes = Buffer.concat(chunks), replies = []
    for (let offset = 0; offset < bytes.length;) {
      const size = bytes.readUInt32LE(offset); offset += 4
      assert.ok(size > 0 && size <= 16 * 1024 * 1024 && offset + size <= bytes.length)
      replies.push(JSON.parse(bytes.subarray(offset, offset + size))); offset += size
    }
    assert.equal(replies.length, requests.length)
    return replies
  } finally { clearTimeout(timer); if (child.exitCode === null) child.kill() }
}
try {
  if (values.workers) {
    const valid = { type: 'object', properties: { n: { $ref: '#/$defs/n' } }, required: ['n'], additionalProperties: false, $defs: { n: { type: 'integer', minimum: 2 } } }
    const replies = await worker([
      { operation: 'schemas', schemas },
      { operation: 'schemas', schemas: [{ type: 'object', properties: { x: { type: 'bogus' } } }] },
      { operation: 'schemas', schemas: [{ $ref: '#/missing' }] },
      { operation: 'instance', schema: valid, value: { n: 2 } },
      { operation: 'instance', schema: valid, value: { n: 1 } },
      { operation: 'instance', schema: valid, value: { n: 2, extra: true } },
      { operation: 'icon', path: executable },
    ])
    assert.equal(replies[0].Ok, null); assert.equal(replies[3].Ok, null)
    for (const index of [1, 2, 4, 5]) assert.equal(typeof replies[index].Err, 'string')
    assert.match(replies[6].Ok, /^data:image\/png;base64,/)
    check('executable worker validates nested schemas, references, instances and PNG icons, then exits on EOF')
  }
  for (const phase of values.resume ? [] : ['fresh', 'cached']) {
    start()
    await until(() => /应用图标扫描：/.test(log), `${phase} initial icon scan`, 90000)
    await pause(15000)
    const samples = []
    for (let i = 0; i < 3; i++) {
      const sample = ps('scripts/settings-process-snapshot.ps1', ['-RootProcessId', String(host.pid)])
      if (values.workers) assert.equal(sample.processes.filter(p => p.name === 'bbar-test.exe').length, 1)
      samples.push(sample); await pause(1000)
    }
    const cache = JSON.parse(await readFile(join(data, 'apps-cache-v1.json'), 'utf8'))
    await writeFile(join(root, `apps-${phase}.json`), JSON.stringify(cache))
    report.rounds.push({ phase, samples, cacheSha256: createHash('sha256').update(JSON.stringify(cache)).digest('hex'), scan: log.match(/应用图标扫描：[^\r\n]+/g) })
    await stop(); check(`${phase} idle host/tree samples; no remaining worker`)
  }
  start(true)
  main = await connect(await until(async () => (await targets([data, local])).find(t => t.url === 'http://tauri.localhost/'), 'launcher', 40000)); connections.push(main)
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), 'launcher ready')
  const before = await main.invoke('get_snapshot')
  assert.ok(before.plugins.some(p => p.id === id && !p.issue))
  const scanStarted = performance.now()
  const first = await main.invoke('refresh_apps'), second = await main.invoke('refresh_apps')
  report.twoFullScansMs = performance.now() - scanStarted
  const icons = snapshot => snapshot.commands.filter(c => c.kind === 'app').map(c => [c.id, c.icon]).sort((a, b) => a[0].localeCompare(b[0]))
  await writeFile(join(root, 'forced-icons.json'), JSON.stringify({ first: icons(first), second: icons(second) }))
  const hashes = snapshot => icons(snapshot).map(([id, icon]) => [id, createHash('sha256').update(icon ?? '').digest('hex')])
  assert.deepEqual(hashes(first), hashes(second)); report.apps = icons(first).length
  assert.ok(report.apps > 0 && icons(first).some(([, icon]) => icon?.startsWith('data:image/png;base64,')))
  check('two forced scans preserve application identities and icon results')
  const shortcut = join(testPrograms, 'bBar-memory-rescan.url')
  const rescanning = main.invoke('refresh_apps')
  await writeFile(shortcut, `[InternetShortcut]\r\nURL=https://example.invalid/\r\nIconFile=${resolve('src-tauri/icons/icon.ico')}\r\n`)
  await rescanning
  await until(async () => (await main.invoke('get_snapshot')).commands.some(c => c.title === 'bBar-memory-rescan' && c.icon), 'directory notification supersedes scan', 30000)
  await unlink(shortcut)
  await until(async () => !(await main.invoke('get_snapshot')).commands.some(c => c.title === 'bBar-memory-rescan'), 'removed shortcut disappears', 30000)
  check('isolated shortcut creation/removal interrupts and refreshes the application catalog')
  // Exercise authenticated management IPC from the actual bundled settings WebView.
  settings = await connectSettings(main, [data, local]); connections.push(settings)
  await settings.invoke('set_mcp_server', { enabled: false })
  await settings.invoke('set_mcp_server', { enabled: true, port: 0 })
  const config = (await settings.invoke('get_mcp_connection')).configuration.mcpServers.bbar
  agent = new Client({ name: 'memory-acceptance', version: '1.0.0' })
  await agent.connect(new StreamableHTTPClientTransport(new URL(config.url), { requestInit: { headers: config.headers } }))
  await main.invoke('execute_command', { id: commandId, query: '' })
  const session = await until(async () => (await main.invoke('get_sessions')).find(view => view.session.id === id), 'test plugin session')
  const target = await until(async () => (await targets([data, local])).find(t => t.url.includes(session.session.token.slice(7))), 'test plugin')
  const page = await connect(target); connections.push(page)
  await until(() => page.evaluate('!!window.bbar'), 'plugin bridge')
  const tool = { name: 'echo', title: 'Echo', description: 'Acceptance', commandId,
    inputSchema: { type: 'object', properties: { text: { type: 'string' }, bad: { type: 'boolean' }, wait: { type: 'boolean' } }, required: ['text'], additionalProperties: false },
    outputSchema: { type: 'object', properties: { text: { type: 'string' } }, required: ['text'], additionalProperties: false } }
  await page.evaluate(`bbar.tools.register(${JSON.stringify(tool)})`)
  await page.evaluate(`bbar.tools.register(${JSON.stringify(tool)})`)
  await assert.rejects(page.evaluate(`bbar.tools.register(${JSON.stringify({ ...tool, inputSchema: { type: 'object', properties: { text: { type: 'bogus' } } } })})`))
  await settings.invoke('set_tool_enabled', { pluginId: id, name: 'echo', enabled: true })
  assert.equal((await agent.callTool({ name: `${id}__echo`, arguments: { text: 'valid' } })).structuredContent.text, 'valid')
  await assert.rejects(agent.callTool({ name: `${id}__echo`, arguments: { text: 1 } }))
  assert.equal((await agent.callTool({ name: `${id}__echo`, arguments: { text: 'invalid output', bad: true } })).isError, true)
  check('dynamic registration and MCP reject invalid schemas, inputs and outputs; valid calls succeed')
  const abort = new AbortController()
  const pending = agent.callTool({ name: `${id}__echo`, arguments: { text: 'cancel', wait: true } }, undefined, { signal: abort.signal })
    .then(value => ({ value }), error => ({ error: error.message }))
  await until(async () => (await settings.invoke('get_mcp_status')).activeRequests.length === 1, 'active MCP request')
  abort.abort(); assert.ok((await pending).error)
  await until(async () => (await settings.invoke('get_mcp_status')).activeRequests.length === 0, 'cancelled MCP request drains')
  check('MCP cancellation releases the request and subsequent work')
  report.afterMcp = await until(() => {
    let sample
    try { sample = ps('scripts/settings-process-snapshot.ps1', ['-RootProcessId', String(host.pid)]) }
    catch (error) {
      // A short-lived process may exit between CIM enumeration and counters.
      if (error.message.includes('Missing memory counter for process')) return undefined
      throw error
    }
    // Management UI events can still be validating a catalog when the MCP
    // response arrives. Require all of that work to drain within ten seconds.
    if (values.workers && sample.processes.filter(p => p.name === 'bbar-test.exe').length !== 1) {
      report.drainingSamples ??= []; report.drainingSamples.push(sample); return undefined
    }
    return sample
  }, 'workers exit after MCP and catalog updates', 10000)
  await settings.invoke('set_mcp_server', { enabled: false })
  await stop()
  const damaged = structuredClone(manifest)
  damaged.tools[0].inputSchema = { type: 'object', properties: { x: { type: 'bogus' } } }
  const database = new DatabaseSync(join(data, 'bbar.db'))
  database.prepare('UPDATE plugins SET manifest=? WHERE id=?').run(JSON.stringify(damaged), id)
  database.close()
  start(true)
  main = await connect(await until(async () => (await targets([data, local])).find(t => t.url === 'http://tauri.localhost/'), 'restarted launcher', 40000)); connections.push(main)
  await until(() => main.evaluate('!!document.querySelector(".brand-button")'), 'restarted launcher ready')
  assert.match((await main.invoke('get_snapshot')).plugins.find(p => p.id === id).issue, /Schema/)
  check('startup rejects a persisted manifest with an invalid nested schema')
  report.passed = true
} catch (error) { report.passed = false; report.error = error.stack; process.exitCode = 1; console.error(error) }
finally {
  await stop()
  spawnSync('cmdkey.exe', [`/delete:bbar/${build.identifier}/host/mcp/key`], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(join(root, 'report.json'))
}
