import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile, unlink } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const buildDirectory = resolve(process.argv[2] || 'debug-review')
const build = JSON.parse(await readFile(join(buildDirectory, 'build.json'), 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = join(buildDirectory, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve('artifacts/screen-selection/run-' + Date.now())
const data = join(root, 'data'), backdropDirectory = join(root, 'backdrop'), clipboardDirectory = join(root, 'clipboard')
await mkdir(data, { recursive: true })
await mkdir(clipboardDirectory)
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({
  shortcut: 'Ctrl+Alt+Shift+F10', floatingBall: true, doubleCtrl: false,
  hideOnBlur: false, launchAtLogin: false, autoPasteSeconds: -1,
  superPanel: { masterEnabled: false },
}))
db.close()
const report = { build, checks: [], captures: [] }, pages = []
let host, backdrop, receiver, main, ball, serial = 0, log = ''
const powershell = (file, args = []) => ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', file), ...args]
const native = (file, args = []) => {
  const result = spawnSync('powershell.exe', powershell(file, args), { windowsHide: true, encoding: 'utf8', timeout: 15000 })
  assert.equal(result.status, 0, result.stderr || result.stdout)
  return result.stdout
}
const windows = () => [JSON.parse(native('window-test-native.ps1', ['-ProcessId', String(host.pid), '-Action', 'list']))].flat()
const input = (handle, action, args = []) => native('window-input-native.ps1', ['-ProcessId', String(host.pid), '-WindowHandle', String(handle), '-Action', action, ...args])
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const page = await connect(target); pages.push(page); return page }
const check = name => { report.checks.push(name); console.log('PASS ' + name) }
async function clipboard(op, text) {
  const id = String(++serial)
  await writeFile(join(clipboardDirectory, `command-${id}.json`), JSON.stringify({ id, op, text }))
  const response = await until(async () => {
    try { return JSON.parse(await readFile(join(clipboardDirectory, `response-${id}.json`), 'utf8')) }
    catch (error) { if (error.code === 'ENOENT') return false; throw error }
  }, '剪贴板助手 ' + op)
  if (response.error) throw new Error(response.error)
  return response.value
}
const capture = name => {
  const value = JSON.parse(native('screen-selection-native.ps1', ['-Action', 'capture', '-OutputDirectory', join(root, name)]))
  report.captures.push({ name, screens: value })
  return value
}
function assertBackdrop(screens, dimmed) {
  for (const screen of screens) {
    for (const [index, expected] of [[40, 100, 200], [200, 80, 40]].entries()) {
      const actual = screen.samples[index]
      assert.ok(actual.every((channel, i) => Math.abs(channel - expected[i] * (dimmed ? 0.9 : 1)) <= 8), `${screen.name} sample ${index}: ${actual}; expected ${dimmed ? 'dimmed ' : ''}${expected}`)
    }
  }
}
async function openSelection() {
  const ballWindow = await until(() => windows().find(window => window.Title === 'bBar 悬浮球' && window.Visible), '悬浮球恢复')
  await main.invoke('hide_window')
  native('launcher-feature-input.ps1', ['-ProcessId', String(host.pid), '-WindowHandle', String(ballWindow.Handle), '-Action', 'ball-hold'])
  const selectors = await until(async () => {
    const found = (await discover()).filter(target => target.url.includes('window=screen'))
    return found.length === report.monitors.length && found
  }, '所有屏幕的选区页面')
  const connected = []
  for (const target of selectors) {
    const page = await connection(target)
    await until(() => page.evaluate('!!document.querySelector(".screen-overlay")'), '选区页面加载')
    connected.push({ page, target, info: await page.evaluate('({label:window.__TAURI_INTERNALS__.metadata.currentWindow.label,width:innerWidth,height:innerHeight,scale:devicePixelRatio,background:getComputedStyle(document.documentElement).backgroundColor})') })
  }
  report.pages = connected.map(({ info }) => info)
  await pause(300)
  return connected
}
async function cancelSelection(selector) {
  await selector.page.evaluate('document.dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true}));true')
  await until(async () => (await discover()).every(target => !target.url.includes('window=screen')), '选区窗口销毁')
  await until(() => ball.evaluate('document.querySelector("button").getAttribute("aria-busy")==="false"'), '长按操作结束')
}
async function openColor(monitor) {
  native('window-test-native.ps1', ['-ProcessId', String(host.pid), '-Action', 'show-main', '-FunctionKey', '10'])
  await main.evaluate('window.__colorResult=null;window.__TAURI_INTERNALS__.invoke("execute_command",{id:"builtin:color",query:""}).then(value=>window.__colorResult=value);true')
  const found = await until(async () => {
    const pages = (await discover()).filter(target => target.url.includes('mode=color'))
    return pages.length === report.monitors.length && pages
  }, '取色页面')
  const overlays = windows().filter(window => window.Title === 'bBar 屏幕选择')
    .map(window => ({ ...window, ...JSON.parse(input(window.Handle, 'geometry')) }))
  const overlay = overlays.find(window => window.x === monitor.x && window.y === monitor.y)
  const connected = await Promise.all(found.map(connection))
  input(overlay.Handle, 'focus')
  input(overlay.Handle, 'move', ['-X', '300', '-Y', '300'])
  const page = await until(async () => {
    for (const page of connected) {
      const id = await page.evaluate('new URLSearchParams(location.search).get("request")')
      if (await page.invoke('preview_screen_color', { id })) return page
    }
    return false
  }, '光标所在显示器取色页面')
  return { page, overlay, connected }
}
async function colorResult() {
  const result = await until(() => main.evaluate('window.__colorResult'), '取色结果')
  await until(async () => (await discover()).every(target => !target.url.includes('window=screen')), '取色窗口回收')
  return result
}
async function trackMagnifier(page, overlay, monitor, delay) {
  await page.evaluate(`(() => {
    const original=window.fetch;
    const state=window.__motion={samples:[],immediateErrors:[],reads:0,inflight:0,maxInflight:0,pointer:null,lastFrame:0,frame:0,raw:'onpointerrawupdate' in window};
    window.fetch=async function(resource,...args) {
      if(!String(resource).endsWith('/preview_screen_color'))return original.call(this,resource,...args);
      state.reads++;state.maxInflight=Math.max(state.maxInflight,++state.inflight);
      try { const value=await original.call(this,resource,...args);if(${delay})await new Promise(resolve=>setTimeout(resolve,${delay}));return value; }
      finally {state.inflight--;}
    };
    const pointer=event=>{
      const p=event.getCoalescedEvents?.().at(-1)??event;
      state.pointer={x:p.clientX,y:p.clientY,at:performance.now()};
      const box=document.querySelector('.color-preview').getBoundingClientRect();
      state.immediateErrors.push(Math.max(Math.abs(box.x-p.clientX-12),Math.abs(box.y-p.clientY-12)));
    };
    const eventType=state.raw?'pointerrawupdate':'pointermove';
    document.addEventListener(eventType,pointer);
    const tick=now=>{
      const box=document.querySelector('.color-preview')?.getBoundingClientRect(),p=state.pointer;
      if(box&&p&&now-p.at<100)state.samples.push({error:Math.max(Math.abs(box.x-p.x-12),Math.abs(box.y-p.y-12)),frameMs:now-state.lastFrame});
      state.lastFrame=now;state.frame=requestAnimationFrame(tick);
    };
    state.frame=requestAnimationFrame(tick);
    state.stop=()=>{cancelAnimationFrame(state.frame);document.removeEventListener(eventType,pointer);window.fetch=original;};
  })()`)
  input(overlay.Handle, 'glide', ['-X', '120', '-Y', '150', '-DeltaX', String(Math.round(600 * monitor.scale)), '-DeltaY', String(Math.round(100 * monitor.scale)), '-MoveInterval', '2'])
  const measurement = await page.evaluate(`(() => {
    const state=window.__motion;state.stop();
    const percentile=(key,p)=>{const values=state.samples.map(s=>s[key]).sort((a,b)=>a-b);return values[Math.floor((values.length-1)*p)]};
    return {frames:state.samples.length,raw:state.raw,pointerEvents:state.immediateErrors.length,maxImmediateError:Math.max(...state.immediateErrors),reads:state.reads,maxInflight:state.maxInflight,p95Error:percentile('error',.95),maxError:percentile('error',1),p95FrameMs:percentile('frameMs',.95)};
  })()`)
  report.motion ??= []
  report.motion.push({ monitor: monitor.name, delay, ...measurement })
  assert.ok(measurement.frames >= 20, JSON.stringify(measurement))
  assert.ok(measurement.p95Error <= 2, `放大镜落后鼠标：${JSON.stringify(measurement)}`)
  assert.ok(measurement.pointerEvents >= 20 && measurement.maxImmediateError <= 2, `位置应在指针事件中立即更新：${JSON.stringify(measurement)}`)
  assert.equal(measurement.maxInflight, 1, '屏幕读取不能积压')
  check(`${monitor.name}：连续移动跟随（读取额外延迟 ${delay}ms），位置误差 P95 ${measurement.p95Error.toFixed(2)}px`)
}
try {
  receiver = spawn('powershell.exe', powershell('desktop-test-receiver.ps1', ['-Directory', clipboardDirectory]), { windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] })
  receiver.stderr.on('data', bytes => log += bytes)
  await until(async () => {
    try { return JSON.parse(await readFile(join(clipboardDirectory, 'ready.json'), 'utf8')) }
    catch (error) { if (error.code === 'ENOENT') return false; throw error }
  }, '剪贴板备份')
  backdrop = spawn('powershell.exe', powershell('screen-selection-native.ps1', ['-Action', 'backdrop', '-OutputDirectory', backdropDirectory]), { windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] })
  backdrop.stderr.on('data', bytes => log += bytes)
  report.monitors = await until(async () => {
    try { return JSON.parse(await readFile(join(backdropDirectory, 'ready.json'), 'utf8')) }
    catch (error) { if (error.code === 'ENOENT') return false; throw error }
  }, '多屏测试背景')
  assert.ok(report.monitors.length >= 2, '此回归需要至少两块显示器')
  assertBackdrop(capture('baseline'), false)
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => log += bytes); host.stderr.on('data', bytes => log += bytes)
  main = await connection(await until(async () => (await discover()).find(target => target.url === 'http://tauri.localhost/'), '主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button")'), '主页面初始化')
  ball = await connection(await until(async () => (await discover()).find(target => target.url.includes('window=floating-ball')), '悬浮球页面'))
  let selectors = await openSelection()
  const first = capture('long-hold')
  await cancelSelection(selectors[0])
  assertBackdrop(first, true)
  check('真实长按悬浮球后，每块屏幕均透出桌面背景')

  selectors = await openSelection()
  const overlayWindows = windows().filter(window => window.Title === 'bBar 屏幕选择')
  report.geometry = overlayWindows.map(window => ({ ...window, ...JSON.parse(input(window.Handle, 'geometry')) }))
  report.selections = []
  for (const monitor of report.monitors) {
    const window = report.geometry.find(window => window.x === monitor.x && window.y === monitor.y)
    assert.ok(window, `缺少覆盖屏幕 ${monitor.name} 的窗口`)
    assert.equal(window.width, monitor.width)
    assert.equal(window.height, monitor.height)
    assert.equal(window.scale, monitor.scale)
    input(window.Handle, 'focus')
    assertBackdrop(capture('focus-' + monitor.name.replace(/\W/g, '')), true)
  }
  await cancelSelection(selectors[0])
  check('每屏窗口尺寸、DPI 正确，切换焦点后仍透明')
  assertBackdrop(capture('cancelled'), false)
  check('Esc 取消后，全部覆盖窗口关闭并恢复悬浮球')

  for (const monitor of report.monitors) {
    await openSelection()
    const overlay = windows().filter(window => window.Title === 'bBar 屏幕选择')
      .map(window => ({ ...window, ...JSON.parse(input(window.Handle, 'geometry')) }))
      .find(window => window.x === monitor.x && window.y === monitor.y)
    input(overlay.Handle, 'focus')
    input(overlay.Handle, 'drag', ['-X', String((monitor.width / 2 - 40) / monitor.scale), '-Y', '200', '-DeltaX', '90', '-DeltaY', '70'])
    await until(async () => (await discover()).every(target => !target.url.includes('window=screen')), '截图完成后回收覆盖窗口')
    await until(() => main.evaluate('document.querySelector(".image-input-thumbnail")?.title === "90 × 70"'), '截图尺寸回填')
    const copied = await clipboard('checkClipboard')
    assert.equal(copied.imageWidth, 90)
    assert.equal(copied.imageHeight, 70)
    const pixels = await main.evaluate(`(async()=>{
      const image=document.querySelector('.image-input-thumbnail img');
      await image.decode();
      const canvas=document.createElement('canvas');canvas.width=image.naturalWidth;canvas.height=image.naturalHeight;
      const context=canvas.getContext('2d');context.drawImage(image,0,0);
      return [0.2,0.8].map(x=>Array.from(context.getImageData(Math.floor(canvas.width*x),Math.floor(canvas.height/2),1,1).data).slice(0,3));
    })()`)
    report.selections.push({ monitor: monitor.name, pixels })
    const thumbnail = await main.evaluate('document.querySelector(".image-input-thumbnail img").src')
    await writeFile(join(root, `selection-${report.selections.length}.png`), Buffer.from(thumbnail.split(',')[1], 'base64'))
    await main.evaluate(`document.querySelector('.search-field input').dispatchEvent(new KeyboardEvent('keydown',{key:'Backspace',bubbles:true}));true`)
    await until(() => main.evaluate('!document.querySelector(".image-input-thumbnail")'), '清除测试截图')
  }
  for (const selection of report.selections) {
    assert.deepEqual(selection.pixels, [[40, 100, 200], [200, 80, 40]], '截图应保留所选区域的原始像素，不含遮罩')
    check(`${selection.monitor}：原生鼠标框选、90×70 像素尺寸、屏幕坐标和剪贴板图片正确`)
  }

  report.colors = []
  for (const monitor of report.monitors) {
    const { page, overlay, connected } = await openColor(monitor)
    const move = (x, y) => input(overlay.Handle, 'move', ['-X', String(x / monitor.scale), '-Y', String(y / monitor.scale)])
    const expected = async (hex, rgb) => {
      try { await until(() => page.evaluate(`document.querySelector('.color-values strong')?.textContent === ${JSON.stringify(hex)}`), '实时颜色 ' + hex) }
      catch (cause) {
        const state = await page.evaluate('({text:document.body.innerText,scale:devicePixelRatio,width:innerWidth,height:innerHeight,request:new URLSearchParams(location.search).get("request")})')
        state.native = await page.invoke('preview_screen_color', { id: state.request })
        throw new Error(JSON.stringify({ monitor, state }), { cause })
      }
      assert.equal(await page.evaluate("document.querySelector('.color-values span').textContent"), rgb)
      const pixels = await page.evaluate(`(() => {
        const canvas=document.querySelector('.color-grid canvas'), box=document.querySelector('.color-preview');
        return {width:canvas.width,height:canvas.height,center:Array.from(canvas.getContext('2d').getImageData(4,4,1,1).data).slice(0,3),panelWidth:box.offsetWidth,panelHeight:box.offsetHeight};
      })()`)
      assert.equal(pixels.width, 9); assert.equal(pixels.height, 9)
      assert.equal('#'+pixels.center.map(value=>value.toString(16).padStart(2,'0')).join('').toUpperCase(), hex)
      assert.equal(pixels.panelWidth, 142); assert.ok(pixels.panelHeight <= 182)
    }
    move(monitor.width / 4, monitor.height / 2)
    await expected('#2864C8', 'rgb(40, 100, 200)')
    await trackMagnifier(page, overlay, monitor, 0)
    await trackMagnifier(page, overlay, monitor, 180)
    const other = report.monitors.find(value => value.name !== monitor.name)
    move(other.x - monitor.x + other.width / 4, other.y - monitor.y + other.height / 2)
    await until(async () => {
      const visibility = await Promise.all(connected.map(value => value.evaluate("getComputedStyle(document.querySelector('.color-preview')).visibility === 'visible'")))
      return visibility.filter(Boolean).length === 1 && !(await page.evaluate("getComputedStyle(document.querySelector('.color-preview')).visibility === 'visible'"))
    }, '跨屏后只有光标所在屏显示放大镜')
    move(monitor.width / 4, monitor.height / 2)
    await expected('#2864C8', 'rgb(40, 100, 200)')
    await until(() => page.evaluate("getComputedStyle(document.querySelector('.color-preview')).visibility === 'visible'"), '返回原屏后放大镜恢复')
    check(`${monitor.name}：142px 紧凑放大镜、9×9 画布像素及跨屏隐藏恢复`)
    assertBackdrop(capture('color-' + monitor.name.replace(/\W/g, '')), false)
    assert.equal(await page.evaluate("getComputedStyle(document.querySelector('.screen-overlay')).backgroundColor"), 'rgba(0, 0, 0, 0)')
    const screenshot = await page.send('Page.captureScreenshot', { format: 'png' })
    await writeFile(join(root, 'color-preview-' + report.colors.length + '.png'), Buffer.from(screenshot.data, 'base64'))
    // The pointer stays still while the desktop changes: this must be a live read.
    await writeFile(join(backdropDirectory, 'alternate'), '')
    await expected('#14B464', 'rgb(20, 180, 100)')
    const previewBounds = await page.evaluate('(()=>{const r=document.querySelector(".color-preview").getBoundingClientRect();return {x:r.x,y:r.y}})()')
    move((previewBounds.x + 30) * monitor.scale, (previewBounds.y + 30) * monitor.scale)
    await expected('#14B464', 'rgb(20, 180, 100)')
    // Read right beneath the fixed hint, which is excluded from capture as well.
    move(monitor.width / 2 - 30, 35 * monitor.scale)
    await expected('#14B464', 'rgb(20, 180, 100)')
    for (const [x, y, hex, rgb] of [
      [0, 0, '#14B464', 'rgb(20, 180, 100)'],
      [monitor.width - 1, monitor.height - 1, '#783CA0', 'rgb(120, 60, 160)'],
    ]) {
      move(x, y)
      await expected(hex, rgb)
      assert.ok(await page.evaluate('(()=>{const r=document.querySelector(".color-preview").getBoundingClientRect();return r.left>=0&&r.top>=0&&r.right<=innerWidth&&r.bottom<=innerHeight})()'), '放大镜不能越出屏幕')
    }
    // Real native left click, including fractional DPI and the monitor's last pixel.
    input(overlay.Handle, 'click', ['-X', String((monitor.width - 1) / monitor.scale), '-Y', String((monitor.height - 1) / monitor.scale)])
    assert.equal((await colorResult()).kind, 'copied')
    assert.equal((await clipboard('checkClipboard', '#783CA0')).textMatches, true)
    assert.ok(!windows().some(window => window.Title === 'bBar' && window.Visible), '取色成功后搜索面板保持隐藏')
    assert.ok(!await main.evaluate('document.querySelector(".text-tag")?.textContent.includes("#783CA0")'), '颜色不回填搜索内容')
    const notifications = await until(() => {
      const value = JSON.parse(native('notification-history-native.ps1', ['-Identifier', build.identifier]))
      return value.some(item => item.includes('取色成功') && item.includes('颜色 #783CA0 已复制到剪贴板')) && value
    }, 'Windows 通知历史中的取色成功提示')
    report.notifications = notifications
    const identity = JSON.parse(native('notification-history-native.ps1', ['-Identifier', build.identifier, '-Identity']))
    assert.equal(identity.displayName, 'bBar')
    assert.ok(identity.iconUri && identity.exists, '通知身份必须使用持久化的应用图标')
    assert.equal(createHash('sha256').update(await readFile(identity.iconUri)).digest('hex'), createHash('sha256').update(await readFile('src-tauri/icons/128x128.png')).digest('hex'))
    if (!report.notificationIdentity) check('通知身份的图标与 bBar 应用图标一致')
    report.notificationIdentity = identity
    report.colors.push({ monitor: monitor.name, scale: monitor.scale, copied: '#783CA0' })
    await unlink(join(backdropDirectory, 'alternate'))
    await pause(200)
    check(`${monitor.name}：实时 9×9 预览、HEX/RGB、覆盖层排除、边界坐标、原生点击复制与系统通知，搜索面板保持隐藏`)
  }
  for (const action of ['right-click', 'escape']) {
    const monitor = report.monitors[0]
    const { overlay } = await openColor(monitor)
    if (action === 'right-click') input(overlay.Handle, action, ['-X', '400', '-Y', '400'])
    else input(overlay.Handle, 'keys', ['-Keys', 'ESC'])
    assert.equal((await colorResult()).kind, 'cancelled')
    assert.equal((await clipboard('checkClipboard', '#783CA0')).textMatches, true)
    assert.ok(windows().some(window => window.Title === 'bBar' && window.Visible), '取消后恢复此前可见的搜索面板')
    check(`${action} 取消取色，保留剪贴板并回收所有屏幕覆盖窗口`)
  }
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
} finally {
  for (const page of pages) page.socket.close()
  if (host && host.exitCode === null) { host.kill(); await new Promise(resolve => host.once('exit', resolve)) }
  if (backdrop && backdrop.exitCode === null) {
    await writeFile(join(backdropDirectory, 'stop'), '')
    await new Promise(resolve => backdrop.once('exit', resolve))
  }
  if (receiver && receiver.exitCode === null) await clipboard('close')
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  await writeFile(join(root, 'host.log'), log)
  console.log('报告：' + join(root, 'report.json'))
}
