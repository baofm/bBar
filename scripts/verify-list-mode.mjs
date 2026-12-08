import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/list-mode/run-${Date.now()}`), data = join(root, 'data'), fixture = join(root, 'fixture')
await mkdir(data, { recursive: true }); await mkdir(fixture, { recursive: true })
const manifest = {
  schemaVersion: 2, id: 'test.bbar.list-mode', name: '列表模式验收', version: '0.1.0',
  description: '连续结果、输入编辑和来源展示验收', author: 'bBar tests',
  engines: { bbar: '>=0.2.0, <1.0.0', api: '2' }, main: 'index.html', permissions: [],
  features: [
    { code: 'main', title: '列表验收', instructions: Array.from({ length: 18 }, (_, index) => ({ id: `item-${index}`, label: `list-result ${String(index + 1).padStart(2, '0')}`, trigger: { type: 'command' } })) },
    { code: 'text', title: '文本动作', instructions: [{ id: 'text', label: '处理列表文本', trigger: { type: 'regex', pattern: '^list-result' } }] },
    { code: 'dynamic', title: '动态动作', search: true, background: true, instructions: [{ id: 'text', label: '查询列表内容', trigger: { type: 'regex', pattern: '^list-result' } }] },
  ],
}
await writeFile(join(fixture, 'bbar.json'), JSON.stringify(manifest))
await writeFile(join(fixture, 'index.html'), '<!doctype html><html><head><meta charset="utf-8"></head><body>列表模式验收<script src="app.js"></script></body></html>')
await writeFile(join(fixture, 'app.js'), `bbar.onSearch(async()=>{await new Promise(resolve=>setTimeout(resolve,600));return [{id:'one',title:'动态第一项',subtitle:'插件返回的说明',open:false},{id:'long',title:'很长的动态标题'.repeat(8),subtitle:'很长的动态说明'.repeat(30),open:false}]});`)
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ searchMode: 'list', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, autoPasteSeconds: 0, superPanel: { masterEnabled: false } }))
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
db.close()
const directories = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const report = { build, checks: [], startedAt: new Date().toISOString() }, clients = []
let host, main, settings, output = ''
const check = (name, detail) => { report.checks.push({ name, detail }); console.log('PASS ' + name) }
const evaluate = expression => main.evaluate(expression)
const selected = () => evaluate('document.querySelector(".command-tile.selected .command-activate")?.dataset.commandIndex')
async function key(key, code, vk, modifiers = 0) {
  for (const type of ['keyDown', 'keyUp']) await main.send('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode: vk, modifiers })
}
async function search(value) {
  await evaluate(`{const input=document.querySelector('.search-field input');input.focus();input.value=${JSON.stringify(value)};input.dispatchEvent(new Event('input',{bubbles:true}));}`)
  await pause(100)
  await until(() => evaluate('document.querySelector("#command-results")?.getAttribute("aria-busy")==="false"'), '搜索完成')
}
async function shot(name) {
  await pause(180)
  const image = await main.send('Page.captureScreenshot', { format: 'png' })
  await writeFile(join(root, name + '.png'), Buffer.from(image.data, 'base64'))
}
async function save(change) {
  const current = await main.invoke('get_snapshot')
  await main.invoke('save_settings', { settings: { ...current.settings, ...change } })
  await pause(200)
}
async function home() {
  await evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  await until(() => evaluate('!!document.querySelector("#command-results")'), '返回搜索')
}
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', value => output += value); host.stderr.on('data', value => output += value)
  main = await connect(await until(async () => (await targets(directories)).find(target => target.url === 'http://tauri.localhost/'), '宿主页面'))
  clients.push(main)
  await until(() => evaluate('document.querySelector(".search-field input")?.disabled===false && innerHeight===64'), '列表空输入收成搜索框')
  assert.equal(await evaluate('document.querySelectorAll(".command-section,.empty-pinned").length'), 0)
  await key('ArrowDown', 'ArrowDown', 40)
  assert.equal(await evaluate('innerHeight'), 64)
  await shot('empty')
  check('空输入没有固定项/最近列表，原生窗口收至 64px，↓ 不展开')

  await evaluate('document.querySelector(".brand-button").click()')
  await until(() => evaluate('!!document.querySelector("[aria-label=返回搜索]")'), '进入设置')
  settings = await connect(await until(async () => (await targets(directories)).find(target => target.url.includes('bbar-plugin.')), '设置页面'))
  clients.push(settings)
  await until(() => settings.evaluate('!!document.querySelector(".sidebar")'), '设置就绪')
  const settingsInvoke = settings.invoke
  settings.invoke = (command, args = {}) => settingsInvoke('management_request', { command, args })
  await settings.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { allowSearchPush: true } })
  await home()
  await search('list-result')
  await key('ArrowDown', 'ArrowDown', 40)
  const beforeDynamic = await selected()
  await until(() => evaluate('document.querySelectorAll(".command-tile").length===22'), '普通、文本和动态结果全部到达')
  assert.equal(await selected(), beforeDynamic, '动态结果到达不重置已有选择')
  const layout = await evaluate(`(()=>{const rows=[...document.querySelectorAll('.command-tile')],body=document.querySelector('.launcher-body');return {height:innerHeight,headings:document.querySelectorAll('.section-heading').length,rows:rows.length,visible:rows.filter(e=>{const r=e.getBoundingClientRect();return r.top>=64&&r.bottom<=innerHeight}).length,rowHeights:rows.map(e=>e.getBoundingClientRect().height),sources:rows.map(e=>e.querySelector('.command-source')?.textContent),overflow:body.scrollWidth>body.clientWidth}})()`)
  assert.equal(layout.height, 544); assert.equal(layout.headings, 0); assert.equal(layout.visible, 10)
  assert.ok(layout.rowHeights.every(height => height === 48)); assert.ok(layout.sources.every(source => source === manifest.name)); assert.equal(layout.overflow, false)
  await shot('continuous')
  check('22 条名称/文本/动态结果连续展示，首屏 10 条、48px 行高及真实来源', layout)

  for (let i = 0; i < 11; i++) await key('ArrowDown', 'ArrowDown', 40)
  assert.equal(await selected(), '12')
  assert.ok(await evaluate('document.querySelector(".launcher-body").scrollTop>0'))
  for (let i = 0; i < 15; i++) await key('ArrowDown', 'ArrowDown', 40)
  assert.equal(await selected(), '21')
  await shot('last-result')
  check('↓ 越过第 8 条并滚动到最后的动态结果，长文字无横向溢出')

  await search('chrome')
  await evaluate('document.querySelector(".search-field input").setSelectionRange(6,6)')
  await key('ArrowLeft', 'ArrowLeft', 37)
  await main.send('Input.insertText', { text: 'x' })
  assert.equal(await evaluate('document.querySelector(".search-field input").value'), 'chromxe')
  await key('ArrowRight', 'ArrowRight', 39)
  assert.equal(await evaluate('document.querySelector(".search-field input").selectionStart'), 7)
  await key('ArrowLeft', 'ArrowLeft', 37, 8)
  assert.deepEqual(await evaluate('(()=>{const i=document.querySelector(".search-field input");return [i.selectionStart,i.selectionEnd]})()'), [6, 7])
  check('←/→ 编辑光标，Shift+← 选择文字')

  await search('1+1')
  await until(() => evaluate('innerHeight===112'), '单条结果收缩')
  assert.equal(await evaluate('document.querySelector(".command-source").textContent'), '计算器')
  await shot('one-result')
  await search('设置')
  await until(() => evaluate('innerHeight===544'), '设置结果高度')
  assert.equal(await evaluate('document.querySelector(".launcher-body").scrollTop'), 0)
  const sources = await evaluate('[...document.querySelectorAll(".command-source")].map(e=>e.textContent)')
  assert.ok(sources.includes('管理中心')); assert.ok(sources.includes('系统设置'))
  await shot('settings-dark')
  check('单结果自适应高度，新查询回顶部，管理/系统/计算器来源准确')

  await evaluate('document.querySelector(".command-activate").dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,clientX:150,clientY:90}))')
  await until(() => evaluate('!!document.querySelector(".command-context-menu")'), '列表右键菜单')
  await key('Escape', 'Escape', 27)
  await until(() => evaluate('!document.querySelector(".command-context-menu")'), '关闭右键菜单')
  await key('Enter', 'Enter', 13)
  await until(() => evaluate('!!document.querySelector(".plugin-viewport")'), '回车进入设置')
  await home()
  await search('')
  await until(() => evaluate('innerHeight===64'), '有最近记录仍收缩')
  assert.ok((await main.invoke('get_snapshot')).recentIds.length > 0)
  check('右键菜单、回车执行、插件返回正常，有最近记录时空输入仍收缩')

  await save({ theme: 'light' })
  await search('设置'); await shot('settings-light')
  await save({ searchMode: 'aggregate' })
  await until(() => evaluate('!document.querySelector(".launcher-list") && !!document.querySelector(".section-toggle")'), '切回聚合布局')
  assert.equal(await evaluate('document.querySelectorAll(".command-source").length'), 0)
  await search(''); assert.ok(await evaluate('document.querySelectorAll(".command-section").length>0'))
  await shot('aggregate-home')
  await save({ searchMode: 'list', theme: 'dark', showRecent: false })
  await until(() => evaluate('innerHeight===64'), '重新切到列表')
  await search('设置'); await shot('settings-final')
  check('深浅主题及聚合/列表切换正常，聚合首页继续显示历史和固定项')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) {
    report.page = await evaluate('({text:document.body.innerText,height:innerHeight,input:document.querySelector(".search-field input")?.value})').catch(() => null)
    await shot('failure').catch(() => {})
  }
} finally {
  for (const client of clients) client.socket.close()
  host?.kill()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`报告：${join(root, 'report.json')}`)
}
