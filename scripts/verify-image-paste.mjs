import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile, cp } from 'node:fs/promises'
import { spawn, spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { join, resolve } from 'node:path'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

// Reads the current image without replacing the user's clipboard. No long-running tests.
const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug'); assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/image-paste/run-${Date.now()}`)
const data = join(root, 'data'); await mkdir(data, { recursive: true })
const fixture = join(root, 'image-plugin'); await cp('tests/fixtures/window-probe', fixture, { recursive: true })
const manifest = JSON.parse(await readFile(join(fixture, 'bbar.json'), 'utf8'))
manifest.permissions = ['storage:plugin', 'files:binary']
manifest.features[0].matches = [{ type: 'image' }]
await writeFile(join(fixture, 'bbar.json'), JSON.stringify(manifest))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 0, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: true, launchAtLogin: false })); db.close()
const report = { build, dataDir: data, startedAt: new Date().toISOString(), checks: [] }
const child = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = '', main
child.stdout.on('data', chunk => output += chunk); child.stderr.on('data', chunk => output += chunk)
const connections = []
const openConnection = async target => { const connection = await connect(target); connections.push(connection); return connection }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const native = (script, args) => {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve(script), '-ProcessId', String(child.pid), ...args], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr || result.stdout); return result.stdout
}
const windowAction = (action, args = []) => native('scripts/window-test-native.ps1', ['-Action', action, '-FunctionKey', '10', ...args])
const windows = () => [JSON.parse(windowAction('list'))].flat()
const keys = (handle, value) => native('scripts/window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'keys', '-Keys', value])
const check = (name, detail) => { report.checks.push({ name, status: 'passed', detail }); console.log(`PASS ${name}`) }
const screenshot = (handle, name) => native('scripts/window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'screenshot', '-OutputPath', join(root, name)])
const names = () => main.evaluate('Array.from(document.querySelectorAll(".command-activate")).map(button=>button.textContent.trim())')
const setQuery = async value => {
  await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(value)};input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
  await until(() => main.evaluate('document.querySelector(".launcher-content").getAttribute("aria-busy")==="false"'), '筛选完成')
}
try {
  main = await openConnection(await until(async () => (await discover()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')), '主窗口'))
  await until(() => main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'), '主界面')
  windowAction('show-main'); const handle = windows().find(window => window.Title === 'bBar').Handle
  keys(handle, 'CTRL+V')
  await until(() => main.evaluate('!!document.querySelector(".image-input-thumbnail img")'), '真实Ctrl+V图片缩略图')
  await until(async () => (await names()).length === 2, '无插件时两项内置动作')
  assert.deepEqual(await names(), ['保存为图片文件', '悬浮预览'])
  assert.equal(await main.evaluate('document.querySelector(".search-field input").placeholder'), '筛选结果')
  assert.equal(await main.evaluate('document.querySelector(".section-heading h2").textContent'), '匹配结果')
  report.thumbnail = await main.evaluate('(()=>{const image=document.querySelector(".image-input-thumbnail img");return {width:image.naturalWidth,height:image.naturalHeight,displayWidth:image.parentElement.clientWidth,displayHeight:image.parentElement.clientHeight}})()')
  assert.ok(report.thumbnail.width > 0); screenshot(handle, 'bbar-image-paste.png')
  check('原剪贴板真实Ctrl+V成功，无图片插件仍显示缩略图与两项内置动作', report.thumbnail)
  await setQuery('保存'); assert.deepEqual(await names(), ['保存为图片文件'])
  await setQuery('悬浮'); assert.deepEqual(await names(), ['悬浮预览'])
  await setQuery(''); keys(handle, 'BACKSPACE')
  await until(() => main.evaluate('!document.querySelector(".image-input-thumbnail")'), '空筛选Backspace清除图片')
  keys(handle, 'CTRL+V')
  await until(() => main.evaluate('!!document.querySelector(".image-input-thumbnail img")'), 'Ctrl+V 再次粘贴')
  check('文字筛选、空输入Backspace清除、Ctrl+V 重新读取成功')
  await until(async () => (await names()).length === 2, '两项动作恢复')
  await main.evaluate('Array.from(document.querySelectorAll(".command-activate")).find(button=>button.textContent.includes("悬浮预览")).click()')
  const preview = await openConnection(await until(async () => (await discover()).find(target => target.url.includes('window=image')), '悬浮预览'))
  await until(() => preview.evaluate('document.querySelector(".image-preview-content")?.naturalWidth>0'), '原图显示')
  const size = await preview.invoke('get_image_preview'); report.imageSize = size
  assert.equal(await preview.evaluate('document.querySelector(".image-preview-error")?.textContent||""'), '')
  const previewHandle = windows().find(window => window.Title === '图片悬浮预览 · bBar').Handle
  screenshot(previewHandle, 'bbar-floating-preview.png')
  await assert.rejects(preview.invoke('get_snapshot'), /not allowed|不允许|denied/i)
  await assert.rejects(main.invoke('get_image_preview'), /not allowed|不允许|denied/i)
  await assert.rejects(preview.invoke('plugin:window|close', {label:'main'}), /not allowed|不允许|denied/i)
  await assert.rejects(preview.invoke('plugin:menu|popup', {rid:0,kind:'Menu',window:'main'}), /not allowed|不允许|denied/i)
  check('无边框悬浮预览显示原图，主窗隐藏，预览与主管理权限隔离', { size, mainHidden: !windows().find(window => window.Handle === handle).Visible })
  assert.equal(windows().find(window => window.Handle === handle).Visible, false)
  keys(previewHandle, 'SHIFT+F10'); await pause(250); keys(previewHandle, 'DOWN,ENTER')
  await until(async () => (await preview.invoke('get_image_preview')).width === size.height, '原生菜单旋转')
  await until(() => preview.evaluate(`document.querySelector('.image-preview-content').naturalWidth===${size.height}`), '旋转后刷新图像')
  screenshot(previewHandle, 'bbar-preview-rotated.png')
  keys(previewHandle, 'SHIFT+F10'); await pause(200); keys(previewHandle, 'DOWN,DOWN,ENTER')
  await until(async () => (await preview.invoke('get_image_preview')).width === size.width, '反向旋转还原')
  const originalPng = Buffer.from(await preview.evaluate('window.__TAURI_INTERNALS__.invoke("read_image_preview").then(data=>Array.from(new Uint8Array(data)))'))
  report.originalPngSha256 = createHash('sha256').update(originalPng).digest('hex')
  check('真实原生右键菜单向左/向右旋转可用，尺寸与像素方向随之更新')
  windowAction('show-main'); keys(handle, 'BACKSPACE')
  await until(() => main.evaluate('!document.querySelector(".image-input-thumbnail")'), '主窗清空')
  assert.deepEqual(await preview.invoke('get_image_preview'), size)
  keys(handle, 'CTRL+V')
  await until(async () => (await names()).length === 2, '恢复图片动作')
  await main.evaluate('Array.from(document.querySelectorAll(".command-activate")).find(button=>button.textContent.includes("保存为图片文件")).click()')
  const saved = join(root, 'saved-image.png')
  await until(() => {
    const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(child.pid), '-Action', 'select-file', '-DialogTitle', '保存为图片文件', '-FilePath', saved], { windowsHide: true, encoding: 'utf8' })
    if (result.status === 2) return false
    assert.equal(result.status, 0, result.stderr); return true
  }, '真实另存为对话框')
  const savedBytes = await until(async () => { try { return await readFile(saved) } catch (error) { if (error.code === 'ENOENT') return null; throw error } }, '图片保存完成')
  assert.deepEqual(savedBytes, originalPng)
  check('实际系统对话框保存PNG，与预览图像逐字节一致；清空主输入不关闭已打开预览')
  windowAction('show-main'); await main.invoke('set_plugin_enabled', { id: manifest.id, enabled: true })
  await until(async () => (await names()).some(name => name.includes('窗口验收编辑器')), '图片插件匹配')
  await main.evaluate('Array.from(document.querySelectorAll(".command-activate")).find(button=>button.textContent.includes("窗口验收编辑器")).click()')
  const plugin = await until(async () => (await main.invoke('get_sessions')).find(page => page.runtime.state === 'ready'), '图片插件就绪')
  const pluginConnection = await openConnection(await until(async () => (await discover()).find(target => target.url.includes(plugin.session.token.slice(7))), '插件页面'))
  await until(() => pluginConnection.evaluate('windowProbe.initial?.type==="image"'), '图片句柄输入')
  const header = await pluginConnection.evaluate('bbar.files.readBytes(windowProbe.initial.payload.id,{offset:0,length:24}).then(bytes=>Array.from(bytes))')
  assert.deepEqual(Buffer.from(header), originalPng.subarray(0, 24))
  await main.invoke('session_action', { token: plugin.session.token, action: 'close' })
  await preview.invoke('preview_image_action', { action: 'show-main' })
  assert.equal(windows().find(window => window.Handle === handle).Visible, true)
  native('scripts/window-input-native.ps1', ['-WindowHandle', String(previewHandle), '-Action', 'focus']); keys(previewHandle, 'ESC')
  await until(() => !windows().some(window => window.Handle === previewHandle), 'Esc关闭预览')
  check('已安装图片插件收到有效PNG句柄；呼出主窗口及Esc逐窗关闭正常')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) {
    try { report.failureText = await main.evaluate('document.body.innerText') } catch {}
  }
} finally {
  connections.forEach(connection => connection.socket.close())
  if (child.pid && child.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'process.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`报告：${join(root, 'report.json')}`)
}
