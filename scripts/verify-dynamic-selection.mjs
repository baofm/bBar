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
const root = resolve(`artifacts/dynamic-selection/${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
for (const mode of ['single', 'multiple']) {
  const fixture = join(root, mode)
  await mkdir(fixture)
  const manifest = {
    schemaVersion: 2, id: `test.selection.${mode}`, name: `动态选择 ${mode}`, version: '1.0.0',
    engines: { bbar: '>=0.1.9', api: '2' }, main: 'index.html', permissions: [], instance: { mode },
    features: [{ code: 'search', title: '动态选择', search: true, background: true,
      instructions: [{ id: 'text', label: '动态选择', trigger: { type: 'regex', pattern: `^${mode}`, maxLength: 200 } }] }],
  }
  await writeFile(join(fixture, 'bbar.json'), JSON.stringify(manifest))
  await writeFile(join(fixture, 'index.html'), '<html><body><pre id="result"></pre><script src="app.js"></script></body></html>')
  await writeFile(join(fixture, 'app.js'), `
window.probe = { initialized: false, selections: [], entries: [] };
bbar.onReady(async () => {
  await new Promise(resolve => setTimeout(resolve, 150));
  bbar.onSearchSelect(event => {
    if (!probe.initialized) throw new Error('selected before initialization');
    probe.selections.push(event.result);
    document.querySelector('#result').textContent = event.result.data.query;
  });
  probe.initialized = true;
});
bbar.onEnter(context => probe.entries.push(context));
bbar.onSearch(({query}) => [{ id: 'result', title: query, data: {query}, open: !query.endsWith('action') }]);
`)
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
}
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = ''
host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
const connections = [], report = { build, checks: [], startedAt: new Date().toISOString() }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const c = await connect(target); connections.push(c); return c }
const pageFor = async token => connection(await until(async () => (await discover()).find(t => t.url.includes(token.slice(7))), '插件页面'))
try {
  const main = await connection(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('bbar-plugin.') && !t.url.includes('window=')), '测试主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button") && !document.querySelector(".brand-button").disabled'), '宿主就绪')
  for (const mode of ['single', 'multiple']) await main.invoke('set_plugin_runtime_settings', { id: `test.selection.${mode}`, settings: { allowSearchPush: true } })
  let revision = 100000
  for (const [mode, open] of [['multiple', true], ['single', true], ['multiple', false]]) {
    const query = `${mode} ${open ? 'open' : 'action'}`
    const results = await main.invoke('get_dynamic_results', { query, revision: revision++ })
    assert.equal(results.length, 1)
    const sessions = await main.invoke('get_sessions')
    assert.equal(sessions.length, 1)
    const providerToken = sessions[0].session.token, provider = await pageFor(providerToken)
    const executed = await main.invoke('execute_command', { id: results[0].id, query })
    const selected = open ? await pageFor(executed.plugin.token) : provider
    if (open && mode === 'multiple') {
      assert.notEqual(executed.plugin.token, providerToken)
      assert.equal(await provider.evaluate('probe.selections.length'), 0)
    } else if (open) assert.equal(executed.plugin.token, providerToken)
    assert.equal(await selected.evaluate('probe.selections.length'), 1)
    assert.equal(await selected.evaluate('document.querySelector("#result").textContent'), query)
    assert.equal(await selected.evaluate('probe.initialized'), true)
    for (const item of await main.invoke('get_sessions')) await main.invoke('session_action', { token: item.session.token, action: 'close' })
    report.checks.push(`${mode}, open=${open}: 选择回调在正确实例初始化后执行`)
    console.log(`PASS ${report.checks.at(-1)}`)
  }
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'; report.error = error.stack; process.exitCode = 1; console.error(error)
} finally {
  connections.forEach(c => c.socket.close())
  if (host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  await writeFile(join(root, 'host.log'), output)
  console.log(`报告：${join(root, 'report.json')}`)
}
