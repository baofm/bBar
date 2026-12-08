import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile, cp, copyFile, symlink, readdir } from 'node:fs/promises'
import { spawn, spawnSync } from 'node:child_process'
import { createServer as createHttpServer, request as httpRequest } from 'node:http'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { join, resolve, toNamespacedPath } from 'node:path'
import { createServer as createViteServer } from 'vite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const sourceExecutable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(sourceExecutable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/platform-windows/run-${Date.now()}`)
const data = join(root, 'data')
await mkdir(data, { recursive: true })
const executable = join(root, 'bbar-test.exe')
await copyFile(sourceExecutable, executable)
const hmrOnly = process.argv.includes('--hmr-only')
const browserOnly = process.argv.includes('--browser-only')
const framework = process.argv.includes('--react') ? 'react' : 'vue'
const frameworkName = framework === 'react' ? 'React' : 'Vue'
const report = { build, dataDir: data, startedAt: new Date().toISOString(), checks: [] }
const connections = [], children = [], specs = []
let main, host, vite, proxyServer, output = ''
const check = (name, detail) => { report.checks.push({ name, status: 'passed', detail }); console.log(`PASS ${name}`) }
const child = (file, args, options = {}) => {
  const process = spawn(file, args, { windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'], ...options })
  children.push(process)
  process.stdout.on('data', chunk => { output += chunk })
  process.stderr.on('data', chunk => { output += chunk })
  return process
}
async function freePort() {
  const server = createHttpServer()
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
  const port = server.address().port
  await new Promise(resolve => server.close(resolve))
  return port
}
const connection = async target => { const value = await connect(target); connections.push(value); return value }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const pluginConnection = async token => connection(await until(async () => (await discover()).find(target => target.url.includes(token.slice(7))), `插件 CDP ${token}`))
async function open(spec) {
  const result = await main.invoke('execute_command', { id: `plugin:${spec.manifest.id}:${spec.manifest.features[0].code}:open`, query: '' })
  const token = result.plugin.token
  await until(async () => { const view = await main.invoke('get_session', { token }); if (view.runtime.state === 'failed') throw new Error(JSON.stringify(view.runtime)); return view.runtime.state === 'ready' && view.lifecycle !== 'initializing' }, `插件就绪 ${spec.manifest.id}`)
  return { token, page: await pluginConnection(token) }
}
async function rejectsCode(page, expression, code) {
  const rejected = await page.evaluate(`(async()=>{try{await(${expression});return null}catch(error){return {code:error.code,message:error.message}}})()`)
  assert.equal(rejected?.code, code, JSON.stringify(rejected))
}

try {
  for (const [source, suffix] of [['window-lab', 'windows'], ['browser-lab', 'browser'], ['browser-lab', 'other']]) {
    const directory = join(root, suffix)
    await cp(resolve('bbar-plugin-dev/examples', source), directory, { recursive: true })
    const manifest = JSON.parse(await readFile(join(directory, 'bbar.json'), 'utf8'))
    manifest.id = `test.bbar.platform-${suffix}`
    await writeFile(join(directory, 'bbar.json'), JSON.stringify(manifest))
    specs.push({ directory, manifest })
  }
  const fixturePort = await freePort()
  const fixture = join(root, 'fixture.mjs')
  await writeFile(fixture, (await readFile('bbar-plugin-dev/examples/browser-lab/fixture.mjs', 'utf8')).replaceAll('17843', String(fixturePort)))
  child(process.execPath, [fixture])
  const url = `http://127.0.0.1:${fixturePort}/`
  await until(async () => { try { return (await fetch(url)).ok } catch { return false } }, '浏览器本地夹具')

  const hmr = join(root, framework)
  await cp(resolve('bbar-plugin-dev/templates', framework), hmr, { recursive: true })
  await copyFile(resolve('bbar-plugin-dev/templates/framework-hmr.mjs'), join(hmr, 'src', 'host-hmr.mjs'))
  if (framework === 'react') await symlink(resolve('artifacts/react-hmr-dependencies/node_modules'), join(hmr, 'node_modules'), 'junction')
  const vitePort = await freePort()
  const config = join(hmr, 'vite.config.mjs')
  await writeFile(config, (await readFile(config, 'utf8')).replaceAll(framework === 'react' ? '5174' : '5173', String(vitePort)))
  await mkdir(join(hmr, 'plugin'), { recursive: true })
  const manifest = { schemaVersion: 2, id: `test.bbar.platform-${framework}`, name: `${frameworkName} HMR 验收`, version: '1.0.0', engines: { bbar: '>=0.1.0-alpha.29, <1.0.0', api: '2' }, main: 'index.html', permissions: ['storage:plugin'], instance: { mode: 'single' }, development: { url: `http://127.0.0.1:${vitePort}/` }, features: [{ code: 'hmr', title: `${frameworkName} HMR 验收`, instructions: [{ id: 'open', label: `${frameworkName} HMR 验收`, trigger: { type: 'command' } }] }] }
  await writeFile(join(hmr, 'plugin', 'bbar.json'), JSON.stringify(manifest))
  await writeFile(join(hmr, 'plugin', 'index.html'), '<!doctype html><html><body>开发服务入口</body></html>')
  specs.push({ directory: join(hmr, 'plugin'), manifest })
  vite = await createViteServer({ root: hmr, configFile: config, logLevel: 'warn' })
  await vite.listen()

  const db = new DatabaseSync(join(data, 'bbar.db'))
  db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE plugin_development(plugin_id TEXT PRIMARY KEY,source_path TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');`)
  for (const spec of specs) {
    db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(spec.manifest.id, JSON.stringify(spec.manifest), spec.directory, 1, 'directory')
    db.prepare('INSERT INTO plugin_development VALUES(?,?)').run(spec.manifest.id, spec.directory)
  }
  db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F11', hideOnBlur: false, launchAtLogin: false }))
  db.close()
  host = child(executable, [], { env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' } })
  main = await connection(await until(async () => { if (host.exitCode !== null) throw new Error(`测试宿主已退出 ${host.exitCode}: ${output}`); return (await discover()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')) }, '测试主窗'))
  await until(() => main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'), '主界面加载')
  const snapshot = await main.invoke('get_snapshot')
  assert.equal(toNamespacedPath(snapshot.dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold', { enabled: true })
  report.environment = { webview2: await main.send('Browser.getVersion'), scale: await main.evaluate('devicePixelRatio') }

  if (!hmrOnly) {
  if (!browserOnly) {
  const windows = await open(specs[0])
  await windows.page.evaluate('window.probe={identity:crypto.getRandomValues(new Uint32Array(4)).join("-"),enters:0,detach:0,messages:[]};bbar.onEnter(()=>probe.enters++);bbar.onDetach(()=>probe.detach++);bbar.windows.onMessage(event=>probe.messages.push(event));document.querySelector("#draft").value="未保存的中文草稿"')
  const identity = await windows.page.evaluate('probe.identity')
  const editor = await windows.page.evaluate('bbar.windows.create({page:"editor.html",visible:false,data:{draft:"子页面初始草稿"},options:{width:400,height:280,title:"编辑窗口验收"}})')
  await until(async () => (await main.invoke('get_session', { token: editor.id })).runtime.state === 'ready', '附加编辑窗口就绪')
  const editorPage = await pluginConnection(editor.id)
  assert.equal(await editorPage.evaluate('document.querySelector("#draft").value'), '子页面初始草稿')
  await editorPage.evaluate('bbar.windows.send('+JSON.stringify(windows.token)+',{verified:true,draft:"未保存的中文草稿"})')
  await until(() => windows.page.evaluate('probe.messages.length===1'), '父子消息')
  await rejectsCode(editorPage, 'window.__TAURI_INTERNALS__.invoke("get_snapshot")', 'PERMISSION_DENIED').catch(async () => {
    assert.match(await editorPage.evaluate('window.__TAURI_INTERNALS__.invoke("get_snapshot").then(()=>"allowed",error=>String(error))'), /not allowed|denied|权限|宿主/i)
  })
  const widget = await windows.page.evaluate('bbar.windows.create({page:"widget.html",visible:false,transparent:true,options:{width:320,height:220,decorations:false,alwaysOnTop:true,skipTaskbar:true}})')
  await until(async () => (await main.invoke('get_session', { token: widget.id })).runtime.state === 'ready', '透明挂件就绪')
  const widgetPage = await pluginConnection(widget.id)
  const widgetInfo = await widgetPage.evaluate('bbar.windows.current()')
  assert.equal(widgetInfo.transparent, true); assert.equal(widgetInfo.alwaysOnTop, true)
  assert.equal(await widgetPage.evaluate('getComputedStyle(document.documentElement).backgroundColor'), 'rgba(0, 0, 0, 0)')
  await windows.page.evaluate('bbar.back()')
  assert.equal(await windows.page.evaluate('bbar.getWindowType()'), 'background')
  const again = await open(specs[0])
  assert.equal(again.token, windows.token)
  assert.equal(await windows.page.evaluate('probe.identity'), identity)
  assert.equal(await windows.page.evaluate('document.querySelector("#draft").value'), '未保存的中文草稿')
  await main.invoke('detach_session', { token: windows.token })
  await until(() => windows.page.evaluate('probe.detach===1'), '原页分离事件')
  assert.equal(await windows.page.evaluate('probe.identity'), identity)
  assert.equal(await windows.page.evaluate('bbar.getWindowType()'), 'detached')
  await main.invoke('session_action', { token: windows.token, action: 'close' })
  assert.equal((await main.invoke('get_sessions')).filter(view => view.session.id === specs[0].manifest.id).length, 0)
  check('自定义窗口消息、透明置顶、后台重入、原页分离和父子资源回收', { widget: widgetInfo, identity })
  }

  const browserOwner = await open(specs[1])
  const browser = await browserOwner.page.evaluate(`bbar.browser.create({url:${JSON.stringify(url)},reuse:'fixture',visible:false})`)
  const execute = expression => browserOwner.page.evaluate(expression.replaceAll('BROWSER_ID', JSON.stringify(browser.id)))
  await execute('bbar.browser.run(BROWSER_ID,[{type:"wait",selector:"#login"},{type:"click",selector:"#login"},{type:"wait",selector:"#signed-in"},{type:"input",selector:"#query",text:"中文查询"},{type:"keyboard",key:"Enter"}])')
  assert.equal(await execute('bbar.browser.evaluate(BROWSER_ID,\'return document.querySelector("#result").textContent\')'), '查询结果：中文查询')
  assert.equal(await execute('bbar.browser.evaluate(BROWSER_ID,\'return document.cookie\')'), '')
  const reused = await browserOwner.page.evaluate(`bbar.browser.create({url:${JSON.stringify(url)},reuse:'fixture',visible:false})`)
  assert.equal(reused.id, browser.id)
  const iframe = await execute('bbar.browser.run(BROWSER_ID,[{type:"iframe",selector:"#details"},{type:"extract",selector:"#frame-content"},{type:"mainFrame"}])')
  assert.equal(iframe[1], 'iframe 内容提取成功')
  await execute('(async()=>{window.transfer=await bbar.directory.space("temp");await bbar.directory.write(transfer.id,"上传中文.txt",new Uint8Array([104,105]),{truncate:true});window.uploadFile=await bbar.directory.open(transfer.id,"上传中文.txt");await bbar.browser.upload(BROWSER_ID,"#upload",[uploadFile.id]);})()')
  assert.equal(await execute('bbar.browser.evaluate(BROWSER_ID,\'return document.querySelector("#uploaded").textContent\')'), '上传中文.txt')
  const downloaded = await execute(`bbar.browser.download(BROWSER_ID,${JSON.stringify(new URL('download', url).href)},{directory:transfer.id,path:'报告.txt'})`)
  assert.match(await readFile(join(data, 'plugin-temp', browserOwner.token, '报告.txt'), 'utf8'), /HttpOnly/)
  await rejectsCode(browserOwner.page, `bbar.browser.download(${JSON.stringify(browser.id)},${JSON.stringify(new URL('download', url).href)},{directory:transfer.id,path:'报告.txt'})`, 'STATE_CONFLICT')
  const png = Buffer.from(await execute('bbar.browser.screenshot(BROWSER_ID,{fullPage:true}).then(bytes=>Array.from(bytes))'))
  assert.equal(png.subarray(1, 4).toString(), 'PNG'); await writeFile(join(root, 'browser.png'), png)
  const pdf = Buffer.from(await execute('bbar.browser.pdf(BROWSER_ID).then(bytes=>Array.from(bytes))'))
  assert.equal(pdf.subarray(0, 4).toString(), '%PDF'); await writeFile(join(root, 'browser.pdf'), pdf)
  const proxyRequests = []
  proxyServer = createHttpServer((incoming, outgoing) => {
    const destination = new URL(incoming.url, url)
    if (destination.hostname !== 'bbar-proxy.invalid') { outgoing.writeHead(403); outgoing.end(); return }
    proxyRequests.push({ path: destination.pathname, authenticated: incoming.headers.cookie?.includes('bbar_fixture=verified') ?? false })
    const request = httpRequest(new URL(destination.pathname + destination.search, url), { method: incoming.method, headers: incoming.headers }, response => { outgoing.writeHead(response.statusCode, response.headers); response.pipe(outgoing) })
    request.on('error', error => { outgoing.writeHead(502); outgoing.end(error.message) })
    incoming.pipe(request)
  })
  await new Promise(resolve => proxyServer.listen(0, '127.0.0.1', resolve))
  const proxy = `http://127.0.0.1:${proxyServer.address().port}`
  const proxied = await browserOwner.page.evaluate(`bbar.browser.create({url:'http://bbar-proxy.invalid/',proxy:${JSON.stringify(proxy)},reuse:'proxy',visible:false})`)
  await browserOwner.page.evaluate(`bbar.browser.run(${JSON.stringify(proxied.id)},[{type:'wait',selector:'#login'},{type:'click',selector:'#login'},{type:'wait',selector:'#signed-in'}])`)
  await browserOwner.page.evaluate(`bbar.browser.download(${JSON.stringify(proxied.id)},'http://bbar-proxy.invalid/download',{directory:transfer.id,path:'proxy-report.txt'})`)
  assert.match(await readFile(join(data, 'plugin-temp', browserOwner.token, 'proxy-report.txt'), 'utf8'), /HttpOnly/)
  assert.ok(proxyRequests.some(request => request.path === '/download' && request.authenticated))
  await browserOwner.page.evaluate(`bbar.browser.close(${JSON.stringify(proxied.id)})`)
  check('浏览器 HTTP 代理用于页面、登录 Cookie 与文件下载', { requests: proxyRequests })
  const transferDirectory = join(data, 'plugin-temp', browserOwner.token)
  const existingFiles = (await readdir(transferDirectory)).sort()
  await execute(`window.downloadCancelled=undefined;bbar.browser.download(BROWSER_ID,${JSON.stringify(new URL('slow-download', url).href)},{directory:transfer.id,path:'cancelled.bin'}).then(()=>{downloadCancelled='unexpected'},error=>{downloadCancelled=error.code});true`)
  await until(async () => (await readdir(transferDirectory)).length > existingFiles.length, '下载已创建临时文件')
  await execute('bbar.browser.stop(BROWSER_ID)')
  await until(() => browserOwner.page.evaluate('downloadCancelled==="CANCELLED"'), '文件下载已取消')
  await until(async () => JSON.stringify((await readdir(transferDirectory)).sort()) === JSON.stringify(existingFiles), '取消下载清理临时文件和目标')
  check('浏览器分块下载取消后没有目标文件或遗留临时文件', { files: existingFiles })
  await execute('window.cancelled=undefined;bbar.browser.run(BROWSER_ID,[{type:"wait",selector:"#missing",timeoutMs:30000}]).then(()=>{cancelled="unexpected"},error=>{cancelled=error.code});true')
  await until(async () => (await main.invoke('get_browser_sessions')).some(page => page.id === browser.id && page.state === 'running'), '浏览器等待开始')
  await main.invoke('browser_action', { id: browser.id, action: 'stop' })
  await until(() => browserOwner.page.evaluate('cancelled==="CANCELLED"'), '浏览器队列取消')
  const other = await open(specs[2])
  assert.deepEqual(await other.page.evaluate('bbar.browser.list()'), [])
  await rejectsCode(other.page, `bbar.browser.focus(${JSON.stringify(browser.id)})`, 'PERMISSION_DENIED')
  const browserTarget = await until(async () => (await discover()).find(target => target.url === url), '第三方浏览器 CDP')
  const untrusted = await connection(browserTarget)
  assert.equal(await untrusted.evaluate('typeof window.bbar'), 'undefined')
  await main.invoke('session_action', { token: browserOwner.token, action: 'close' })
  assert.deepEqual(await main.invoke('get_browser_sessions'), [])
  await main.invoke('session_action', { token: other.token, action: 'close' })
  check('浏览器表单键盘、HttpOnly 登录复用、iframe、上传下载、PNG/PDF、停止与插件隔离', { downloaded, pngBytes: png.length, pdfBytes: pdf.length })
  }

  if (!browserOnly) {
  const hmrPage = await open(specs[3])
  report.hmrDiagnostics = []
  await hmrPage.page.send('Log.enable')
  await hmrPage.page.send('Runtime.enable')
  hmrPage.page.socket.addEventListener('message', event => { const message = JSON.parse(event.data); if (['Log.entryAdded', 'Runtime.exceptionThrown'].includes(message.method)) report.hmrDiagnostics.push(message) })
  await until(() => hmrPage.page.evaluate('!!document.querySelector("textarea")'), `${frameworkName} 挂载`)
  await hmrPage.page.evaluate('window.hmrIdentity=crypto.getRandomValues(new Uint32Array(4)).join("-");const input=document.querySelector("textarea");Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,"value").set.call(input,"HMR 保留草稿");input.dispatchEvent(new Event("input",{bubbles:true}))')
  const hmrIdentity = await hmrPage.page.evaluate('hmrIdentity')
  const component = join(hmr, 'src', framework === 'react' ? 'App.jsx' : 'App.vue')
  await writeFile(component, (await readFile(component, 'utf8')).replace(`${frameworkName} 插件`, `${frameworkName} HMR 已更新`))
  await until(() => hmrPage.page.evaluate(`document.querySelector("h1").textContent===${JSON.stringify(`${frameworkName} HMR 已更新`)}`), `${frameworkName} 组件热更新`)
  assert.equal(await hmrPage.page.evaluate('document.querySelector("textarea").value'), 'HMR 保留草稿')
  assert.equal(await hmrPage.page.evaluate('hmrIdentity'), hmrIdentity)
  check(`${frameworkName} 模板真实组件 HMR 保留编辑状态和页面身份`, { token: hmrPage.token, hmrIdentity })
  await hmrPage.page.evaluate('bbar.storage.set("reconnect-proof",42)')
  await vite.close()
  await pause(700)
  vite = await createViteServer({ root: hmr, configFile: config, logLevel: 'warn' }); await vite.listen()
  report.hmrReconnectAttempts = []
  vite.httpServer.on('upgrade', request => report.hmrReconnectAttempts.push({ protocol: request.headers['sec-websocket-protocol'], origin: request.headers.origin }))
  if (process.argv.includes('--diagnose-reconnect')) {
    const ping = `new Promise(resolve=>{const ws=new WebSocket(${JSON.stringify(`ws://127.0.0.1:${vitePort}/`)},'vite-ping');ws.onopen=()=>{ws.close();resolve({connected:true})};ws.onerror=()=>resolve({connected:false});setTimeout(()=>{ws.close();resolve({timeout:true})},2000)})`
    report.hmrPagePing = await hmrPage.page.evaluate(ping)
    report.hmrWorkerChecks = []
    for (const target of (await discover()).filter(target => target.type === 'shared_worker')) {
      const worker = await connection(target)
      await worker.send('Runtime.enable')
      await worker.send('Network.enable')
      worker.socket.addEventListener('message', event => { const message = JSON.parse(event.data); if (['Runtime.exceptionThrown', 'Runtime.consoleAPICalled', 'Network.webSocketFrameError'].includes(message.method)) report.hmrDiagnostics.push(message) })
      report.hmrWorkerChecks.push({ script: await worker.evaluate('({functionType:typeof waitForSuccessfulPingInternal,mainType:typeof fn})'), ping: await worker.evaluate(ping) })
    }
  }
  const restarted = await until(async () => (await main.invoke('get_sessions')).find(view => view.session.id === manifest.id && view.session.token !== hmrPage.token && view.runtime.state === 'ready' && view.lifecycle !== 'initializing'), '开发服务恢复后重建初始化', 30000)
  const reconnect = await pluginConnection(restarted.session.token)
  assert.equal(await reconnect.evaluate('bbar.storage.get("reconnect-proof")'), 42)
  assert.equal(await reconnect.evaluate('document.querySelector("h1").textContent'), `${frameworkName} HMR 已更新`)
  assert.equal((await main.invoke('get_sessions')).filter(view => view.session.id === manifest.id).length, 1)
  await main.invoke('session_action', { token: restarted.session.token, action: 'close' })
  check(`${frameworkName} 模板开发服务重连与旧会话回收`, { originalToken: hmrPage.token, replacementToken: restarted.session.token, hmrIdentity })
  }
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) {
    try { report.sessions = await main.invoke('get_sessions'); report.browsers = await main.invoke('get_browser_sessions'); report.logs = await Promise.all(specs.map(spec => main.invoke('get_plugin_logs', { id: spec.manifest.id }))); await writeFile(join(root, 'failure.txt'), await main.evaluate('document.body.innerText')) }
    catch (captureError) { report.captureError = captureError.message }
  }
} finally {
  for (const client of connections) client.socket.close()
  if (vite) await vite.close()
  if (proxyServer) { proxyServer.closeAllConnections(); await new Promise(resolve => proxyServer.close(resolve)) }
  for (const process of children.reverse()) if (process.pid && process.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(process.pid), '/T', '/F'], { windowsHide: true })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'process.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`报告：${join(root, 'report.json')}`)
}
