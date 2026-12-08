import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve('artifacts/wake-methods/run-' + Date.now()), data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
const pluginRoot = resolve('tests/fixtures/ui-probe')
const manifest = JSON.parse(await readFile(join(pluginRoot, 'bbar.json'), 'utf8'))
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), pluginRoot, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', doubleCtrl: true, floatingBall: true, autoPasteSeconds: -1, autoClearSeconds: 30, hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const report = { build, checks: [] }, pages = []
let host, main, ball, log = ''
const check = name => { report.checks.push(name); console.log('PASS ' + name) }
const nativeArgs = (file, args) => ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', file), '-ProcessId', String(host.pid), ...args]
const native = (file, args = []) => {
  const result = spawnSync('powershell.exe', nativeArgs(file, args), { windowsHide: true, encoding: 'utf8', timeout: 15000 })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout
}
const nativeAsync = (file, args) => new Promise((resolve, reject) => {
  const task = spawn('powershell.exe', nativeArgs(file, args), { windowsHide: true })
  let output = ''
  task.stdout.on('data', value => output += value); task.stderr.on('data', value => output += value)
  task.on('error', reject); task.on('exit', code => code === 0 ? resolve(output) : reject(new Error(output)))
})
const windows = () => [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat()
const mainWindow = () => windows().find(window => window.Title === 'bBar')
const input = action => {
  const result = native('launcher-feature-input.ps1', ['-Action', action])
  log += '\n[test] ' + action + '\n' + result
  return result
}
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const page = await connect(target); pages.push(page); return page }
const save = async change => {
  const current = await main.invoke('get_snapshot')
  await main.invoke('save_settings', { settings: { ...current.settings, ...change } })
}
const visible = async expected => {
  await until(() => mainWindow().Visible === expected, expected ? '主窗口显示' : '主窗口隐藏', 5000)
  await pause(200)
  assert.equal(mainWindow().Visible, expected, '不得重复切换窗口')
}
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, BBAR_TRACE_WAKE: '1', WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', value => log += value); host.stderr.on('data', value => log += value)
  main = await connection(await until(async () => (await discover()).find(t => t.url === 'http://tauri.localhost/'), '主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'), '主页面初始化')
  ball = await connection(await until(async () => (await discover()).find(t => t.url.includes('window=floating-ball')), '悬浮球'))
  await until(() => ball.evaluate('!!document.querySelector("button")'), '悬浮球初始化')
  await ball.evaluate(`window.__pointerEvents=[];
    for(const event of ['pointerdown','pointerup','pointercancel','lostpointercapture'])
      document.addEventListener(event,e=>{window.__pointerEvents.push({event,time:e.timeStamp,x:e.screenX,y:e.screenY});if(window.__pointerEvents.length>40)window.__pointerEvents.shift()},true)`)
  await main.invoke('hide_window')
  for (const action of ['double-ctrl', 'double-right-ctrl']) {
    input(action); await visible(true)
    input(action); await visible(false)
    input(action); await visible(true)
    input('ctrl-chord-tap'); await visible(true)
    input(action); await visible(false)
  }
  check('左右 Ctrl 均可显示→隐藏→显示；Ctrl+C 后单击 Ctrl 不误触')
  await save({ doubleCtrl: false })
  input('double-ctrl'); await visible(false)
  native('window-test-native.ps1', ['-Action', 'show-main', '-FunctionKey', '10'])
  input('double-ctrl'); await visible(true)
  await save({ doubleCtrl: true })
  input('double-ctrl'); await visible(false)
  check('关闭双击 Ctrl 后前后台均不触发，重新启用立即生效')

  const ballHandle = windows().find(window => window.Title === 'bBar 悬浮球').Handle
  const mainHandle = mainWindow().Handle
  await save({ hideOnBlur: true })
  report.clickLatency = []
  for (const duration of [30, 280, 30]) {
    for (const expected of [true, false]) {
      const events = JSON.parse(native('floating-ball-timing.ps1', ['-WindowHandle', String(ballHandle), '-MainWindowHandle', String(mainHandle), '-PressMilliseconds', String(duration)]))
      const release = events.find(event => event.kind === 'up')
      const transitions = events.filter(event => event.kind === 'shown' || event.kind === 'hidden')
      assert.equal(transitions.length, 1, '一次单击只能切换一次窗口')
      const latencyMs = transitions[0].ms - release.ms
      report.clickLatency.push({ duration, expected, latencyMs, events })
      assert.ok(latencyMs >= 0 && latencyMs < 150, `松开鼠标后应在 150ms 内响应，实际 ${latencyMs.toFixed(1)}ms`)
      await visible(expected)
    }
  }
  check('开启失焦隐藏后，短按和较慢单击均在松开鼠标后 150ms 内交替显示、隐藏主窗口')
  const doubleClickMs = await ball.invoke('floating_ball_ready')
  assert.ok(doubleClickMs > 0)
  report.doubleClickMs = doubleClickMs
  await main.evaluate(`(async()=>{
    window.__ballEvents=[];
    for(const event of ['launcher-shown','launcher-hidden','launcher-reset'])
      await window.__TAURI_INTERNALS__.invoke('plugin:event|listen',{event,target:{kind:'Any'},handler:window.__TAURI_INTERNALS__.transformCallback(message=>window.__ballEvents.push({event,payload:message.payload}))});
  })()`)
  const setQuery = value => main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(value)};input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
  const doubleClick = async (interval = 100) => {
    const initiallyVisible = mainWindow().Visible
    await main.evaluate('window.__ballEvents=[]')
    native('launcher-feature-input.ps1', ['-Action', 'ball-double-click', '-WindowHandle', String(ballHandle), '-PressMilliseconds', '30', '-ClickIntervalMilliseconds', String(interval)])
    await visible(true)
    await until(() => main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".app-shell.plugin-open,.app-shell.manager-open")&&document.querySelector(".search-field input").value===""'), '双击返回空白搜索')
    await pause(doubleClickMs + 100)
    const events = await main.evaluate('window.__ballEvents')
    assert.equal(events.filter(item => item.event === 'launcher-reset').length, 1)
    assert.equal(events[0].event, initiallyVisible ? 'launcher-hidden' : 'launcher-shown', '第一击立即切换窗口')
    assert.equal(events.filter(item => item.event === 'launcher-hidden').length, initiallyVisible ? 1 : 0, '第二击不得再次隐藏窗口')
    assert.equal(events.filter(item => item.event === 'launcher-shown').at(-1).payload.clipboard, false, '双击返回时不得重新回填剪贴板')
    assert.equal(await main.evaluate('document.activeElement===document.querySelector(".search-field input")'), true)
    assert.equal(mainWindow().Visible, true)
  }
  await save({ autoPasteSeconds: 60 })
  for (const initiallyVisible of [false, true]) {
    for (const interval of [60, Math.max(60, doubleClickMs - 120)]) {
      await setQuery('double-click 中文搜索')
      if (!initiallyVisible) await main.invoke('hide_window')
      await doubleClick(interval)
    }
  }
  await doubleClick()
  check('真实快、慢双击的第一击立即响应，第二击清空搜索并保持显示；空首页双击最终聚焦搜索框')

  await main.evaluate(`window.__savedFetch=window.fetch;window.__clipboardReads=0;window.__clipboardResolved=0;window.__clipboardDelay=1600;
    window.fetch=async(url,options)=>{
      if(url===window.__TAURI_INTERNALS__.convertFileSrc('capture_launcher_clipboard','ipc')){
        window.__clipboardReads++;
        await new Promise(resolve=>setTimeout(resolve,window.__clipboardDelay));
        window.__clipboardResolved++;
        return new Response(JSON.stringify({type:'text',text:'迟到的剪贴板内容',path:null}),{headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
      }
      return window.__savedFetch(url,options);
    }`)
  await main.invoke('hide_window')
  await doubleClick(60)
  await until(() => main.evaluate('window.__clipboardResolved===1'), '首击剪贴板读取结束')
  assert.equal(await main.evaluate('window.__clipboardReads'), 1)
  assert.equal(await main.evaluate('!!document.querySelector(".text-context,.path-context,.attachment-tag")'), false)
  assert.equal(await main.evaluate('document.querySelector(".search-field input").disabled'), false)
  check('双击可取消首击正在读取的剪贴板，晚到结果不会重新填回内容或锁住输入框')
  await main.evaluate('window.__clipboardDelay=0')
  await main.invoke('hide_window')
  native('launcher-feature-input.ps1', ['-Action', 'ball-click', '-WindowHandle', String(ballHandle)])
  await visible(true)
  await until(() => main.evaluate('!!document.querySelector(".text-context")'), '单击正常回填剪贴板')
  await doubleClick()
  await main.evaluate('window.fetch=window.__savedFetch;delete window.__savedFetch')
  check('普通单击继续支持自动粘贴，双击后可清空已填回的内容')

  await ball.evaluate(`window.__savedFetch=window.fetch;window.__clickActions=[];
    window.fetch=async(url,options)=>{
      if(url===window.__TAURI_INTERNALS__.convertFileSrc('floating_ball_action','ipc')){
        const action=JSON.parse(options.body).action;
        window.__clickActions.push(action);
        if(action==='show')await new Promise(resolve=>setTimeout(resolve,350));
      }
      return window.__savedFetch(url,options);
    }`)
  await main.invoke('hide_window')
  await doubleClick(40)
  assert.deepEqual(await ball.evaluate('window.__clickActions'), ['show', 'reset'])
  await ball.evaluate('window.fetch=window.__savedFetch;delete window.__savedFetch')
  check('首击窗口调用尚未完成时，快速第二击仍按顺序执行且不丢失')
  await save({ autoPasteSeconds: -1 })
  await setQuery('保留给设置页的旧搜索')
  await main.evaluate('document.querySelector(".brand-button").click()')
  await until(() => main.evaluate('!!document.querySelector(".settings-page")'), '设置页')
  await doubleClick()
  check('设置页双击返回首页并清除进入设置前的搜索文字')
  await setQuery('两个独立单击保留此搜索')
  await main.evaluate('window.__ballEvents=[]')
  native('launcher-feature-input.ps1', ['-Action', 'ball-double-click', '-WindowHandle', String(ballHandle), '-PressMilliseconds', '30', '-ClickIntervalMilliseconds', String(doubleClickMs + 150)])
  await visible(true)
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'), '两个独立单击保留此搜索')
  assert.deepEqual((await main.evaluate('window.__ballEvents')).map(item => item.event), ['launcher-hidden', 'launcher-shown'])
  check('超过系统双击间隔的两次单击仍隐藏后显示，不误清空')
  await doubleClick()
  await save({ hideOnBlur: false })
  await main.invoke('hide_window')
  const file = join(root, '中文 drop.txt'), folder = join(root, '文件夹')
  await writeFile(file, 'native drop fixture'); await mkdir(folder)
  await main.evaluate(`window.__dropCount=0;window.__TAURI_INTERNALS__.invoke('plugin:event|listen',{event:'input-captured',target:{kind:'Any'},handler:window.__TAURI_INTERNALS__.transformCallback(()=>window.__dropCount++)})`)
  const dropArgs = path => ['-WindowHandle', String(ballHandle), '-FilePath', path, '-X', '28', '-Y', '28']
  const cancelled = nativeAsync('window-file-drop.ps1', [...dropArgs(file), '-CancelDrop', '-HoverMilliseconds', '1200'])
  await until(() => ball.evaluate('!!document.querySelector(".drop-hover")'), '拖入高亮')
  await cancelled
  await until(() => ball.evaluate('!document.querySelector(".drop-hover")'), '取消后移除高亮')
  await visible(false)
  assert.equal(await main.evaluate('window.__dropCount'), 0)
  check('原生拖入时高亮，取消后清除高亮且不打开主窗口')
  for (const [path, label] of [[file, '中文 drop.txt'], [folder, '文件夹']]) {
    const count = await main.evaluate('window.__dropCount')
    native('window-file-drop.ps1', dropArgs(path))
    await visible(true)
    await until(() => main.evaluate(`document.querySelector('.attachment-tag')?.textContent.includes(${JSON.stringify(label)})`), '文件路径回填')
    assert.equal(await main.evaluate('window.__dropCount'), count + 1, '同一次拖入只处理一次')
    await main.invoke('hide_window')
  }
  check('原生 OLE 文件和文件夹拖入均接受，显示正确附件且每次只处理一次')
  await main.evaluate(`window.__savedFetch=window.fetch;window.__clearedInputs=0;window.__clipboardReads=0;
    window.fetch=async(url,options)=>{
      if(url===window.__TAURI_INTERNALS__.convertFileSrc('capture_launcher_clipboard','ipc')){
        window.__clipboardReads++;
        return new Response(JSON.stringify({type:'text',text:'不应在双击后粘贴',path:null}),{headers:{'Content-Type':'application/json','Tauri-Response':'ok'}});
      }
      const result=await window.__savedFetch(url,options);
      if(url===window.__TAURI_INTERNALS__.convertFileSrc('clear_input','ipc')){await new Promise(resolve=>setTimeout(resolve,450));window.__clearedInputs++;}
      return result;
    }`)
  await pause(30100)
  await doubleClick()
  await until(() => main.evaluate('window.__clearedInputs===1'), '首击自动清空附件结束')
  assert.equal(await main.evaluate('window.__clipboardReads'), 0, '双击后，较早的显示事件不得再启动自动粘贴')
  await main.evaluate('window.fetch=window.__savedFetch;delete window.__savedFetch')
  assert.equal(await main.evaluate('!!document.querySelector(".attachment-tag")'), false)
  check('双击清空文件附件；首击自动清空尚未完成时，也不会在双击后重新启动粘贴')
  await main.invoke('hide_window')
  native('launcher-feature-input.ps1', ['-Action', 'ball-click', '-WindowHandle', String(ballHandle)])
  await visible(true)
  const geometry = () => JSON.parse(native('window-input-native.ps1', ['-Action', 'geometry', '-WindowHandle', String(ballHandle)]))
  const before = geometry()
  native('launcher-feature-input.ps1', ['-Action', 'ball-drag', '-WindowHandle', String(ballHandle)])
  const after = geometry()
  assert.ok(Math.abs(after.x - before.x) > 30 && Math.abs(after.y - before.y) > 15)
  check('悬浮球点击和拖动位置正常')
  const mainDrops = await main.evaluate('window.__dropCount')
  native('window-file-drop.ps1', ['-WindowHandle', String(mainWindow().Handle), '-FilePath', file, '-X', '330', '-Y', '30'])
  await until(async () => await main.evaluate('window.__dropCount') === mainDrops + 1, '主窗口原生拖入')
  check('主搜索窗口原生文件拖入未受影响')

  await doubleClick()
  await setQuery('界面验收')
  await until(() => main.evaluate('Array.from(document.querySelectorAll(".command-activate")).some(button=>button.textContent.includes("界面验收")&&!button.disabled&&button.getAttribute("aria-disabled")!=="true")'), '测试插件搜索结果可执行')
  await main.evaluate('Array.from(document.querySelectorAll(".command-activate")).find(button=>button.textContent.includes("界面验收")).click()')
  await until(() => main.evaluate('!!document.querySelector(".app-shell.plugin-open")'), '从搜索结果打开测试插件')
  const active = (await main.invoke('get_sessions')).find(page => page.session.id === manifest.id).session
  const retained = await connection(await until(async () => (await discover()).find(t => t.url.includes(active.token.slice(7))), '插件双击测试页面'))
  await retained.evaluate('document.querySelector("#example").click();bbar.configureSubInput({visible:true,placeholder:"双击返回测试"})')
  await until(() => main.evaluate('document.querySelector(".search-field input")?.placeholder==="双击返回测试"'), '插件搜索栏显示')
  await setQuery('保留插件子输入')
  await save({ hideOnBlur: true })
  await doubleClick()
  const background = await main.invoke('get_session', { token: active.token })
  assert.equal(background.lifecycle, 'background')
  assert.equal(background.subInput, '保留插件子输入')
  assert.equal(await retained.evaluate('document.querySelector("#input").value'), 'ui-probe draft / 中文草稿')
  await main.invoke('session_action', { token: active.token, action: 'focus' })
  await until(() => main.evaluate('!!document.querySelector(".app-shell.plugin-open")'), '重新进入后台插件')
  await main.invoke('hide_window')
  await doubleClick()
  assert.equal((await main.invoke('get_session', { token: active.token })).lifecycle, 'background')
  await main.invoke('session_action', { token: active.token, action: 'close' })
  await save({ hideOnBlur: false })
  check('带子输入的插件页在显示或隐藏时双击均正常返回空白首页；插件进入后台且草稿和子输入保留')

  const session = (await main.invoke('execute_command', { id: 'plugin:test.bbar.ui-probe:main:open', query: '' })).plugin
  await until(async () => (await main.invoke('get_session', { token: session.token })).runtime.state === 'ready', '测试页面就绪')
  await main.invoke('session_action', { token: session.token, action: 'focus' })
  await until(() => main.evaluate('!!document.querySelector(".app-shell.plugin-open")'), '测试宿主页面切换完成')
  const plugin = await connection(await until(async () => (await discover()).find(t => t.url.includes(session.token.slice(7))), '测试页面'))
  native('window-input-native.ps1', ['-Action', 'focus', '-WindowHandle', String(mainWindow().Handle)])
  native('window-input-native.ps1', ['-Action', 'click', '-WindowHandle', String(mainWindow().Handle), '-X', '180', '-Y', '240'])
  await until(() => plugin.evaluate('document.hasFocus()'), '内嵌插件输入焦点')
  input('double-ctrl'); await visible(false)
  input('double-ctrl'); await visible(true)
  check('内嵌插件输入框焦点下双击 Ctrl 可隐藏主窗口并再次唤出')
  await main.invoke('detach_session', { token: session.token })
  await main.invoke('hide_window')
  const detached = await until(() => windows().find(window => window.Title === '界面测试 · 界面验收' && window.Visible), '分离窗口')
  native('window-input-native.ps1', ['-Action', 'focus', '-WindowHandle', String(detached.Handle)])
  native('window-input-native.ps1', ['-Action', 'click', '-WindowHandle', String(detached.Handle), '-X', '180', '-Y', '200'])
  await until(() => plugin.evaluate('document.hasFocus()'), '独立插件焦点')
  input('double-ctrl'); await visible(true)
  input('double-ctrl'); await visible(false)
  assert.ok(windows().find(window => window.Handle === detached.Handle).Visible)
  check('独立插件焦点下双击 Ctrl 控制主窗口，插件窗口继续保留')
  await main.invoke('session_action', { token: session.token, action: 'close' })
  await save({ floatingBall: false })
  assert.equal(windows().find(window => window.Handle === ballHandle).Visible, false)
  check('悬浮球总开关仍可关闭窗口')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (host && host.exitCode === null) report.windows = windows()
  if (main) {
    report.sessions = await main.invoke('get_sessions').catch(() => null)
    report.mainUi = await main.evaluate('document.body.innerText').catch(() => null)
    report.testState = await main.evaluate('({events:window.__ballEvents,clipboardReads:window.__clipboardReads,clipboardResolved:window.__clipboardResolved,clearedInputs:window.__clearedInputs})').catch(() => null)
  }
  if (ball) report.pointerEvents = await ball.evaluate('window.__pointerEvents').catch(() => null)
} finally {
  for (const page of pages) page.socket.close()
  if (host && host.exitCode === null) { host.kill(); await new Promise(resolve => host.once('exit', resolve)) }
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  await writeFile(join(root, 'host.log'), log)
  console.log('报告：' + join(root, 'report.json'))
}
