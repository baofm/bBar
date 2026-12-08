import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { reviewBuild } from './lib/test-host.mjs'
import { mkdir, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const { build, executable } = await reviewBuild()
const root = resolve(`artifacts/settings-loading/${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const directories = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const report = { build, checks: [] }, clients = []
let host, main, browser, handle, keeper, output = '', injectionError
const pending = new Map()
let serial = 0
function send(method, params = {}, sessionId) {
  return new Promise((resolve, reject) => {
    const id = ++serial, timer = setTimeout(() => { pending.delete(id); reject(Error(`CDP timeout: ${method}`)) }, 10000)
    pending.set(id, { resolve, reject, timer })
    browser.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }))
  })
}
// Hold the initial data request in each newly created settings WebView. This
// tests the real SDK readiness boundary without slowing or changing host code.
const holdSnapshot = `(() => {
  const fetch=window.fetch;
  window.__snapshotHeld=false;
  let release;
  const gate=new Promise(resolve=>{release=resolve});
  window.__releaseSnapshot=()=>release(false);
  window.__failSnapshot=()=>{window.__snapshotFailed=true;release(true)};
  window.fetch=async function(url,options){
    if(String(url).endsWith('/management_request')&&JSON.parse(options.body).command==='get_snapshot'){
      if(!window.__snapshotHeld){window.__snapshotHeld=true;await gate}
      if(window.__snapshotFailed)return new Response(JSON.stringify('settings-loading-probe'),{headers:{'Content-Type':'application/json','Tauri-Response':'error'}});
    }
    if(String(url).endsWith('/plugin_request')&&JSON.parse(options.body).method==='runtime.initialized'){
      window.__initialFrame={boot:!!document.querySelector('.boot-state'),page:document.querySelector('.manager-content')?.dataset.page};
    }
    return fetch.call(this,url,options);
  };
})()`
const native = (action, extra = []) => {
  const value = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-input-native.ps1'), '-ProcessId', String(host.pid), '-WindowHandle', String(handle), '-Action', action, ...extra], { windowsHide: true, encoding: 'utf8' })
  assert.equal(value.status, 0, value.stderr)
  return value.stdout
}
const state = () => main.evaluate(`({height:innerHeight,loading:!!document.querySelector('.plugin-status-icon.is-loading'),failure:!!document.querySelector('.plugin-runtime-panel')})`)
const capture = name => {
  native('focus')
  native('screenshot', ['-OutputPath', join(root, `${name}.png`)])
}
async function open(page) {
  await until(() => main.evaluate('!!document.querySelector(".launcher-body")'), 'search page')
  if(page==='settings')await main.evaluate('document.querySelector(".brand-button").click()')
  else {
    const label=page==='functions'?'所有功能':'插件管理'
    await main.evaluate(`{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(label)};input.dispatchEvent(new Event('input',{bubbles:true}))}`)
    await until(()=>main.evaluate(`document.querySelector('#command-results')?.getAttribute('aria-busy')==='false'&&[...document.querySelectorAll('.command-activate')].some(button=>button.textContent.includes(${JSON.stringify(label)}))`),'search result')
    await main.evaluate(`[...document.querySelectorAll('.command-activate')].find(button=>button.textContent.includes(${JSON.stringify(label)})).click()`)
  }
  const session=(await until(async()=>(await main.invoke('get_sessions')).find(page=>page.session.id==='bbar.settings'),'settings session')).session
  const target = await until(async () => {
    if(injectionError)throw injectionError;
    return (await targets(directories)).find(target => target.url.includes(session.token.slice(7)))
  }, 'settings WebView')
  const client = await connect(target); clients.push(client)
  await until(() => client.evaluate('window.__snapshotHeld'), 'initial snapshot held')
  // Remove the temporary target before observing native presentation or
  // capturing the window; the real settings view is now available.
  await send('Target.closeTarget', { targetId: keeper }); keeper = undefined
  await pause(250)
  const waiting = { ...await state(), runtime: (await main.invoke('get_session', { token: session.token })).runtime, geometry: JSON.parse(native('geometry')) }
  report.checks.push({ name: `首次进入 ${page} 等待数据期间仅显示标题栏`, waiting })
  capture(`${page}-waiting`)
  assert.equal(waiting.runtime.state, 'loading')
  assert.equal(waiting.height, 64)
  assert.equal(waiting.geometry.clientHeight / waiting.geometry.scale, 64)
  assert.equal(waiting.loading, true)
  assert.equal(waiting.failure, false)
  assert.equal(await client.evaluate('!!document.querySelector(".boot-state") && !document.querySelector(".manager-layout")'), true)
  return { session, client }
}
async function ready(session, client, page) {
  await until(async () => (await main.invoke('get_session', { token: session.token })).runtime.state === 'ready', 'settings initialized')
  await until(async () => { const value=await state();return !value.loading&&value.height>64 }, 'content expanded')
  await until(()=>client.evaluate(`document.querySelector('.manager-content')?.dataset.page===${JSON.stringify(page)}`),'destination rendered')
  assert.equal(await client.evaluate('!!document.querySelector(".boot-state")'), false)
  const selected = await client.evaluate(`(()=>{const button=document.querySelector('.sidebar [aria-current="page"]'),highlight=button.querySelector('.nav-highlight');return {opacity:+getComputedStyle(highlight).opacity,offset:highlight.getBoundingClientRect().top-button.getBoundingClientRect().top}})()`)
  assert.deepEqual(selected, { opacity: 1, offset: 0 })
  capture(`${page}-ready`)
}
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', value => output += value); host.stderr.on('data', value => output += value)
  const target = await until(async () => (await targets(directories)).find(target => target.url === 'http://tauri.localhost/'), 'host')
  main = await connect(target); clients.push(main)
  await until(() => main.evaluate('!!document.querySelector(".launcher-body")'), 'host ready')
  // Establish the settings browser debugger before creating cold sessions.
  // Built-in settings can share this browser with the host.
  const warm = await main.invoke('open_settings', { destination: { page: 'settings' } })
  const pluginTarget = await until(async () => (await targets(directories)).find(target => target.url.includes(warm.token.slice(7))), 'settings browser')
  await until(async () => (await main.invoke('get_session', { token: warm.token })).runtime.state === 'ready', 'warmup ready')
  const version = await (await fetch(`http://${new URL(pluginTarget.webSocketDebuggerUrl).host}/json/version`)).json()
  browser = new WebSocket(version.webSocketDebuggerUrl)
  await new Promise((resolve, reject) => { browser.addEventListener('open', resolve, { once: true }); browser.addEventListener('error', reject, { once: true }) })
  browser.addEventListener('message', event => {
    const value=JSON.parse(event.data), request=pending.get(value.id)
    if(request){pending.delete(value.id);clearTimeout(request.timer);value.error?request.reject(Error(value.error.message)):request.resolve(value.result)}
    if(value.method==='Target.attachedToTarget')void(async()=>{
      const {sessionId,targetInfo}=value.params
      if(targetInfo.type==='page'){
        await send('Page.enable',{},sessionId)
        await send('Page.addScriptToEvaluateOnNewDocument',{source:holdSnapshot,runImmediately:true},sessionId)
      }
      await send('Runtime.runIfWaitingForDebugger',{},sessionId)
    })().catch(error=>{injectionError=error})
  })
  await send('Target.setAutoAttach', { autoAttach: true, waitForDebuggerOnStart: true, flatten: true })
  // Keep the profile's browser process alive after the warmup WebView closes.
  keeper = (await send('Target.createTarget', { url: 'about:blank', background: true })).targetId
  await main.invoke('session_action',{token:warm.token,action:'close'})
  const shown = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', 'show-main', '-FunctionKey', '10'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(shown.status, 0, shown.stderr)
  const listing = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', 'list'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(listing.status, 0, listing.stderr)
  handle = [JSON.parse(listing.stdout)].flat().find(window => window.Title === 'bBar').Handle
  for(const page of ['settings','functions']){
    const {session,client}=await open(page)
    await client.evaluate('window.__releaseSnapshot()')
    await ready(session,client,page)
    assert.deepEqual(await client.evaluate('window.__initialFrame'),{boot:false,page})
    report.checks.push({ name: `首次进入 ${page} 数据就绪后直接展示目标` })
    keeper = (await send('Target.createTarget', { url: 'about:blank', background: true })).targetId
    await main.invoke('session_action',{token:session.token,action:'close'})
  }
  const {session,client}=await open('plugins')
  await client.evaluate('window.__failSnapshot()')
  await until(()=>client.evaluate('document.querySelector(".boot-state")?.textContent.includes("settings-loading-probe")'),'actionable initialization error')
  await until(async()=>!(await state()).loading&&(await state()).height>64,'error expanded')
  assert.equal(await client.evaluate('!!document.querySelector(".boot-state button")'),true)
  capture('initial-error')
  await client.evaluate('window.__snapshotFailed=false;document.querySelector(".boot-state button").click()')
  await ready(session,client,'plugins')
  report.checks.push({ name: '初始化读取失败显示重试入口，重试后恢复目标页' })
  report.passed=true
  console.log(`PASS ${report.checks.length} 组设置初始化检查`)
} catch(error) {
  report.passed=false;report.error=error.stack;process.exitCode=1;console.error(error)
} finally {
  if(keeper)await send('Target.closeTarget',{targetId:keeper}).catch(()=>{})
  for(const request of pending.values())clearTimeout(request.timer)
  browser?.close();clients.forEach(client=>client.socket.close());host?.kill()
  await writeFile(join(root,'host.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n')
  console.log(`报告：${join(root,'report.json')}`)
}
