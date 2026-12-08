// Windows integration regression: unchanged pre-Node plugins on the current host.
// Build debug-review first. Optional real plugins: --plugin <directory> (repeatable).
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile, cp, readdir } from 'node:fs/promises'
import { dirname, join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until } from './lib/webview-test.mjs'
import { run } from './lib/run.mjs'

const baseline = 'cbcaa0e6968359e28ef31f42c10520d209e89d87'
const root = resolve(`artifacts/legacy-plugin-compatibility/${Date.now()}`)
const data = join(root, 'data')
await mkdir(data, { recursive: true })
const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
const executable = resolve('debug-review/bbar-test.exe')
const hash = bytes => createHash('sha256').update(bytes).digest('hex')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
assert.equal(hash(await readFile(executable)), build.sha256)
const cli = resolve('bbar-plugin-dev/target/debug/bbar-plugin.exe')
const report = { build, baseline, checks: [], skipped: [], fixtures: [] }
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const git = (...args) => {
  const result = spawnSync('git', ['-C', 'bbar-plugin-dev', ...args], { windowsHide: true, maxBuffer: 16 * 1024 * 1024 })
  assert.equal(result.status, 0, result.stderr.toString()); return result.stdout
}
async function exportOld(prefix, directory) {
  for (const path of git('ls-tree', '-r', '--name-only', baseline, prefix).toString().trim().split('\n')) {
    const output = join(directory, path.slice(prefix.length + 1))
    await mkdir(dirname(output), { recursive: true })
    await writeFile(output, git('show', `${baseline}:${path}`))
  }
}
async function fingerprints(directory, prefix = '') {
  const result = {}
  for (const item of await readdir(join(directory, prefix), { withFileTypes: true })) {
    const name = join(prefix, item.name)
    if (item.isDirectory()) Object.assign(result, await fingerprints(directory, name))
    else result[name] = hash(await readFile(join(directory, name)))
  }
  return result
}
const plugins = [], clients = []
let host, main, output = ''
const dirs = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const client = async target => { const page = await connect(target); clients.push(page); return page }
const pluginClient = token => until(async () => {
  const target = (await targets(dirs)).find(t => t.url.includes(token.slice(7)))
  return target && client(target)
}, 'plugin WebView')
const alive = pid => { try { process.kill(pid, 0); return true } catch { return false } }
const stopHost = () => {
  for (const page of clients.splice(0)) page.socket.close()
  if (host && alive(host.pid)) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true })
}
async function startHost() {
  host = spawn(executable, [], {
    windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, BBAR_DATA_DIR: data, NODE_OPTIONS: '--require=missing-legacy-test-preload.cjs', WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }
  })
  host.stdout.on('data', chunk => output += chunk); host.stderr.on('data', chunk => output += chunk)
  main = await client(await until(async () => (await targets(dirs)).find(t => t.url === 'http://tauri.localhost/'), 'host WebView'))
  await until(() => main.evaluate('!!window.__TAURI_INTERNALS__'), 'host IPC')
}
async function open(plugin, feature = plugin.manifest.features[0].code) {
  const declaration = plugin.manifest.features.find(f => f.code === feature)
  const command = declaration.instructions?.find(i => i.trigger.type === 'command')
  const id = `plugin:${plugin.manifest.id}:${feature}${command ? ':' + command.id : ''}`
  const session = (await main.invoke('execute_command', { id, query: '', inputId: null })).plugin
  await until(async () => {
    const page = await main.invoke('get_session', { token: session.token })
    if (page.runtime.state === 'failed') throw Error(JSON.stringify(page.runtime))
    return page.runtime.state === 'ready'
  }, `ready: ${plugin.manifest.id}`)
  return { session, page: await pluginClient(session.token) }
}
const close = session => main.invoke('session_action', { token: session.token, action: 'close' })
async function add(directory, source) {
  const manifest = JSON.parse(await readFile(join(directory, 'bbar.json'), 'utf8'))
  assert.equal(manifest.native?.runtime, undefined)
  assert.equal(manifest.engines.node, undefined)
  const plugin = { directory, manifest, source, hashes: await fingerprints(directory) }
  plugins.push(plugin); return plugin
}

// The local-search UI automatically requests engine installation when disconnected.
// Probe only status first, so optional coverage never starts/installs Everything.
async function localSearchStatus(plugin) {
  const scratch = join(root, 'preflight'); await mkdir(scratch, { recursive: true })
  const child = spawn(join(plugin.directory, plugin.manifest.native.executable), [], {
    cwd: plugin.directory, windowsHide: true,
    env: { ...process.env, BBAR_PLUGIN_DATA_DIR: scratch, BBAR_PLUGIN_CACHE_DIR: scratch, BBAR_PARENT_HWND: '0' },
    stdio: ['pipe', 'pipe', 'pipe']
  })
  try {
    return await new Promise((resolve, reject) => {
      let text = ''
      const timer = setTimeout(() => reject(Error('local-search status timeout')), 5000)
      child.on('error', error => { clearTimeout(timer); reject(error) })
      child.stdout.on('data', bytes => {
        text += bytes
        let index
        while ((index = text.indexOf('\n')) >= 0) {
          const line = text.slice(0, index); text = text.slice(index + 1)
          try {
            const frame = JSON.parse(line)
            if (frame.id === 1) { clearTimeout(timer); frame.ok ? resolve(frame.result) : reject(Error(JSON.stringify(frame))) }
          } catch (error) { clearTimeout(timer); reject(error) }
        }
      })
      child.stdin.end(JSON.stringify({ id: 1, method: 'status', payload: {}, context: {} }) + '\n')
    })
  } finally { if (alive(child.pid)) spawnSync('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true }) }
}

try {
  for (const [prefix, name] of [['templates/text', 'text'], ['examples/encoding-time-tools', 'encoding'], ['examples/window-lab', 'windows']]) {
    const directory = join(root, name); await exportOld(prefix, directory); await add(directory, `${baseline}:${prefix}`)
  }
  const [textPlugin, encoding, windows] = plugins
  const helper = join(root, 'helper-src'); await mkdir(helper)
  await writeFile(join(helper, 'main.rs'), git('show', `${baseline}:templates/native/main.rs`))
  await cp('tests/fixtures/legacy-native.rs', join(helper, 'legacy.rs'))
  await writeFile(join(helper, 'Cargo.toml'), `[package]\nname="legacy-plugin-helpers"\nversion="0.0.0"\nedition="2024"\n[workspace]\n[dependencies]\nserde_json="1"\n[[bin]]\nname="protocol1"\npath="main.rs"\n[[bin]]\nname="legacy"\npath="legacy.rs"\n`)
  const targetDir = resolve('artifacts/legacy-plugin-build')
  await run('cargo', ['build', '--offline', '--manifest-path', join(helper, 'Cargo.toml'), '--target-dir', targetDir], { logPath: join(root, 'helper-build.log') })
  for (const kind of ['protocol1', 'legacy']) {
    const directory = join(root, kind); await mkdir(directory)
    if (kind === 'protocol1') {
      for (const file of ['index.html', 'app.js']) await writeFile(join(directory, file), git('show', `${baseline}:templates/native/${file}`))
      for (const file of ['style.css', 'ui.mjs']) await writeFile(join(directory, file), git('show', `${baseline}:templates/text/${file}`))
    } else await writeFile(join(directory, 'index.html'), '<!doctype html><title>Legacy native</title><p>Original native protocol</p>')
    await cp(join(targetDir, 'debug', `${kind}.exe`), join(directory, 'helper.exe'))
    // Old native CLI contract: API 1, executable/background/platform and optional protocolVersion.
    const manifest = { schemaVersion: 1, id: `dev.verify.${kind}`, name: kind, version: '0.1.0', engines: { bbar: '>=0.1.0-alpha.25, <1.0.0', api: '1' }, main: 'index.html', permissions: ['native:run'], native: { executable: 'helper.exe', platform: 'windows-x86_64', background: kind === 'protocol1', ...(kind === 'protocol1' ? { protocolVersion: 1 } : {}) }, features: [{ code: 'native', title: kind, commands: [kind] }] }
    await writeFile(join(directory, 'bbar.json'), JSON.stringify(manifest))
    await add(directory, kind === 'protocol1' ? `${baseline}:templates/native` : 'tests/fixtures/legacy-native.rs')
  }
  const protocol1 = plugins[3], legacy = plugins[4]
  for (let i = 2; i < process.argv.length; i += 2) {
    assert.equal(process.argv[i], '--plugin'); assert.ok(process.argv[i + 1])
    const source = resolve(process.argv[i + 1]), directory = join(root, `real-${i}`)
    await cp(source, directory, { recursive: true }); await add(directory, source)
  }
  for (const plugin of plugins) {
    const archive = join(root, `${plugin.manifest.id}.bbar`)
    await run(cli, ['pack', plugin.directory, '--out', archive, '--host-version', build.version])
    await run(cli, ['check', archive, '--host-version', build.version])
    report.fixtures.push({ id: plugin.manifest.id, source: plugin.source, manifest: plugin.manifest, hashes: plugin.hashes, packageSha256: hash(await readFile(archive)) })
  }
  check('旧版清单、资源和原生声明通过新版打包/安装校验', plugins.map(p => p.manifest.id))
  const db = new DatabaseSync(join(data, 'bbar.db'))
  db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
    CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
    CREATE TABLE plugin_kv(plugin_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(plugin_id,key));
    CREATE TABLE plugin_data_meta(plugin_id TEXT PRIMARY KEY,revision TEXT NOT NULL,data_version INTEGER NOT NULL);
    INSERT INTO metadata VALUES('bundled-seeded','1');`)
  db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, nodePath: join(root, 'nonexistent-node.exe'), superPanel: { masterEnabled: false } }))
  for (const plugin of plugins) db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(plugin.manifest.id, JSON.stringify(plugin.manifest), plugin.directory, 1, 'package')
  const oldDraft = '升级前保存的草稿 / legacy data'
  db.prepare('INSERT INTO plugin_kv VALUES(?,?,?)').run(textPlugin.manifest.id, 'draft', JSON.stringify(oldDraft))
  db.prepare('INSERT INTO plugin_data_meta VALUES(?,?,?)').run(textPlugin.manifest.id, '7', 0)
  db.prepare('INSERT INTO plugin_kv VALUES(?,?,?)').run(windows.manifest.id, 'draft', JSON.stringify('API 2 existing draft'))
  db.close()
  await startHost()
  assert.equal((await main.invoke('get_node_runtime', { pluginId: null })).available, false)

  let opened = await open(textPlugin)
  await until(() => opened.page.evaluate('!!document.querySelector("#documents option[value=legacy]")'), 'old draft migration')
  let snapshot = await opened.page.evaluate('bbar.storage.snapshot()')
  assert.equal(snapshot.dataVersion, 1); assert.equal(snapshot.entries['doc:legacy'].text, oldDraft); assert.equal(snapshot.entries.draft, undefined)
  await opened.page.evaluate(`document.querySelector('#documents').value='legacy';document.querySelector('#documents').dispatchEvent(new Event('change'))`)
  await until(() => opened.page.evaluate(`document.querySelector('#input').value===${JSON.stringify(oldDraft)}`), 'load migrated draft')
  const savedText = '  老插件继续保存  \n  second line  '
  await opened.page.evaluate(`document.querySelector('#input').value=${JSON.stringify(savedText)};document.querySelector('#transform').click();document.querySelector('#save').click()`)
  assert.equal(await opened.page.evaluate('document.querySelector("#output").value'), '老插件继续保存\nsecond line')
  await until(async () => (await opened.page.evaluate('bbar.storage.snapshot()')).entries['doc:legacy'].text === savedText, 'save old document')
  await close(opened.session)
  check('API 1 旧文本插件实际操作、旧数据迁移和保存正常')

  opened = await open(encoding, 'base64')
  await until(() => opened.page.evaluate('!!document.querySelector("#input")?.oninput || !!document.querySelector("#encode")?.onclick'), 'encoding UI')
  await opened.page.evaluate(`document.querySelector('#input').value='兼容性 / bBar';document.querySelector('#encode').click()`)
  await until(() => opened.page.evaluate('document.querySelector("#status").textContent==="转换完成"'), 'encode and save')
  const encoded = await opened.page.evaluate('document.querySelector("#output").value')
  assert.equal(encoded, Buffer.from('兼容性 / bBar').toString('base64'))
  await close(opened.session); opened = await open(encoding, 'base64')
  await until(() => opened.page.evaluate('document.querySelector("#input").value==="兼容性 / bBar"'), 'reopen stored input')
  await opened.page.evaluate(`document.querySelector('#input').value=${JSON.stringify(encoded)};document.querySelector('#decode').click()`)
  await until(() => opened.page.evaluate('document.querySelector("#output").value==="兼容性 / bBar"'), 'decode')
  await close(opened.session)
  opened = await open(encoding, 'timestamp')
  await opened.page.evaluate('document.querySelector("#now").click()')
  await until(() => opened.page.evaluate('document.querySelector("#output").value.includes("UTC")'), 'second feature')
  await close(opened.session)
  check('API 1 旧编码插件功能切换、Unicode 编解码及关闭重开读取存储正常')

  opened = await open(windows)
  await until(() => opened.page.evaluate('document.querySelector("#events").textContent.includes("enter:")'), 'API 2 onReady/onEnter')
  assert.equal(await opened.page.evaluate('document.querySelector("#draft").value'), 'API 2 existing draft')
  await opened.page.evaluate('document.querySelector("#draft").value="API 2 saved draft";document.querySelector("#save").click()')
  await until(() => opened.page.evaluate('document.querySelector("#status").textContent==="已保存草稿"'), 'API 2 save')
  await opened.page.evaluate('document.querySelector("#editor").click()')
  const childWindow = await until(async () => (await opened.page.evaluate('bbar.windows.list()')).find(w => w.parentId && w.ready), 'old plugin child window')
  const childPage = await pluginClient(childWindow.id)
  await until(() => childPage.evaluate('document.querySelector("#draft").value==="API 2 saved draft"'), 'child entry data')
  await childPage.evaluate('document.querySelector("#draft").value="child reply";document.querySelector("#send").click()')
  await until(() => opened.page.evaluate('document.querySelector("#draft").value==="child reply"'), 'child message')
  await childPage.evaluate('document.querySelector("#close").click()')
  await main.invoke('session_action', { token: opened.session.token, action: 'back' })
  const reentered = await open(windows); assert.equal(reentered.session.token, opened.session.token)
  await until(() => reentered.page.evaluate(`document.querySelector('#events').textContent.includes(${JSON.stringify('"count":2')})`), 'API 2 reentry')
  assert.equal((await reentered.page.evaluate('document.querySelector("#events").textContent')).split('ready:').length - 1, 1)
  await close(reentered.session)
  check('API 2 旧插件初始化/再次进入、存储、子窗口及跨窗口消息正常')

  opened = await open(legacy)
  assert.equal((await main.invoke('get_native_status')).some(p => p.id === legacy.manifest.id && p.running), false)
  const oldReply = await opened.page.evaluate('bbar.native.request("echo",{value:"legacy"})')
  assert.equal(oldReply.echo.value, 'legacy'); assert.ok(alive(oldReply.pid)); assert.ok(Number(oldReply.parentHwnd) > 0)
  assert.equal(oldReply.data, toNamespacedPath(join(data, 'plugin-data', legacy.manifest.id, 'data')))
  assert.equal(oldReply.cache, toNamespacedPath(join(data, 'plugin-data', legacy.manifest.id, 'cache')))
  await close(opened.session); await until(() => !alive(oldReply.pid), 'legacy helper cleanup')
  check('未声明 runtime/protocolVersion 的旧原生插件按需启动 EXE，无握手且退出正常', oldReply)

  opened = await open(protocol1)
  assert.equal((await main.invoke('get_native_status')).some(p => p.id === protocol1.manifest.id && p.running), false)
  await opened.page.evaluate('document.querySelector("#paths").click()')
  await until(() => opened.page.evaluate('document.querySelector("#output").textContent.includes("data")'), 'old native UI button')
  const paths = JSON.parse(await opened.page.evaluate('document.querySelector("#output").textContent'))
  assert.equal(paths.data, toNamespacedPath(join(data, 'plugin-data', protocol1.manifest.id, 'data')))
  assert.deepEqual(await opened.page.evaluate('bbar.native.request("echo",{old:true})'), { old: true })
  const caps = await opened.page.evaluate('bbar.native.getCapabilities()')
  assert.equal(caps.protocolVersion, 1); assert.ok(caps.features.includes('tasks'))
  assert.equal(await opened.page.evaluate('(async()=>{const c=new AbortController();const p=bbar.native.request("delay",{ms:5000},{signal:c.signal});setTimeout(()=>c.abort(),50);try{await p;return "unexpected"}catch(e){return e.code}})()'), 'CANCELLED')
  const task = await opened.page.evaluate('bbar.native.tasks.start("count",{steps:40})')
  await opened.page.evaluate(`bbar.native.tasks.cancel(${JSON.stringify(task.id)})`)
  await until(async () => (await opened.page.evaluate('bbar.native.tasks.list()')).some(t => t.id === task.id && t.state === 'cancelled'), 'old native task cancel')
  const completed = await opened.page.evaluate('bbar.native.tasks.start("count",{steps:2})')
  await until(async () => (await opened.page.evaluate('bbar.native.tasks.list()')).some(t => t.id === completed.id && t.state === 'completed'), 'old native task finish')
  const pid = (await main.invoke('get_native_status')).find(p => p.id === protocol1.manifest.id).pid
  await close(opened.session); assert.ok(alive(pid))
  opened = await open(protocol1); await opened.page.evaluate('bbar.native.request("echo",{})')
  assert.equal((await main.invoke('get_native_status')).find(p => p.id === protocol1.manifest.id).pid, pid)
  await main.invoke('stop_plugin_native', { id: protocol1.manifest.id }); await until(() => !alive(pid), 'stop old native')
  await opened.page.evaluate('bbar.native.request("echo",{})')
  const restartedPid = (await main.invoke('get_native_status')).find(p => p.id === protocol1.manifest.id).pid
  assert.ok(alive(restartedPid)); assert.notEqual(restartedPid, pid)
  await close(opened.session); await main.invoke('stop_plugin_native', { id: protocol1.manifest.id })
  check('原生协议 1 旧后台的握手、UI 调用、请求/任务取消、任务完成、驻留复用和停止重启正常', caps)

  for (const plugin of plugins.slice(5)) {
    assert.ok(['dev.bbar.quicksearch', 'dev.bbar.local-search-replica'].includes(plugin.manifest.id), 'Only reviewed read-only real-plugin workflows are supported')
    if (plugin.manifest.id === 'dev.bbar.local-search-replica') {
      const status = await localSearchStatus(plugin)
      if (!status.connected) {
        const reason = 'Everything 未连接；跳过会自动启动引擎的 UI，仅校验包和后台只读状态'
        report.skipped.push({ id: plugin.manifest.id, reason, status })
        console.log(`SKIP ${plugin.manifest.id}: ${reason}`)
        continue
      }
    }
    opened = await open(plugin, 'search')
    const status = await opened.page.evaluate('bbar.native.request("status")')
    assert.ok(status && typeof status === 'object')
    assert.equal((await opened.page.evaluate('bbar.native.getCapabilities()')).protocolVersion, 1)
    if (plugin.manifest.id === 'dev.bbar.quicksearch') await opened.page.evaluate('document.querySelector("#serviceSetupCancel")?.click()')
    await writeFile(join(root, `${plugin.manifest.id}.png`), Buffer.from((await opened.page.send('Page.captureScreenshot', { format: 'png' })).data, 'base64'))
    await close(opened.session); await main.invoke('stop_plugin_native', { id: plugin.manifest.id })
    check('现有真实插件页面就绪、原生握手和只读状态查询正常', { id: plugin.manifest.id, version: plugin.manifest.version, status })
  }
  assert.equal((await main.invoke('get_node_runtime', { pluginId: null })).available, false)
  stopHost(); await startHost()
  opened = await open(textPlugin)
  snapshot = await opened.page.evaluate('bbar.storage.snapshot()')
  assert.equal(snapshot.entries['doc:legacy'].text, savedText); assert.equal(snapshot.dataVersion, 1)
  await close(opened.session); opened = await open(windows)
  await until(() => opened.page.evaluate('document.querySelector("#draft").value==="API 2 saved draft"'), 'API 2 saved data after host restart')
  await close(opened.session)
  check('宿主重启后 API 1/2 旧插件及已保存数据仍正常')
  for (const plugin of plugins) assert.deepEqual(await fingerprints(plugin.directory), plugin.hashes)
  check('全部旧插件源文件/清单/EXE 字节保持不变，全程无可用 Node 配置')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) try { report.sessions = await main.invoke('get_sessions') } catch {}
} finally {
  stopHost()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`报告：${join(root, 'report.json')}`)
}
