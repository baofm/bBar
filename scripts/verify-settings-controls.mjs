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
const root = resolve(`artifacts/settings-controls/${Date.now()}`), data = join(root, 'data')
await mkdir(data, { recursive: true })
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const directories = [data, join(process.env.LOCALAPPDATA, build.identifier)]
const report = { build, checks: [] }
let host, main, settings, windowHandle, output = ''
function native(script, args = []) {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', script), '-ProcessId', String(host.pid), ...args], { encoding: 'utf8', windowsHide: true })
  assert.equal(result.status, 0, result.stderr)
  return result.stdout
}
async function click(client, expression, scroll = true) {
  await until(() => client.evaluate(`!!(${expression}) && !(${expression}).disabled`), '控件就绪')
  if (scroll) await client.evaluate(`(${expression}).scrollIntoView({block:'nearest'})`)
  await pause(220)
  const point = await client.evaluate(`(() => { const el=${expression},r=el.getBoundingClientRect(),x=r.x+r.width/2,y=r.y+r.height/2;return {x,y,hit:el.contains(document.elementFromPoint(x,y)),visible:y>=0&&y<innerHeight,stack:document.elementsFromPoint(x,y).map(el=>({tag:el.tagName,cls:el.className})),dialogs:document.querySelectorAll('dialog[open]').length,page:document.querySelector('.manager-content')?.dataset.page}; })()`)
  assert.ok(point.hit && point.visible, `点击目标被遮挡：${expression} ${JSON.stringify(point)}`)
  const inset = client === main ? 0 : await main.evaluate('document.querySelector(".plugin-viewport").getBoundingClientRect().top')
  native('window-input-native.ps1', ['-WindowHandle', String(windowHandle), '-Action', 'click', '-X', String(point.x), '-Y', String(point.y + inset), '-PressDuration', '140'])
}
const button = selector => `document.querySelector(${JSON.stringify(selector)})`
const nav = label => click(settings, `[...document.querySelectorAll('.sidebar nav button')].find(button=>button.textContent.includes(${JSON.stringify(label)}))`)
const rpc = (command, args = {}) => settings.invoke('management_request', { command, args })
const check = name => { report.checks.push({ name }); console.log(`PASS ${name}`) }
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', value => output += value); host.stderr.on('data', value => output += value)
  main = await connect(await until(async () => (await targets(directories)).find(target => target.url === 'http://tauri.localhost/'), '宿主页面'))
  await until(() => main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'), '启动完成')
  windowHandle = [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat().find(window => window.Title === 'bBar').Handle
  await click(main, `[...document.querySelectorAll('.command-activate')].find(button=>button.textContent.includes('所有功能'))`, false)
  settings = await connect(await until(async () => (await targets(directories)).find(target => target.url.includes('bbar-plugin.')), '设置页面'))
  await until(() => settings.evaluate('!!document.querySelector(".command-manager")'), '所有功能')
  await settings.evaluate('window.__controlErrors=[];window.addEventListener("error",event=>window.__controlErrors.push(event.message));window.addEventListener("unhandledrejection",event=>window.__controlErrors.push(String(event.reason)))')
  await click(settings, button('[aria-label="配置 所有功能"]'))
  await until(() => settings.evaluate('!!document.querySelector("dialog[open]")'), '编辑弹窗')
  await click(settings, button('dialog textarea'))
  await settings.send('Input.insertText', { text: '设置控件验收' })
  await click(settings, button('dialog .button.primary'))
  await until(async () => (await rpc('get_host_catalog')).some(item => item.command.id === 'builtin:functions' && item.preference.aliases.includes('设置控件验收')), '别名保存')
  check('首页所有功能入口、编辑弹窗、文本输入及别名保存')
  await nav('通用设置')
  await click(settings, button('.theme-choice:nth-child(2)'))
  await until(async () => (await main.invoke('get_snapshot')).settings.theme === 'light', '主题保存')
  await click(settings, button('[aria-label="显示最近使用"]'))
  await until(async () => (await main.invoke('get_snapshot')).settings.showRecent === false, '开关保存')
  await click(settings, button('#search-mode'))
  await click(settings, button('#search-mode-options [data-value="list"]'))
  await until(async () => (await main.invoke('get_snapshot')).settings.searchMode === 'list', '下拉选项保存')
  check('通用设置主题、开关、下拉选择均可保存')
  await nav('本地应用')
  await click(settings, button('[aria-label="启用本地启动"]'))
  await until(async () => (await main.invoke('get_snapshot')).settings.localLaunchEnabled === false, '本地启动开关保存')
  check('本地应用设置可修改')
  await nav('超级面板')
  await click(settings, button('[aria-label="启用超级面板"]'))
  await until(async () => (await main.invoke('get_snapshot')).settings.superPanel.masterEnabled === true, '超级面板开关保存')
  check('超级面板设置可修改')
  await nav('应用更新')
  await click(settings, button('[aria-label="接收预发布版本"]'))
  await until(async () => (await rpc('get_app_update_state')).includePrerelease === true, '更新选项保存')
  check('应用更新选项可修改')
  await nav('扩展服务')
  await click(settings, `[...document.querySelectorAll('.service-tabs button')].find(button=>button.textContent==='AI 服务')`)
  await click(settings, button('.extension-services .button.primary'))
  await until(() => settings.evaluate('!!document.querySelector("dialog[open]")'), '服务配置弹窗')
  await click(settings, button('dialog .modal-heading button'))
  check('扩展服务栏目和配置弹窗可操作')
  await nav('我的插件')
  await click(settings, button('.plugin-filter-tabs button:nth-child(3)'))
  await until(() => settings.evaluate('document.querySelector(".plugin-filter-tabs button:nth-child(3)").classList.contains("active")'), '插件筛选')
  check('我的插件筛选可操作')
  await nav('快捷方式')
  await click(settings, button('.command-manager .page-heading button'))
  await until(() => settings.evaluate('!!document.querySelector("dialog[open]")'), '添加快捷方式')
  await click(settings, button('dialog .modal-heading button'))
  check('快捷方式添加弹窗可操作')
  await nav('数据与备份')
  await click(settings, button('.data-page .filter-tabs button:nth-child(3)'))
  await until(() => settings.evaluate('document.querySelector(".data-page .filter-tabs button:nth-child(3)").classList.contains("active")'), '数据筛选')
  check('数据与备份筛选可操作')
  await nav('运行中的页面')
  await settings.evaluate('window.__refreshClicked=false;document.querySelector("[aria-label=刷新运行状态]").addEventListener("click",()=>window.__refreshClicked=true,{once:true})')
  await click(settings, button('[aria-label="刷新运行状态"]'))
  await until(() => settings.evaluate('window.__refreshClicked'), '运行状态刷新')
  check('运行中的页面刷新按钮收到原生点击')
  await click(main, button('[aria-label="返回搜索"]'))
  await click(main, button('.brand-button'))
  await until(() => settings.evaluate('document.querySelector(".manager-content")?.dataset.page==="settings"'), '重新进入设置')
  await click(settings, button('.theme-choice:first-child'))
  await until(async () => (await main.invoke('get_snapshot')).settings.theme === 'dark', '重新进入后的设置保存')
  assert.deepEqual(await settings.evaluate('window.__controlErrors'), [])
  check('返回搜索重新进入后仍可操作，未产生前端异常')
  for (let iteration = 0; iteration < 8; iteration++) {
    await nav('所有功能')
    await click(settings, button('[aria-label="配置 所有功能"]'))
    await until(() => settings.evaluate('!!document.querySelector("dialog[open]")'), '再次编辑')
    await click(settings, button('dialog .modal-heading button'))
    await nav('通用设置')
    await click(settings, button(`.theme-choice:nth-child(${iteration % 2 ? 1 : 2})`))
    await until(async () => (await main.invoke('get_snapshot')).settings.theme === (iteration % 2 ? 'dark' : 'light'), '连续切页后保存')
  }
  check('8 轮连续切页、关闭弹窗和主题保存均保持可点击')
  report.passed = true
} catch (error) {
  if (settings) { const shot = await settings.send('Page.captureScreenshot', { format: 'png' }); await writeFile(join(root, 'failure.png'), Buffer.from(shot.data, 'base64')) }
  report.passed = false; report.error = error.stack; process.exitCode = 1; console.error(error)
} finally {
  settings?.socket.close(); main?.socket.close(); host?.kill()
  await writeFile(join(root, 'host.log'), output)
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  console.log(`报告：${join(root, 'report.json')}`)
}
