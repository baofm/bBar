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
const root = resolve(`artifacts/settings-entry/${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const directories = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const report = { build, checks: [] }, clients = []
let host, main, settings, output = ''
async function client(target) { const value = await connect(target); clients.push(value); return value }
async function selectFromSearch(label) {
  await until(() => main.evaluate('!!document.querySelector(".search-field input")'), '搜索框')
  await main.evaluate(`{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(label)};input.dispatchEvent(new Event('input',{bubbles:true}));}`)
  await until(() => main.evaluate(`document.querySelector('#command-results')?.getAttribute('aria-busy')==='false' && [...document.querySelectorAll('.command-activate')].some(button=>button.textContent.includes(${JSON.stringify(label)}))`), '搜索结果')
  await main.evaluate(`[...document.querySelectorAll('.command-activate')].find(button=>button.textContent.includes(${JSON.stringify(label)})).click()`)
}
const measure = `(() => {
  const sidebar=document.querySelector('.sidebar'), selected=sidebar?.querySelector('[aria-current="page"]'), highlight=selected?.querySelector('.nav-highlight');
  if(!sidebar||!selected||!highlight)return null;
  const style=getComputedStyle(highlight);
  return {page:document.querySelector('.manager-content')?.dataset.page,label:selected.textContent.trim(),offset:highlight.getBoundingClientRect().top-selected.getBoundingClientRect().top,opacity:+style.opacity,visible:[...sidebar.querySelectorAll('.nav-highlight')].filter(el=>+getComputedStyle(el).opacity>0).length,animations:sidebar.getAnimations({subtree:true}).length};
})()`
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', value => output += value); host.stderr.on('data', value => output += value)
  main = await client(await until(async () => (await targets(directories)).find(target => target.url === 'http://tauri.localhost/'), '宿主页面'))
  await selectFromSearch('所有功能')
  settings = await client(await until(async () => (await targets(directories)).find(target => target.url.includes('bbar-plugin.')), '设置页面'))
  await until(() => settings.evaluate('!!document.querySelector(".command-manager")'), '首次进入所有功能')
  const initial = await settings.evaluate(measure)
  assert.equal(initial.page, 'functions'); assert.equal(initial.offset, 0); assert.equal(initial.opacity, 1)
  report.checks.push({ name: '首次从搜索进入所有功能直接选中目标', initial })
  for (const [from, label, page] of [['通用设置', '所有功能', 'functions'], ['所有功能', '插件管理', 'plugins'], ['通用设置', '快捷方式', 'shortcuts']]) {
    await settings.evaluate(`[...document.querySelectorAll('.sidebar nav button')].find(button=>button.textContent.includes(${JSON.stringify(from)})).click()`)
    await pause(250)
    await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
    await until(() => main.evaluate('!!document.querySelector(".launcher-content")'), '返回搜索')
    await settings.evaluate(`window.__entryFrames=[];window.__sampleEntry=true;requestAnimationFrame(function sample(){if(window.__BBAR_CONTEXT__?.visible&&!document.hidden){const value=${measure};if(value)window.__entryFrames.push(value)}if(window.__sampleEntry)requestAnimationFrame(sample)})`)
    await selectFromSearch(label)
    await until(() => settings.evaluate('window.__entryFrames.length>=18'), '进入页面逐帧采样')
    const frames = await settings.evaluate('window.__sampleEntry=false;window.__entryFrames')
    report.checks.push({ name: `${from} 返回搜索后进入 ${label}`, frames })
    assert.ok(frames.every(frame => frame.page === page && frame.offset === 0 && frame.opacity === 1 && frame.visible === 1 && frame.animations === 0), JSON.stringify(frames))
  }
  const local = await settings.evaluate(`(async()=>{const before=document.querySelector('.sidebar');[...before.querySelectorAll('button')].find(button=>button.textContent.includes('应用更新')).click();await new Promise(requestAnimationFrame);await new Promise(requestAnimationFrame);return {same:before===document.querySelector('.sidebar'),animations:before.getAnimations({subtree:true}).length}})()`)
  assert.equal(local.same, true); assert.ok(local.animations > 0)
  report.checks.push({ name: '设置内手动切页保留侧栏动画', local })
  const token = await settings.evaluate('window.__TAURI_INTERNALS__.metadata.currentWebview.label')
  await settings.evaluate('window.__entryHeld=false;const dialog=document.createElement("dialog");dialog.id="entry-hold";document.body.append(dialog);dialog.showModal();window.addEventListener("bbar-management",event=>{if(event.detail.event==="settings-entry")window.__entryHeld=true})')
  const opening = main.invoke('open_settings', { destination: { page: 'functions' } })
  const outcome = opening.then(value => ({ value }), error => ({ error }))
  await until(() => settings.evaluate('window.__entryHeld'), '切页前暂缓更新')
  await main.invoke('session_action', { token, action: 'close' })
  assert.ok((await outcome).error, '关闭设置会话后结束待处理入口请求')
  report.checks.push({ name: '等待切页时关闭会话可取消，不留下待处理入口' })
  const reopened = await main.invoke('open_settings', { destination: { page: 'plugins' } })
  settings = await client(await until(async () => (await targets(directories)).find(target => target.url.includes(reopened.token.slice(7))), '重新创建设置页面'))
  await until(() => settings.evaluate('!!document.querySelector(".plugins-page")'), '直接进入插件列表')
  assert.equal((await settings.evaluate(measure)).page, 'plugins')
  await until(async () => (await main.invoke('get_sessions')).find(page => page.session.token === reopened.token)?.subInputPlaceholder === '搜索已安装的插件…', '首次进入插件列表同步搜索框')
  await main.invoke('detach_session', { token: reopened.token })
  await until(async () => (await main.invoke('get_sessions')).find(page => page.session.token === reopened.token)?.lifecycle === 'detached', '分离设置页面')
  await settings.evaluate(`window.__entryFrames=[];window.__sampleEntry=true;window.addEventListener('bbar-management',function start(event){if(event.detail.event!=='settings-entry')return;window.removeEventListener('bbar-management',start);requestAnimationFrame(function sample(){const value=${measure};if(value)window.__entryFrames.push(value);if(window.__sampleEntry)requestAnimationFrame(sample)})})`)
  await main.invoke('open_settings', { destination: { page: 'functions' } })
  await until(() => settings.evaluate('window.__entryFrames.length>=18'), '独立窗口入口逐帧采样')
  const detached = await settings.evaluate('window.__sampleEntry=false;window.__entryFrames')
  assert.ok(detached.every(frame => frame.page === 'functions' && frame.offset === 0 && frame.opacity === 1 && frame.visible === 1 && frame.animations === 0))
  report.checks.push({ name: '重新创建和独立窗口同样直接选中目标', detached })
  report.passed = true
  console.log(`PASS ${report.checks.length} 组设置入口检查`)
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
} finally {
  for (const value of clients) value.socket.close()
  host?.kill()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`报告：${join(root, 'report.json')}`)
}
