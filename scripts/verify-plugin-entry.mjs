import assert from 'node:assert/strict'
import { mkdir, readFile, writeFile, cp } from 'node:fs/promises'
import { spawn, spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { join, resolve, toNamespacedPath } from 'node:path'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const root = resolve(`artifacts/plugin-entry/run-${Date.now()}`)
const data = join(root, 'data')
const plugin = join(root, 'ui-probe')
await mkdir(data, { recursive: true })
await cp('tests/fixtures/ui-probe', plugin, { recursive: true })
const manifest = JSON.parse(await readFile(join(plugin, 'bbar.json'), 'utf8'))
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), plugin, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false }))
db.close()
const report = { build, startedAt: new Date().toISOString(), checks: [] }
const executable = resolve('debug-review/bbar-test.exe')
const env = { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }
const host = spawn(executable, [], { windowsHide: true, env, stdio: ['ignore', 'pipe', 'pipe'] })
let output = '', main, page
host.stdout.on('data', chunk => output += chunk)
host.stderr.on('data', chunk => output += chunk)
const connections = []
const connection = async target => { const value = await connect(target); connections.push(value); return value }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const check = (name, detail) => { report.checks.push({ name, status: 'passed', detail }); console.log('PASS ' + name) }
const showMain = () => {
  const result = spawnSync(executable, [], { windowsHide: true, env, encoding: 'utf8', timeout: 10000 })
  assert.equal(result.status, 0, result.error?.message || result.stderr)
}
async function search() {
  await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'), '返回首页')
  await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value='界面验收';input.dispatchEvent(new Event('input',{bubbles:true}))})()`)
  await until(() => main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).some(button=>button.textContent.includes('界面验收')&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`), '搜索测试页面')
  await pause(120)
}
async function entry(name, reused) {
  await search()
  const initialHeight = await main.evaluate('innerHeight')
  await main.evaluate(`window.__entryFrames=[];window.__entryStopped=false;window.__entryStart=performance.now();
    (function frame(){if(window.__entryStopped)return;const plugin=!!document.querySelector('.plugin-viewport');
      const current={height:innerHeight,plugin,input:plugin&&!!document.querySelector('.search-field input'),loading:!!document.querySelector('.plugin-runtime-panel')};
      const previous=window.__entryFrames.at(-1);
      if(!previous||Object.keys(current).some(key=>current[key]!==previous[key]))window.__entryFrames.push({...current,ms:performance.now()-window.__entryStart});
      requestAnimationFrame(frame)})();
    Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes('界面验收')).click()`)
  const session = await until(async () => (await main.invoke('get_sessions')).find(item => item.session.id === manifest.id && item.lifecycle === 'foreground' && item.runtime.state === 'ready'), '测试页面就绪')
  if (!page || !reused) page = await connection(await until(async () => (await discover()).find(target => target.url.includes(session.session.token.slice(7))), '测试页面'))
  await until(() => main.evaluate('!!document.querySelector(".plugin-viewport")&&!document.querySelector(".plugin-runtime-panel")'), '宿主切换完成')
  await until(() => page.evaluate('document.activeElement.id==="input"'), '编辑区焦点')
  await pause(250)
  const frames = await main.evaluate('window.__entryStopped=true;window.__entryFrames')
  const heights = frames.map(frame => frame.height).filter((height, index, all) => index === 0 || height !== all[index - 1])
  const final = await main.evaluate('innerHeight')
  assert.equal(final, 640)
  assert.deepEqual(heights, [initialHeight, 640], '应从首页高度直接切到最终高度')
  assert.equal(frames.some(frame => frame.input), false, '测试页面顶栏不可短暂出现子输入')
  if (reused) assert.equal(frames.some(frame => frame.loading), false, '后台实例再次进入不可重现加载面板')
  assert.equal(await page.evaluate('innerHeight'), 576)
  check(name, { token: session.session.token, initialHeight, frames })
  return session.session.token
}
async function back() {
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")&&innerHeight<600'), '首页尺寸恢复')
}
try {
  main = await connection(await until(async () => (await discover()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')), '隔离宿主'))
  await until(() => main.evaluate('!!document.querySelector(".search-field input")'), '主搜索')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  showMain()
  await main.invoke('set_window_hold', { enabled: true })
  const token = await entry('首次进入：一次高度变化、顶栏稳定、焦点进入编辑区', false)
  await page.evaluate('document.getElementById("example").click()')
  const draft = await page.evaluate('document.getElementById("input").value')
  assert.equal(draft, 'ui-probe draft / 中文草稿')
  await back()
  assert.equal(await entry('后台再次进入：恢复原尺寸、没有加载状态闪回', true), token)
  assert.equal(await page.evaluate('document.getElementById("input").value'), draft)
  await back()
  const homeHeight = await main.evaluate('innerHeight')
  await page.evaluate('bbar.setHeight(700)')
  await pause(150)
  assert.equal(await main.evaluate('innerHeight'), homeHeight, '后台插件不可改动搜索窗口')
  await main.invoke('session_action', { token, action: 'focus' })
  await until(() => main.evaluate('innerHeight===700&&!!document.querySelector(".plugin-viewport")'), '定位后台实例恢复新尺寸')
  check('后台高度设置不干扰首页，定位时应用保存的高度')
  await page.evaluate('bbar.setHeight(640)')
  await until(() => main.evaluate('innerHeight===640'), '前台动态调整')
  await back()
  await main.invoke('session_action', { token, action: 'close' })
  page = undefined
  const next = await entry('结束后重新创建：无默认高度闪回', false)
  assert.notEqual(next, token)
  await main.evaluate('document.querySelector("[aria-label=分离为独立窗口]").click()')
  await until(async () => (await main.invoke('get_session', { token: next })).session.windowLabel !== 'main', '分离页面')
  await until(() => main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")&&innerHeight<600'), '分离后首页恢复')
  const launcherHeight = await main.evaluate('innerHeight')
  await page.evaluate('bbar.setHeight(680)')
  await until(() => page.evaluate('innerHeight===616'), '独立窗口高度')
  assert.equal(await main.evaluate('innerHeight'), launcherHeight)
  check('分离窗口仍可独立调整高度，不影响主搜索')
  await main.invoke('session_action', { token: next, action: 'close' })
  showMain()
  await until(() => main.evaluate('!!document.querySelector(".brand-button")'), '设置入口')
  await main.evaluate('document.querySelector(".brand-button").click()')
  await until(() => main.evaluate('!!document.querySelector(".sidebar")&&innerHeight===600'), '设置页尺寸')
  check('管理页面仍使用 600 高度')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) {
    try { report.frames = await main.evaluate('window.__entryFrames'); report.sessions = await main.invoke('get_sessions') }
    catch (captureError) { report.captureError = captureError.message }
  }
} finally {
  connections.forEach(item => item.socket.close())
  if (host.pid && host.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'process.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  console.log(`报告：${join(root, 'report.json')}`)
}
