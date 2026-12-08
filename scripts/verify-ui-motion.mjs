import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { connect, connectSettings, targets, until, pause } from './lib/webview-test.mjs'

const baseline = process.argv.includes('--baseline')
const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/ui-motion/${baseline ? 'before' : 'after'}-${Date.now()}`)
const data = join(root, 'data')
await mkdir(data, { recursive: true })
const report = { build, baseline, checks: [], startedAt: new Date().toISOString() }
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
const pluginDirectories = [resolve('tests/fixtures/ui-probe'), ...['encoding-time-tools', 'platform-lab', 'window-lab', 'browser-lab'].map(name => resolve('bbar-plugin-dev/examples', name))]
for (const directory of pluginDirectories) {
  const manifest = JSON.parse(await readFile(join(directory, 'bbar.json'), 'utf8'))
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), directory, 1, 'package')
}
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
let host, main, hostMain, settings, handle, output = ''
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const native = (file, args) => {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts', file), '-ProcessId', String(host.pid), ...args], { encoding: 'utf8', windowsHide: true })
  assert.equal(result.status, 0, result.stderr)
  return result.stdout
}
const click = selector => main.evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`)
const nav = label => main.evaluate(`Array.from(document.querySelectorAll('.sidebar nav button')).find(button=>button.textContent.includes(${JSON.stringify(label)})).click()`)
async function screenshot(name) {
  await pause(230)
  const content = await main.send('Page.captureScreenshot', { format: 'png' })
  await writeFile(join(root, `${name}-webview.png`), Buffer.from(content.data, 'base64'))
  native('window-input-native.ps1', ['-WindowHandle', String(handle), '-Action', 'focus'])
  await pause(100)
  const metadata = JSON.parse(native('window-material-probe.ps1', ['-WindowHandle', String(handle), '-Action', 'capture', '-OutputDirectory', join(root, name)]))
  assert.equal(metadata.backdrop, 3)
  return metadata
}
async function search(value) {
  await main.evaluate(`{const input=document.querySelector('.search-field input');input.focus();input.value=${JSON.stringify(value)};input.dispatchEvent(new Event('input',{bubbles:true}));}`)
  await until(() => main.evaluate('document.querySelector("#command-results")?.getAttribute("aria-busy")==="false"'), '搜索完成')
}
try {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
  host.stdout.on('data', bytes => output += bytes); host.stderr.on('data', bytes => output += bytes)
  const target = await until(async () => (await targets([data, join(process.env.LOCALAPPDATA, build.identifier)])).find(t => t.type === 'page' && !t.url.includes('window=') && !t.url.includes('bbar-plugin.')), '隔离宿主页面')
  main = await connect(target)
  await until(() => main.evaluate('!!document.querySelector(".command-tile")'), '启动器就绪')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold', { enabled: true })
  handle = [JSON.parse(native('window-test-native.ps1', ['-Action', 'list']))].flat().find(window => window.Title === 'bBar').Handle
  await main.evaluate('window.__uiErrors=[];window.addEventListener("error",event=>window.__uiErrors.push(event.message))')
  await screenshot('dark-home')
  await click('.brand-button')
  if (!baseline) {
    hostMain = main
    await until(async () => (await main.invoke('get_sessions')).some(page => page.session.id === 'bbar.settings' && page.runtime.state === 'ready'), '设置插件初始化')
    settings = main = await connectSettings(hostMain, [data, join(process.env.LOCALAPPDATA, build.identifier)])
  }
  await until(() => main.evaluate('!!document.querySelector(".settings-page")'), '通用设置')
  await screenshot('dark-settings')
  const layout = await main.evaluate(`(()=>{const page=document.querySelector('.manager-content'),last=[...document.querySelectorAll('.settings-card')].at(-1);page.scrollTop=page.scrollHeight;const result={scroll:page.scrollWidth,client:page.clientWidth,lastBottom:last.getBoundingClientRect().bottom,viewportBottom:page.getBoundingClientRect().bottom,scrollTop:page.scrollTop};page.scrollTop=0;return result})()`)
  assert.equal(layout.scroll, layout.client)
  assert.ok(layout.lastBottom <= layout.viewportBottom, '设置项可在默认窗口内滚动查看')
  check('深色亚克力与设置布局', layout)

  await nav('我的插件')
  await until(() => main.evaluate('document.querySelectorAll(".plugin-card").length===5'), '插件列表')
  await screenshot('dark-plugins')
  if (!baseline) {
    const frames = await main.evaluate(`(async()=>{const samples=[];document.querySelector('.manager-content').scrollTop=130;document.querySelector('.plugin-card .button').click();for(let i=0;i<16;i++){await new Promise(requestAnimationFrame);const page=document.querySelector('.manager-content'),surface=page.querySelector(':scope > .page-surface');samples.push({scroll:page.scrollTop,width:page.clientWidth,scrollWidth:page.scrollWidth,opacity:+getComputedStyle(surface).opacity,transform:getComputedStyle(surface).transform,count:document.querySelectorAll('.plugin-details-page').length})}return samples})()`)
    assert.ok(frames.every(frame => frame.count === 1 && frame.scroll === 0 && frame.width === frame.scrollWidth && frame.opacity >= .79))
    assert.ok(frames.some(frame => frame.transform !== 'none'), '详情进入有位移动画')
    await screenshot('plugin-details')
    const detailTabs = await main.evaluate(`(async()=>{const heading=document.querySelector('.plugin-detail-heading'),states=[];for(const index of [1,2,0]){document.querySelectorAll('.plugin-detail-tabs button')[index].click();await new Promise(requestAnimationFrame);await new Promise(requestAnimationFrame);const page=document.querySelector('.plugin-details-page > .page-viewport'),transform=new DOMMatrixReadOnly(getComputedStyle(page.firstElementChild).transform);states.push({tab:page.dataset.page,x:transform.m41,y:transform.m42,sameHeading:heading===document.querySelector('.plugin-detail-heading'),animations:page.getAnimations().length+page.firstElementChild.getAnimations().length,headingAnimations:document.querySelector('.manager-content > .page-surface').getAnimations().length});await new Promise(resolve=>setTimeout(resolve,220))}return states})()`)
    assert.deepEqual(detailTabs.map(state => state.tab), ['logs', 'history', 'details'])
    assert.ok(detailTabs.every(state => state.sameHeading && state.animations === 1 && state.headingAnimations === 0))
    assert.deepEqual(detailTabs.map(state => Math.sign(state.x)), [1, 1, -1])
    assert.ok(detailTabs.every(state => state.y === 0))
    check('详情栏目按标签方向过渡，插件标题保持稳定', detailTabs)
    const back = await main.evaluate(`(async()=>{document.querySelector('.plugin-detail-back').click();await new Promise(requestAnimationFrame);await new Promise(requestAnimationFrame);const page=document.querySelector('.manager-content'),matrix=new DOMMatrixReadOnly(getComputedStyle(page.firstElementChild).transform);return {x:matrix.m41,y:matrix.m42,scroll:page.scrollTop}})()`)
    assert.ok(back.x < 0 && back.y === 0 && Math.abs(back.scroll - 130) < 1, `返回列表向左进入，并在首帧恢复滚动位置：${JSON.stringify(back)}`)
    await until(() => main.evaluate('!!document.querySelector(".plugins-page")'), '返回插件列表')
    assert.ok(Math.abs(await main.evaluate('document.querySelector(".manager-content").scrollTop') - 130) < 1)
    check('详情动画逐帧无空白、横向溢出，返回恢复列表位置', frames)

    const continuity = await main.evaluate(`(async()=>{
      const states=[],surface=()=>document.querySelector('.manager-content > .page-surface');
      const frame=()=>{const style=getComputedStyle(surface()),matrix=new DOMMatrixReadOnly(style.transform);return {opacity:+style.opacity,x:matrix.m41,y:matrix.m42}};
      const navigate=label=>[...document.querySelectorAll('.sidebar button')].find(button=>button.textContent.includes(label)).click();
      navigate('通用设置');
      for(const label of ['本地应用','我的插件','超级面板','通用设置']){
        await new Promise(resolve=>setTimeout(resolve,25));
        const before=frame();
        navigate(label);await Promise.resolve();
        const after=frame();
        states.push({label,before,after,animations:surface().getAnimations().length});
      }
      const active=surface().getAnimations()[0];navigate('通用设置');await Promise.resolve();
      return {states,sameAnimation:active===surface().getAnimations()[0]};
    })()`)
    assert.ok(continuity.states.every(({ before, after, animations }) => animations === 1 && after.opacity >= before.opacity - .002 && Math.abs(after.x - before.x) < .05 && Math.abs(after.y - before.y) < .05), '连续切页从当前画面衔接，不重置透明度和位移')
    assert.equal(continuity.sameAnimation, true, '重复点击当前页面不重播动画')
    check('连续切页衔接当前画面，重复导航不重播', continuity)
    await pause(240)
    const settled = await main.evaluate(`(()=>{const page=document.querySelector('.manager-content'),button=document.querySelector('.sidebar [aria-current="page"]'),highlight=button.querySelector('.nav-highlight');return {page:page.dataset.page,opacity:getComputedStyle(page.firstElementChild).opacity,transform:getComputedStyle(page.firstElementChild).transform,scroll:page.scrollTop,indicator:highlight.getBoundingClientRect().top-button.getBoundingClientRect().top,animations:page.getAnimations({subtree:true}).length}})()`)
    assert.equal(settled.page, 'settings'); assert.equal(settled.opacity, '1'); assert.equal(settled.transform, 'none'); assert.equal(settled.scroll, 0); assert.equal(settled.indicator, 0); assert.equal(settled.animations, 0)
    check('快速连续切页最终状态和导航标记正确', settled)

    await nav('扩展服务')
    await pause(230)
    const serviceTabs = await main.evaluate(`(async()=>{const states=[];for(const i of [1,2,3,4,1]){document.querySelectorAll('.service-tabs button')[i].click();await new Promise(requestAnimationFrame);await new Promise(requestAnimationFrame);const page=document.querySelector('.manager-content'),surface=document.querySelector('.extension-services > .page-viewport > .page-surface'),matrix=new DOMMatrixReadOnly(getComputedStyle(surface).transform);await new Promise(resolve=>setTimeout(resolve,220));states.push({heading:page.querySelector('h1')?.textContent,x:matrix.m41,y:matrix.m42,overflow:page.scrollWidth>page.clientWidth,animations:page.getAnimations({subtree:true}).length})}return states})()`)
    assert.deepEqual(serviceTabs.map(state => state.heading), ['媒体处理', 'AI 服务', 'MCP 服务', '目录授权', '媒体处理'])
    assert.deepEqual(serviceTabs.map(state => Math.sign(state.x)), [1, 1, 1, 1, -1])
    assert.ok(serviceTabs.every(state => state.y === 0 && !state.overflow && state.animations === 0))
    check('扩展服务各栏目切换后无溢出和残留动画', serviceTabs)

    await nav('通用设置')
    await main.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] })
    await until(() => main.evaluate('document.querySelector(".manager-content > .page-surface").getAnimations().length === 0'), '减少动态效果取消进行中的页面动画')
    assert.deepEqual(await main.evaluate('(()=>{const style=getComputedStyle(document.querySelector(".manager-content > .page-surface"));return {opacity:style.opacity,transform:style.transform}})()'), { opacity: '1', transform: 'none' })
    await nav('我的插件')
    const reduced = await main.evaluate('document.querySelector(".manager-content").getAnimations({subtree:true}).length')
    assert.equal(reduced, 0)
    await main.send('Emulation.setEmulatedMedia', { features: [] })
    check('减少动态效果即时结束当前动画，并关闭后续页面动画')
  }

  await nav('通用设置')
  await pause(230)
  await (hostMain ?? main).evaluate('window.__uiBrand=document.querySelector(".brand-button");if(!window.__uiBrand)throw new Error("缺少宿主设置入口")')
  await main.evaluate('window.__uiPage=document.querySelector(".settings-page")')
  await click('.theme-choice:nth-child(2)')
  await until(async () => (await main.invoke('get_snapshot')).settings.theme === 'light', '浅色主题自动保存')
  assert.equal(await main.evaluate('window.__uiPage===document.querySelector(".settings-page")'), true)
  assert.equal(await (hostMain ?? main).evaluate('window.__uiBrand===document.querySelector(".brand-button")'), true)
  await screenshot('light-settings')
  check('主题即时保存，页面与右上角图标保持原节点')
  if (!baseline) {
    await main.send('Emulation.setDeviceMetricsOverride', { width: 680, height: 600, deviceScaleFactor: 1, mobile: false })
    const compact = await main.evaluate(`(()=>{const page=document.querySelector('.manager-content');return {scroll:page.scrollWidth,client:page.clientWidth,body:document.body.scrollWidth,width:innerWidth}})()`)
    assert.equal(compact.scroll, compact.client); assert.equal(compact.body, compact.width)
    await main.send('Emulation.clearDeviceMetricsOverride')
    check('680px 窄窗口无横向溢出', compact)
  }
  await nav('我的插件')
  await main.evaluate('document.querySelector(".manager-content").scrollTop=0')
  await screenshot('light-plugins')
  await click('.plugin-card .danger-hover')
  await until(() => main.evaluate('!!document.querySelector("dialog[open]")'), '卸载确认弹窗')
  await screenshot('light-dialog')
  await click('dialog .modal-heading button')
  assert.equal((await main.invoke('get_snapshot')).plugins.length, baseline ? 5 : 6)
  if (hostMain) main = hostMain
  await click('[aria-label="返回搜索"]')
  const widths = []
  for (const value of ['', 's', 'she', 'sh', '']) {
    await search(value)
    const geometry = await main.evaluate(`(()=>{const tile=document.querySelector('.command-tile'),body=document.querySelector('.launcher-body');return {width:tile?.getBoundingClientRect().width,scroll:body.scrollWidth,client:body.clientWidth,transition:tile?getComputedStyle(tile).transitionProperty:'',selected:document.querySelector('.command-tile.selected .command-activate')?.id}})()`)
    assert.equal(geometry.scroll, geometry.client)
    if (geometry.width) {
      assert.equal(geometry.width, widths.find(item=>item.width)?.width ?? geometry.width)
      assert.equal(geometry.selected, 'command-0')
      assert.ok(!geometry.transition.includes('background'), '搜索结果选中背景即时切换')
    }
    widths.push(geometry)
  }
  await screenshot('light-home')
  check('搜索和退格保持条目宽度与首项选中', widths)
  await search('界面验收')
  await until(() => main.evaluate('Array.from(document.querySelectorAll(".command-activate")).some(button=>button.textContent.includes("界面验收"))'), '测试搜索结果')
  await main.evaluate('Array.from(document.querySelectorAll(".command-activate")).find(button=>button.textContent.includes("界面验收")).click()')
  await until(async () => (await main.invoke('get_sessions')).some(page => page.runtime.state === 'ready'), '插件打开')
  await until(() => main.evaluate('!!document.querySelector(".plugin-open")'), '宿主进入插件')
  await screenshot('ui-probe-plugin')
  await click('[aria-label="返回搜索"]')
  await until(() => main.evaluate('!!document.querySelector(".launcher-content")'), '返回启动器')
  assert.deepEqual(await main.evaluate('window.__uiErrors'), [])
  check('测试插件进入、返回与页面脚本无错误')
  report.passed = true
} catch (error) {
  report.passed = false; report.error = error.stack; console.error(error); process.exitCode = 1
} finally {
  main?.socket.close()
  settings?.socket.close()
  if (host && host.exitCode === null) { host.kill(); await new Promise(resolve => host.once('exit', resolve)) }
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  await writeFile(join(root, 'host.log'), output)
  console.log(`报告：${join(root, 'report.json')}`)
}
