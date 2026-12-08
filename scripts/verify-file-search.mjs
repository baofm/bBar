import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdir, readFile, writeFile, copyFile } from 'node:fs/promises'
import { join, resolve, toNamespacedPath } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { connect, targets, until, pause } from './lib/webview-test.mjs'

assert.ok(process.argv[2], '用法：node scripts/verify-file-search.mjs <独立构建的本地搜索.bbar>')
const packagePath = resolve(process.argv[2])
const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.equal(build.profile, 'debug')
assert.equal(build.version, '0.1.0-alpha.33')
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/local-search/ui-${Date.now()}`), data = join(root, 'data'), fixtures = join(root, 'fixtures')
await mkdir(data, { recursive: true }); await mkdir(fixtures)
const report = { build, packagePath, root, checks: [], startedAt: new Date().toISOString() }
const check = (name, detail) => { report.checks.push({ name, detail }); console.log('PASS ' + name) }
const connections = []
let host, main, page, token, receiver, receiverCommand, output = ''
const discovery = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
const connection = async target => { const value = await connect(target); connections.push(value); return value }
const native = (action, args = []) => spawnSync('powershell.exe', ['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(host.pid),'-Action',action,'-FunctionKey','10',...args], { windowsHide:true, encoding:'utf8' })
const click = id => page.evaluate(`document.getElementById(${JSON.stringify(id)}).click()`)
const settled = () => until(() => page.evaluate('document.getElementById("result-pane").getAttribute("aria-busy")==="false"'), '本地搜索结果稳定')
async function query(value, shell = main) {
  await shell.evaluate(`{const input=document.querySelector('.search-field input');input.focus();input.value=${JSON.stringify(value)};input.dispatchEvent(new Event('input',{bubbles:true}));}`)
  await pause(250)
  await settled()
}
const title = () => page.evaluate('document.querySelector(".result-row.selected")?.title')
async function openFromSearch(word, label) {
  assert.equal(native('show-main').status,0)
  await main.evaluate(`{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(word)};input.dispatchEvent(new Event('input',{bubbles:true}));}`)
  const selector = `Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes(${JSON.stringify(label)})&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`
  await until(()=>main.evaluate(`!!(${selector})`),'搜索插件入口 '+word)
  await main.evaluate(`(${selector}).click()`)
  const session = await until(async()=>(await main.invoke('get_sessions')).find(item=>item.session.id==='dev.bbar.file-search'&&item.runtime.state==='ready'&&item.lifecycle!=='background'),'进入本地搜索')
  await until(()=>main.evaluate('document.querySelector(".search-field input")?.placeholder==="全盘搜索"'),'切换宿主子输入')
  return session.session.token
}
async function key(shell, name, code, modifiers = 0) {
  await shell.evaluate('document.querySelector(".search-field input")?.focus()')
  await shell.send('Input.dispatchKeyEvent', { type:'keyDown', key:name, code:name, windowsVirtualKeyCode:code, modifiers })
  await shell.send('Input.dispatchKeyEvent', { type:'keyUp', key:name, code:name, windowsVirtualKeyCode:code, modifiers })
}
async function attach(value) {
  token = value
  page = await connection(await until(async () => (await discovery()).find(target => target.url.includes(token.slice(7))), '本地搜索页面'))
  await until(() => page.evaluate('!!document.querySelector(".result-row")'), '首屏结果')
  await settled()
}
async function screenshot(name) {
  const result = await page.send('Page.captureScreenshot', { format:'png' })
  await writeFile(join(root,name),Buffer.from(result.data,'base64'))
}
async function context(action) {
  await page.evaluate('document.querySelector(".result-row.selected").dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,clientX:180,clientY:40}))')
  await page.evaluate(`document.querySelector('[data-action="${action}"]').click()`)
}
try {
  for(let i=0;i<62;i++) await writeFile(join(fixtures, `中文 文件-${String(i).padStart(3,'0')}.txt`), `测试文本 ${i}\n<script>不会执行</script>`)
  const imagePath = join(fixtures,'预览图片.png')
  await copyFile('docs/assets/soak-alpha32/resources.png', imagePath)
  const openFolder = join(fixtures,'打开测试目录')
  await mkdir(openFolder)
  const db = new DatabaseSync(join(data,'bbar.db'))
  db.exec("CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
  db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F10',launchAtLogin:false,hideOnBlur:false}));db.close()
  host = spawn(executable, [], { windowsHide:true,env:{...process.env,BBAR_DATA_DIR:data,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe'] })
  host.stdout.on('data', bytes => { output += bytes });host.stderr.on('data', bytes => { output += bytes })
  main = await connection(await until(async () => (await discovery()).find(target => target.type==='page'&&!target.url.includes('bbar-plugin')), '隔离宿主'))
  await until(() => main.evaluate('!!document.querySelector(".search-field input")'), '主搜索输入')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(),toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold',{enabled:true});assert.equal(native('show-main').status,0)
  const choosing = main.invoke('choose_plugin',{kind:'package'});void choosing.catch(()=>{})
  await until(()=>{
    const selected=native('select-file',['-DialogTitle','安装 bBar 插件','-FilePath',packagePath]);if(selected.status===2)return false;assert.equal(selected.status,0,selected.stderr);return true
  },'系统插件包选择器')
  const preview=await choosing
  assert.equal(preview.plugin.id,'dev.bbar.file-search')
  await main.invoke('install_plugin',{token:preview.token,approvedPermissions:preview.plugin.permissions})
  await attach(await openFromSearch('find','find'))
  assert.equal(await main.evaluate('document.querySelector(".search-field input").value'),'')
  assert.equal(await page.evaluate('document.querySelectorAll(".category").length'),10)
  await screenshot('home.png')
  check('真实文件对话框安装、find 入口、三栏首屏和空查询全部文件')
  const scope=`path:"${fixtures}"`
  await query(scope)
  assert.match(await page.evaluate('document.getElementById("summary").textContent'),/65/)
  await click('sort-button');await page.evaluate('document.querySelector("[data-sort=name-asc]").click()');await settled()
  const selectedBefore=await title()
  await key(main,'ArrowDown',40)
  await until(async()=>await title()!==selectedBefore,'主搜索框下键选择文件')
  assert.equal(await main.evaluate('document.activeElement===document.querySelector(".search-field input")'),true)
  await query(scope+' ext:txt')
  assert.match(await title(),/000\.txt$/)
  await until(()=>page.evaluate('!document.getElementById("preview-text").hidden'),'文本预览')
  assert.match(await page.evaluate('document.getElementById("preview-text").textContent'),/<script>不会执行<\/script>/)
  await page.evaluate('document.getElementById("result-scroll").scrollTop=999999')
  await until(()=>page.evaluate('document.getElementById("summary").title.includes("62")'),'追加第二页')
  assert.ok(await page.evaluate('document.querySelectorAll(".result-row").length<30'))
  await query('path:"'+fixtures+'" 预览图片')
  await until(()=>page.evaluate('!document.getElementById("preview-media").hidden&&document.getElementById("preview-image").naturalWidth>0'),'真实图片预览')
  await screenshot('image.png')
  await click('preview-toggle')
  assert.equal(await page.evaluate('document.getElementById("workspace").classList.contains("no-preview")'),true)
  await click('preview-toggle')
  check('主输入上下选择、新词重置首项、文本安全预览、图片预览、虚拟分页及预览开关')

  const receiverRoot=join(root,'receiver');await mkdir(receiverRoot)
  receiver=spawn('powershell.exe',['-STA','-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/desktop-test-receiver.ps1'),'-Directory',receiverRoot],{windowsHide:true,stdio:'ignore'})
  await until(async()=>{try{return !!await readFile(join(receiverRoot,'ready.json'))}catch(error){if(error.code==='ENOENT')return false;throw error}},'剪贴板备份')
  let n=0
  receiverCommand=async(op,args={})=>{
    const id=String(++n);await writeFile(join(receiverRoot,`command-${id}.json`),JSON.stringify({id,op,...args}))
    return until(async()=>{try{const response=JSON.parse(await readFile(join(receiverRoot,`response-${id}.json`),'utf8'));if(response.error)throw new Error(response.error);return response.value}catch(error){if(error.code==='ENOENT'||error instanceof SyntaxError)return false;throw error}},'剪贴板接收器 '+op)
  }
  assert.equal(native('show-main').status,0)
  await context('copy-path');await pause(150)
  assert.equal((await receiverCommand('checkClipboard',{text:imagePath})).textMatches,true)
  await context('copy-parent');await pause(150)
  assert.equal((await receiverCommand('checkClipboard',{text:fixtures})).textMatches,true)
  await context('copy-file');await pause(150)
  assert.equal((await receiverCommand('checkClipboard')).files,1)
  await page.evaluate('document.querySelector(".result-row.selected").dispatchEvent(new MouseEvent("contextmenu",{bubbles:true,clientX:180,clientY:40}))')
  await screenshot('menu.png')
  await page.send('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',windowsVirtualKeyCode:27})
  await receiverCommand('close');receiver=undefined
  check('右键复制路径、所在目录与 Windows 文件对象，备份并恢复原剪贴板')

  await click('settings-button');await click('add-filter')
  await page.evaluate(`document.getElementById('filter-name').value='测试笔记';document.getElementById('filter-rule').value=${JSON.stringify('ext:txt path:"'+fixtures+'" {query}')};document.getElementById('filter-direct').checked=true;document.getElementById('filter-form').requestSubmit()`)
  await until(()=>page.evaluate('bbar.features.list().then(result=>result.features.find(item=>item.title==="测试笔记"))'),'动态分类指令')
  await page.evaluate('document.querySelector("#settings-list [data-category=pdf] input").click()')
  await page.evaluate('document.querySelector("#settings-list [data-category=word] [data-setting-action=up]").click()')
  await screenshot('settings.png')
  await click('close-settings')
  assert.equal(await page.evaluate('!!document.querySelector("#categories [data-category=pdf]")'),false)
  await page.evaluate('bbar.back()')
  await until(async()=>(await main.invoke('get_session',{token})).lifecycle==='background','返回后台')
  const original=token
  const direct=await openFromSearch('测试笔记','测试笔记')
  assert.equal(direct,original)
  await settled()
  await query('')
  assert.match(await page.evaluate('document.getElementById("summary").textContent'),/62/)
  assert.equal(await page.evaluate('document.querySelector(".category.active").textContent'),'测试笔记')
  await main.invoke('session_action',{token,action:'close'})
  await attach(await openFromSearch('find','find'))
  assert.equal(await page.evaluate('!!document.querySelector("#categories [data-category=pdf]")'),false)
  assert.equal(await page.evaluate('document.querySelectorAll(".category")[2].textContent'),'WORD')
  check('自定义过滤、分类显隐与顺序持久化、动态指令直达、后台单实例恢复和关闭后重开')

  await query(scope+' 000.txt')
  const recyclePath=await title()
  await context('recycle')
  assert.equal(await page.evaluate('document.getElementById("delete-dialog").open'),true)
  await click('delete-cancel')
  assert.ok((await readFile(recyclePath)).length)
  await context('recycle');await click('delete-confirm')
  await until(async()=>{try{await readFile(recyclePath);return false}catch(error){if(error.code==='ENOENT')return true;throw error}},'确认后回收夹具')
  check('右键删除二次确认、取消保留文件、确认后回收生成的夹具')

  await query(scope+' ext:txt')
  const settings=(await main.invoke('get_snapshot')).settings
  await main.invoke('save_settings',{settings:{...settings,theme:'light'}})
  await until(()=>page.evaluate('document.documentElement.dataset.theme==="light"'),'浅色主题')
  await screenshot('light.png')
  await main.invoke('detach_session',{token})
  await until(()=>page.evaluate('bbar.getWindowType().then(type=>type==="detached")'),'独立窗')
  const shell=await connection(await until(async()=>(await discovery()).find(target=>target.url.includes('window=plugin')),'独立窗壳'))
  await until(()=>shell.evaluate('document.querySelector(".search-field input")?.placeholder==="全盘搜索"'),'独立窗子输入就绪')
  await page.evaluate('document.addEventListener("bbar-sub-input-key",event=>window.__receivedInputKey=event.detail)')
  const selected=await title();await key(shell,'ArrowDown',40)
  await until(async()=>await title()!==selected,'独立输入框方向键')
  await query(scope+' 打开测试目录',shell)
  await key(shell,'Enter',13)
  await until(()=>page.evaluate('document.getElementById("feedback").textContent==="已打开"'),'Enter 打开目录')
  const explorer=spawnSync('powershell.exe',['-NoProfile','-Command','$matches=@((New-Object -ComObject Shell.Application).Windows() | Where-Object { $_.Document.Folder.Self.Path -eq $env:BBAR_OPEN_FIXTURE });if($matches.Count -eq 0){exit 1};$matches|ForEach-Object{$_.Quit()}'],{windowsHide:true,env:{...process.env,BBAR_OPEN_FIXTURE:openFolder},encoding:'utf8'})
  assert.equal(explorer.status,0,explorer.stderr)
  await screenshot('detached.png')
  await assert.rejects(main.invoke('forward_sub_input_key',{token,value:'',event:{key:'ArrowDown',ctrlKey:false,shiftKey:false,altKey:false,metaKey:false}}),/没有可接收按键/)
  check('深浅主题、保持会话的独立窗口、独立输入方向键和 Enter 真正打开测试目录、跨窗口键转发拒绝')
  report.passed=true
} catch(error) {
  report.passed=false;report.error=error.stack
  if(main)report.sessions=await main.invoke('get_sessions').catch(()=>[])
  if(page)report.lastForwardedKey=await page.evaluate('window.__receivedInputKey').catch(()=>null)
  if(page)await screenshot('failure.png').catch(()=>{})
  throw error
} finally {
  if(receiverCommand&&receiver)await receiverCommand('close').catch(()=>{})
  if(main&&token)await main.invoke('session_action',{token,action:'close'}).catch(()=>{})
  for(const connection of connections)connection.socket.close()
  if(host)host.kill()
  await writeFile(join(root,'host.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify({...report,finishedAt:new Date().toISOString()},null,2))
  console.log('Report: '+join(root,'report.json'))
}
