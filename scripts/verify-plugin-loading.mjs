import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { DatabaseSync } from 'node:sqlite'
import { resolve, join } from 'node:path'
import { connect, connectSettings, targets, until, pause } from './lib/webview-test.mjs'

const buildDir = resolve(process.env.BBAR_TEST_BUILD_DIR || 'debug-review')
const build = JSON.parse(await readFile(join(buildDir, 'build.json'), 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = join(buildDir, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/plugin-loading/run-${Date.now()}`)
const data = join(root, 'data'), fixture = join(root, 'plugin')
await mkdir(data, { recursive: true }); await mkdir(fixture)
const manifest = {
  schemaVersion: 2, id: 'test.plugin-loading', name: '插件加载验收', version: '1.0.0',
  engines: { bbar: '>=0.1.0-alpha.49, <1.0.0', api: '2' }, main: 'index.html', icon: 'icon.svg',
  permissions: ['windows:create'],
  features: [{ code: 'open', title: '插件加载验收', instructions: [
    { id: 'open', label: '加载演示', trigger: { type: 'command' } },
    { id: 'alternate', label: '备用入口', trigger: { type: 'command' } },
  ] }],
}
const gatedScript = `
window.opening = { initialHeight: innerHeight };
bbar.onReady(async () => {
  await bbar.setHeight(480);
  opening.preparedHeight = innerHeight;
  await new Promise(resolve => { window.finishOpening = resolve });
  document.querySelector('h1').textContent = '插件内容已就绪';
});
bbar.onEnter(() => { opening.enteredHeight = innerHeight });
`
await writeFile(join(fixture, 'bbar.json'), JSON.stringify(manifest))
await writeFile(join(fixture, 'icon.svg'), '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="16" fill="#398cd6"/><path d="M16 18h32v8H28v8h16v8H28v10H16z" fill="white"/></svg>')
await writeFile(join(fixture, 'index.html'), '<!doctype html><html><head><meta charset="utf-8"><style>body{margin:0;padding:28px;background:#262626;color:#eee;font:16px sans-serif}</style></head><body><h1>正在初始化测试内容</h1><script src="app.js"></script></body></html>')
await writeFile(join(fixture, 'app.js'), gatedScript)
await writeFile(join(fixture, 'child.html'), '<!doctype html><body><script src="child.js"></script></body>')
await writeFile(join(fixture, 'child.js'), `
window.shows = 0;
bbar.onReady(() => new Promise(resolve => { window.finishOpening = resolve }));
bbar.onShow(() => { window.shows++ });
`)
const legacyFixture = join(root, 'legacy-plugin')
await mkdir(legacyFixture)
const legacyManifest = {
  schemaVersion: 1, id: 'test.legacy-plugin-title', name: '旧版插件', version: '1.0.0',
  engines: { bbar: '>=0.1.0-alpha.24, <1.0.0', api: '1' }, main: 'index.html',
  features: [
    { code: 'edit', title: '旧版功能标题', commands: ['legacy-title'], matches: [] },
    { code: 'same', title: '旧版插件', commands: ['legacy-same-title'], matches: [] },
  ],
}
await writeFile(join(legacyFixture, 'bbar.json'), JSON.stringify(legacyManifest))
await writeFile(join(legacyFixture, 'index.html'), '<!doctype html><meta charset="utf-8"><h1>旧协议插件</h1><script>bbar.onReady(()=>bbar.setHeight(480))</script>')
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'package')
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(legacyManifest.id, JSON.stringify(legacyManifest), legacyFixture, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, superPanel: { masterEnabled: false } }))
db.close()
const host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore', 'pipe', 'pipe'] })
let output = '', main, observer, brandSource
host.stdout.on('data', b => output += b); host.stderr.on('data', b => output += b)
const connections = [], report = { build, startedAt: new Date().toISOString(), checks: [] }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const c = await connect(target); connections.push(c); return c }
const session = token => main.invoke('get_session', { token })
const check = (name, detail) => { report.checks.push({ name, detail }); console.log(`PASS ${name}`) }
const capture = name => {
  const result = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/observe-plugin-focus.ps1'), '-ProcessId', String(host.pid), '-Action', 'screenshot', '-OutputPath', join(root, name + '.png')], { windowsHide: true, encoding: 'utf8' })
  assert.equal(result.status, 0, result.stderr)
}
async function open(label = '加载演示', pluginId = manifest.id) {
  await until(() => main.evaluate('!!document.querySelector(".launcher-body") && !document.querySelector(".brand-button").disabled'), '搜索页')
  await main.evaluate(`(()=>{const i=document.querySelector('.search-field input');i.value=${JSON.stringify(label)};i.dispatchEvent(new Event('input',{bubbles:true}))})()`)
  await until(() => main.evaluate(`(()=>{const button=Array.from(document.querySelectorAll('.command-activate')).find(b=>b.textContent.includes(${JSON.stringify(label)})&&!b.disabled&&b.getAttribute('aria-disabled')!=='true');if(!button)return false;button.click();return true})()`), '插件命令可点击')
  const state = await until(async () => (await main.invoke('get_sessions')).find(p => p.session.id === pluginId && p.lifecycle !== 'background'), '插件会话')
  await until(() => main.evaluate('!!document.querySelector(".plugin-status-icon")'), '插件顶部栏')
  await until(() => main.evaluate(`document.querySelector('.plugin-capsule-feature')?.textContent === ${JSON.stringify(label)}`), '胶囊显示本次打开的指令或旧版功能标题')
  return state.session.token
}
async function loading(token, animation = 'orbit') {
  const page = await connection(await until(async () => (await discover()).find(t => t.url.includes(token.slice(7))), '插件页面'))
  await until(() => page.evaluate('typeof finishOpening === "function"'), '受控初始化')
  await until(() => main.evaluate('innerHeight === 64 && !!document.querySelector(".plugin-status-icon.is-loading")'), '仅顶部栏加载状态')
  assert.equal((await session(token)).runtime.state, 'loading')
  assert.equal(await main.evaluate('!!document.querySelector(".plugin-runtime-panel")'), false)
  await until(() => main.evaluate(`document.querySelector('.plugin-status-icon')?.dataset.animation === ${JSON.stringify(animation)}`), '加载效果同步')
  const icon = await main.evaluate(`(() => {
    const el = document.querySelector('.plugin-status-icon')
    const motion = el.querySelector('.plugin-loading-motion')
    const brand = el.querySelector('.brand-mark')
    return {
      source: brand.querySelector('img').src, hasPlugin: !!el.querySelector('.command-icon'),
      animation: getComputedStyle(motion).animationName, time: motion.getAnimations()[0].currentTime,
      width: brand.offsetWidth, height: brand.offsetHeight, iconTransform: getComputedStyle(brand).transform,
    }
  })()`)
  assert.equal(icon.source, brandSource, '等待时保留首页的 bBar 图标')
  assert.equal(icon.hasPlugin, false, '插件未就绪时右侧不显示插件图标')
  assert.ok(icon.animation.startsWith(`plugin-${animation}`)); assert.equal(icon.width, 44); assert.equal(icon.height, 44); assert.equal(icon.iconTransform, 'none')
  await pause(120)
  assert.ok(await main.evaluate(`document.querySelector('.plugin-loading-motion').getAnimations()[0].currentTime`) > icon.time)
  const dimensions = await page.evaluate('opening')
  assert.ok(dimensions.initialHeight >= 136, '隐藏页面初始化时仍有完整内容高度')
  assert.equal(dimensions.preparedHeight, 416, 'setHeight 更新隐藏页面但不提前展开宿主')
  return page
}
async function finish(token, page) {
  await page.evaluate('finishOpening()')
  await until(async () => (await session(token)).runtime.state === 'ready', '插件就绪')
  await until(() => main.evaluate('innerHeight === 480 && !!document.querySelector(".plugin-status-icon:not(.is-loading)") && !document.querySelector(".plugin-loading-effect")'), '展开且加载效果淡出')
  await until(() => page.evaluate('opening.enteredHeight === 416'), '插件进入时尺寸正确')
  await until(() => main.evaluate('!document.querySelector(".brand-button").disabled'), '打开操作完成')
  await until(() => main.evaluate('!document.querySelector(".brand-button .brand-mark") && !!document.querySelector(".plugin-status-icon .command-icon img")'), '就绪后切换为插件图标')
  const source = await main.evaluate('document.querySelector(".plugin-status-icon .command-icon img").src')
  assert.ok(source.startsWith('data:image/') && source !== brandSource)
  assert.equal(source, await main.evaluate('document.querySelector(".plugin-capsule .command-icon img").src'), '右侧显示当前插件图标')
}
try {
  main = await connection(await until(async () => (await discover()).find(t => t.type === 'page' && !t.url.includes('window=') && !t.url.includes('bbar-plugin.')), '主窗口'))
  await until(() => main.evaluate('!!document.querySelector(".launcher-body")'), '宿主就绪')
  brandSource = await main.evaluate('document.querySelector(".brand-button .brand-mark img").src')
  await main.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'no-preference' }] })
  assert.equal((await main.invoke('get_snapshot')).settings.pluginLoadingAnimation, 'orbit')
  const shown = spawnSync('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/window-test-native.ps1'), '-ProcessId', String(host.pid), '-Action', 'show-main', '-FunctionKey', '10'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(shown.status, 0, shown.stderr)
  await main.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { autoDetach: false, terminateOnExit: false, runAtStartup: false, allowSearchPush: false } })
  // Start before the icon mounts so an instant first frame cannot pass as a fade-in.
  await main.evaluate(`(() => {
    const trace = window.loadingMotion = { enter: [], leave: [], input: [], icon: [] }
    function sample() {
      const effect = document.querySelector('.plugin-loading-effect')
      if (effect) {
        const loading = effect.parentElement.classList.contains('is-loading')
        const opacity = Number(getComputedStyle(effect).opacity)
        const values = loading ? trace.enter : trace.leave
        if (values.at(-1) !== opacity) values.push(opacity)
        const input = document.querySelector('.plugin-open .search-field')
        if (!loading && input && !input.querySelector('input').disabled) trace.input.push(Number(getComputedStyle(input).opacity))
        const plugin = effect.parentElement.querySelector('.command-icon')
        if (plugin) trace.icon.push({ loading, opacity: Number(getComputedStyle(plugin).opacity) })
      }
      trace.frame = requestAnimationFrame(sample)
    }
    sample()
  })()`)
  const token = await open(), page = await loading(token)
  await main.invoke('session_action', { token, action: 'review' })
  await main.invoke('resize_window', { height: 560 })
  await until(() => main.evaluate('innerHeight === 560'), '审核期间允许展示完整窗口')
  await main.invoke('session_action', { token, action: 'resume' })
  await until(() => main.evaluate('innerHeight === 64'), '结束审核后恢复顶部栏等待')
  capture('loading-dark')
  await main.evaluate(`document.documentElement.dataset.theme='light'`)
  capture('loading-light')
  await main.evaluate(`document.documentElement.dataset.theme='dark'`)
  await finish(token, page)
  const motion = await main.evaluate('cancelAnimationFrame(loadingMotion.frame); loadingMotion')
  const intermediate = value => value > 0 && value < 1
  assert.equal(motion.enter[0], 0, '首次挂载从透明开始')
  assert.ok(motion.enter.some(intermediate) && motion.enter.at(-1) === 1, '等待期间逐渐显示')
  assert.ok(motion.leave.some(intermediate) && motion.leave.every((v, i) => !i || v <= motion.leave[i - 1]), '就绪后平滑淡出')
  assert.ok(motion.input.some(intermediate), '加载效果淡出时输入框已可用且正在淡入')
  assert.ok(!motion.icon.some(frame => frame.loading) && motion.icon.some(frame => intermediate(frame.opacity)), '仅在就绪后淡入插件图标')
  capture('ready')
  check('旧配置默认细环追光，首次加载时顶部栏动效淡入，就绪后与输入框交替淡出淡入', motion)

  await main.invoke('session_action', { token, action: 'back' })
  await until(() => main.evaluate('!!document.querySelector(".launcher-body") && innerHeight > 64'), '返回搜索恢复高度')
  await main.evaluate(`window.loadingTransitions=[];window.loadingObserver=new MutationObserver(()=>{if(document.querySelector('.plugin-status-icon.is-loading'))loadingTransitions.push(Date.now())});loadingObserver.observe(document.body,{subtree:true,attributes:true,childList:true})`)
  assert.equal(await open('备用入口'), token)
  assert.equal(await main.evaluate('innerHeight'), 480)
  assert.deepEqual(await main.evaluate('loadingObserver.disconnect();loadingTransitions'), [])
  check('后台驻留页面再次进入时直接显示，复用原会话且更新本次指令名称')
  await main.invoke('session_action', { token, action: 'close' })

  const backgroundToken = await open(), backgroundPage = await loading(backgroundToken)
  await main.evaluate(`document.querySelector('[aria-label="返回搜索"]').click()`)
  await until(() => main.evaluate('!!document.querySelector(".launcher-body") && innerHeight > 64'), '加载期间可返回')
  const launcherHeight = await main.evaluate('innerHeight')
  await backgroundPage.evaluate('finishOpening()')
  await until(async () => (await session(backgroundToken)).runtime.state === 'ready', '后台完成初始化')
  assert.equal(await main.evaluate('innerHeight'), launcherHeight)
  assert.equal(await main.evaluate('!!document.querySelector(".launcher-body")'), true)
  check('加载期间返回搜索后，后台就绪不会展开或覆盖搜索页')
  await main.invoke('session_action', { token: backgroundToken, action: 'close' })

  await writeFile(join(fixture, 'app.js'), `bbar.onReady(async()=>{await bbar.setHeight(200);throw new Error('loading-test-failure')})`)
  const failedToken = await open()
  await until(() => main.evaluate('innerHeight >= 420 && !!document.querySelector(".plugin-runtime-panel") && !document.querySelector(".plugin-status-icon.is-loading")'), '失败时展开故障页')
  assert.equal((await session(failedToken)).runtime.state, 'failed')
  assert.equal(await main.evaluate('document.querySelector(".plugin-status-icon .brand-mark img")?.src'), brandSource, '初始化失败时保留 bBar 图标')
  capture('failed')
  await writeFile(join(fixture, 'app.js'), gatedScript)
  await main.evaluate(`document.querySelector('.plugin-runtime-actions .primary').click()`)
  const replacement = await until(async () => (await main.invoke('get_sessions')).find(p => p.session.id === manifest.id && p.session.token !== failedToken), '重新加载新会话')
  const replacementPage = await loading(replacement.session.token)
  assert.equal(await main.evaluate('document.querySelector(".toast-message.error")?.textContent ?? ""'), '', '重试期间不应误报旧页面已关闭')
  await finish(replacement.session.token, replacementPage)
  check('初始化失败展开可操作故障页，重新加载后恢复顶部栏等待并成功进入')

  await main.evaluate(`(() => {
    const input = document.querySelector('.search-field input')
    input.value = '保留输入'
    input.dispatchEvent(new Event('input', { bubbles: true }))
    document.querySelector('[aria-label="重载当前插件"]').click()
  })()`)
  const reloaded = await until(async () => (await main.invoke('get_sessions')).find(p => p.session.id === manifest.id && p.session.token !== replacement.session.token), '顶部栏重载新会话')
  const reloadedPage = await loading(reloaded.session.token)
  await finish(reloaded.session.token, reloadedPage)
  assert.equal(await main.evaluate('document.querySelector(".toast-message.error")?.textContent ?? ""'), '', '重载期间不应误报旧页面已关闭')
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'), '保留输入')
  check('输入后立即重载，加载过渡没有错误提示且保留最新输入')
  await main.invoke('session_action', { token: reloaded.session.token, action: 'close' })

  await main.invoke('set_plugin_runtime_settings', { id: legacyManifest.id, settings: { autoDetach: false, terminateOnExit: false, runAtStartup: false, allowSearchPush: false } })
  for (const feature of legacyManifest.features) {
    const legacyToken = await open(feature.title, legacyManifest.id)
    await until(async () => (await session(legacyToken)).runtime.state === 'ready', '旧协议插件就绪')
    await until(() => main.evaluate('!document.querySelector(".brand-button").disabled'), '旧协议打开操作完成')
    assert.equal((await session(legacyToken)).instructionLabel, feature.title)
    capture(feature.code === 'same' ? 'legacy-same-title' : 'legacy-title')
    await main.invoke('session_action', { token: legacyToken, action: 'close' })
  }
  check('旧协议插件无需新增字段即可显示功能标题，与插件同名时也显示')

  for (const [animation, label] of [['orbit', '细环追光'], ['pulse', '柔光呼吸'], ['sweep', '高光掠过'], ['line', '底部流光']]) {
    await main.evaluate('document.querySelector(".brand-button").click()')
    await until(() => main.evaluate('!!document.querySelector(".settings-open")'), '通用设置打开')
    const settings = await connectSettings(main, [data, join(process.env.LOCALAPPDATA, build.identifier)])
    connections.push(settings)
    await until(() => settings.evaluate('!!document.querySelector("#plugin-loading-animation")'), '加载动画设置项')
    await settings.evaluate('document.querySelector("#plugin-loading-animation").scrollIntoView({block:"center"});document.querySelector("#plugin-loading-animation").click()')
    await until(() => settings.evaluate('document.querySelectorAll("#plugin-loading-animation-options [role=option]").length === 4'), '四种动画选项')
    await settings.evaluate(`document.querySelector('#plugin-loading-animation-options [data-value="${animation}"]').click()`)
    await until(async () => (await main.invoke('get_snapshot')).settings.pluginLoadingAnimation === animation, '动画偏好自动保存')
    await until(() => settings.evaluate(`document.querySelector('#plugin-loading-animation').textContent.includes(${JSON.stringify(label)}) && document.querySelector('.loading-animation-control .plugin-status-icon').dataset.animation === ${JSON.stringify(animation)}`), '设置预览立即切换')
    assert.equal(await settings.evaluate('document.body.scrollWidth > innerWidth'), false)
    const preview = await settings.send('Page.captureScreenshot', { format: 'png' })
    await writeFile(join(root, `settings-${animation}.png`), Buffer.from(preview.data, 'base64'))
    if (animation === 'line') {
      await assert.rejects(settings.invoke('patch_settings', { change: { pluginLoadingAnimation: 'invalid' } }), /插件加载动画无效/)
      assert.equal((await main.invoke('get_snapshot')).settings.pluginLoadingAnimation, animation)
      const persisted = new DatabaseSync(join(data, 'bbar.db'), { readOnly: true })
      try { assert.equal(JSON.parse(persisted.prepare('SELECT value FROM settings WHERE id=1').get().value).pluginLoadingAnimation, animation) }
      finally { persisted.close() }
    }
    await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
    const effectToken = await open(), effectPage = await loading(effectToken, animation)
    for (const theme of ['dark', 'light']) {
      await main.evaluate(`document.documentElement.dataset.theme=${JSON.stringify(theme)};document.documentElement.dataset.themeColor='emerald';document.querySelector('.plugin-loading-motion').getAnimations().forEach(a=>{a.pause();a.currentTime=800})`)
      capture(`loading-${animation}-${theme}`)
    }
    await main.evaluate(`document.documentElement.dataset.theme='dark';delete document.documentElement.dataset.themeColor;document.querySelector('.plugin-loading-motion').getAnimations().forEach(a=>a.play())`)
    await main.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] })
    assert.equal(await main.evaluate('getComputedStyle(document.querySelector(".plugin-loading-motion")).animationName'), 'none')
    assert.equal(await main.evaluate('document.querySelector(".plugin-status-icon").getAttribute("aria-busy")'), 'true')
    await main.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'no-preference' }] })
    await finish(effectToken, effectPage)
    await main.invoke('session_action', { token: effectToken, action: 'close' })
    check(`${label}：设置保存、预览、真实加载、淡出和减少动态效果均正常`)
  }

  await main.invoke('set_plugin_runtime_settings', { id: manifest.id, settings: { autoDetach: true, terminateOnExit: false, runAtStartup: false, allowSearchPush: false } })
  const observerReady = join(root, 'observer.ready'), observerStop = join(root, 'observer.stop'), observerLog = join(root, 'detached-windows.json')
  observer = spawn('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/observe-plugin-opening.ps1'), '-ProcessId', String(host.pid), '-ReadyPath', observerReady, '-StopPath', observerStop, '-OutputPath', observerLog], { windowsHide: true, stdio: 'ignore' })
  await until(async () => { try { return await readFile(observerReady, 'utf8') } catch (e) { if (e.code !== 'ENOENT') throw e } }, '窗口观察器')
  const detached = await main.invoke('execute_command', { id: `plugin:${manifest.id}:open:open`, query: '' })
  const detachedToken = detached.plugin.token
  const detachedPage = await connection(await until(async () => (await discover()).find(t => t.url.includes(detachedToken.slice(7))), '自动分离页面'))
  await until(() => detachedPage.evaluate('typeof finishOpening === "function"'), '独立页初始化等待')
  assert.equal((await session(detachedToken)).visible, false)
  await detachedPage.evaluate('finishOpening()')
  await until(async () => { const state = await session(detachedToken); return state.visible && state.runtime.state === 'ready' }, '独立窗口首次呈现')
  const childTitle = '全屏测试 · 子窗口'
  const createChild = async (visible = true) => {
    const child = await detachedPage.evaluate(`bbar.windows.create({page:'child.html', visible:${visible}, options:{title:'${childTitle}',width:720,height:450,decorations:false,fullscreen:true}})`)
    const page = await connection(await until(async () => (await discover()).find(t => t.url.includes(child.id.slice(7))), '全屏子页面'))
    await until(() => page.evaluate('typeof finishOpening === "function"'), '全屏子窗口初始化等待')
    return { page, token: child.id, action: action => detachedPage.evaluate(`bbar.windows.action('${child.id}', '${action}')`) }
  }
  const child = await createChild()
  await child.action('focus')
  await child.action('show')
  assert.equal((await session(child.token)).visible, false, '提前聚焦或显示不能暴露空窗')
  await child.page.evaluate('finishOpening()')
  await until(async () => (await session(child.token)).runtime.state === 'ready', '全屏子页面就绪')
  assert.equal((await session(child.token)).visible, false, '还未绘制内容时保持隐藏')
  const contentAt = await child.page.evaluate('document.body.textContent = "Fullscreen"; Date.now()')
  await until(() => child.page.evaluate('shows === 1 && document.hasFocus()'), '绘制后显示并聚焦全屏子窗口')
  const fullscreen = await child.page.evaluate('bbar.windows.current()')
  assert.ok(fullscreen.visible && fullscreen.focused && fullscreen.fullscreen && fullscreen.ready)
  const firstPaint = await child.page.evaluate('performance.timeOrigin + performance.getEntriesByName("first-contentful-paint")[0].startTime')
  assert.ok(await child.page.evaluate('Math.abs(innerWidth - screen.width) <= 1 && Math.abs(innerHeight - screen.height) <= 1'))
  await pause(60)
  await writeFile(observerStop, '')
  await until(() => observer.exitCode !== null, '窗口观察结束')
  assert.equal(observer.exitCode, 0)
  const frames = JSON.parse((await readFile(observerLog, 'utf8')).replace(/^\uFEFF/, ''))
  const visibleHeights = frames.flatMap(f => f.Windows.filter(w => w.Title.includes(' · ') && w.Title !== childTitle && w.Visible).map(w => w.Height))
  assert.ok(visibleHeights.length)
  assert.deepEqual([...new Set(visibleHeights)], [480])
  check('自动分离仍等待就绪后首次显示，原生窗口首次可见即为插件指定高度', { visibleHeights })
  const visibleFrames = frames.filter(f => f.Windows.some(w => w.Title === childTitle && w.Visible))
  assert.ok(visibleFrames.length && visibleFrames[0].At >= contentAt)
  assert.ok(visibleFrames[0].At >= Math.floor(firstPaint), '首次可见不能早于内容绘制')
  for (const frame of visibleFrames) {
    const { Width, Height } = frame.Windows.find(w => w.Title === childTitle && w.Visible)
    assert.equal(Width, fullscreen.width)
    assert.equal(Height, fullscreen.height)
  }
  await child.page.evaluate(`bbar.windows.update('${child.token}', {fullscreen:false})`)
  // Fractional scaling can round the physical client area and CSS viewport differently.
  await until(() => child.page.evaluate('Math.abs(innerWidth - 720) <= 1 && Math.abs(innerHeight - 450) <= 1'), '退出全屏恢复原始尺寸')
  await child.action('close')
  check('全屏子窗口等到绘制后才显示，提前聚焦不暴露空窗，退出全屏恢复尺寸', {
    fullscreen, paintToVisibleMs: visibleFrames[0].At - Math.floor(firstPaint),
  })

  const hidden = await createChild()
  await hidden.action('focus')
  await hidden.action('hide')
  await hidden.page.evaluate('document.body.textContent = "Hidden"; finishOpening()')
  await until(async () => (await session(hidden.token)).runtime.state === 'ready', '隐藏子页面就绪')
  assert.equal((await session(hidden.token)).visible, false)
  const empty = await createChild(false)
  await empty.page.evaluate('finishOpening()')
  await until(async () => (await session(empty.token)).runtime.state === 'ready', '空白子页面就绪')
  await empty.action('focus')
  assert.equal((await session(empty.token)).visible, false, '就绪后立即聚焦也需要等待首帧')
  await until(async () => (await session(empty.token)).visible, '空页面超时后仍可显示', 3000)
  assert.equal(await hidden.page.evaluate('shows'), 0, '迟到的首帧或超时不能重新显示已隐藏的窗口')
  await hidden.action('close')
  await empty.action('close')
  check('加载期间取消显示生效，空白全屏页面可以在超时后打开')
  report.status = 'passed'
} catch (error) {
  report.status = 'failed'; report.error = error.stack; console.error(error); process.exitCode = 1
  if (main) try { report.ui = await main.evaluate('document.body.innerText'); capture('failure') } catch (e) { report.captureError = e.message }
} finally {
  connections.forEach(c => c.socket.close())
  for (const child of [host, observer]) if (child?.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(child.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
  report.finishedAt = new Date().toISOString()
  await writeFile(join(root, 'report.json'), JSON.stringify(report, null, 2))
  await writeFile(join(root, 'host.log'), output)
  console.log(`报告：${join(root, 'report.json')}`)
}
