import assert from 'node:assert/strict'
import { mkdir,readFile,writeFile,cp } from 'node:fs/promises'
import { spawn,spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { arch,release } from 'node:os'
import { join,resolve,toNamespacedPath } from 'node:path'
import { connect,targets,until,pause } from './lib/webview-test.mjs'

const build=JSON.parse(await readFile('debug-review/build.json','utf8'))
assert.equal(build.profile,'debug');assert.match(build.identifier,/^dev\.bbar\.review\d+$/)
const executable=resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'),build.sha256)
const root=resolve(`artifacts/mixed-drag/run-${Date.now()}`)
const data=join(root,'data');await mkdir(data,{recursive:true})
const specs=[]
for(const [suffix,title] of [['detached','双独立页拖放验收'],['attached','另一插件附着页拖放验收']]) {
  const directory=join(root,suffix);await cp('tests/fixtures/window-probe',directory,{recursive:true})
  const manifest=JSON.parse(await readFile(join(directory,'bbar.json'),'utf8'))
  Object.assign(manifest,{id:`test.bbar.mixed-${suffix}`,name:title,permissions:['storage:plugin','files:binary'],features:[{code:'edit',title,commands:[`mixed-${suffix}`],matches:[{type:'files'}]}]})
  await writeFile(join(directory,'bbar.json'),JSON.stringify(manifest));specs.push({directory,manifest})
}
const folder=join(root,'explorer-fixture');await mkdir(folder)
for(const name of ['first.txt','second.txt','third.txt','remaining.txt'])await writeFile(join(folder,name),`mixed-drag:${name}`)
const db=new DatabaseSync(join(data,'bbar.db'))
db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');`)
for(const spec of specs)db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(spec.manifest.id,JSON.stringify(spec.manifest),spec.directory,1,'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F10',hideOnBlur:true,launchAtLogin:false}));db.close()
const report={build,dataDir:data,startedAt:new Date().toISOString(),checks:[],drags:[]}
const child=spawn(executable,[],{windowsHide:true,env:{...process.env,BBAR_DATA_DIR:data,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe']})
let output='',main,explorerOpened=false
child.stdout.on('data',chunk=>output+=chunk);child.stderr.on('data',chunk=>output+=chunk)
const connections=[]
const openConnection=async target=>{const connection=await connect(target);connections.push(connection);return connection}
const discover=()=>targets([data,join(process.env.LOCALAPPDATA,build.identifier)])
const check=(name,detail)=>{report.checks.push({name,status:'passed',detail});console.log(`PASS ${name}`)}
const native=action=>{const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action',action,'-FunctionKey','10'],{windowsHide:true,encoding:'utf8'});assert.equal(result.status,0,result.stderr);return result.stdout}
const windows=()=>[JSON.parse(native('list'))].flat()
const explorer=(action,args=[])=>{const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-explorer-drag.ps1'),'-Folder',folder,'-Action',action,...args],{windowsHide:true,encoding:'utf8'});assert.equal(result.status,0,result.stderr||result.stdout);return result.stdout.trim()?JSON.parse(result.stdout):null}
try {
  main=await openConnection(await until(async()=>(await discover()).find(target=>target.type==='page'&&!target.url.includes('bbar-plugin')),'测试主窗'))
  report.environment={platform:process.platform,architecture:arch(),osVersion:release(),webview2:await main.send('Browser.getVersion')}
  await until(()=>main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'),'主界面')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(),toNamespacedPath(data).toLowerCase())
  const open=async spec=>{
    native('show-main');await main.invoke('set_window_hold',{enabled:true})
    await until(()=>main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'),'首页搜索')
    await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(spec.manifest.features[0].commands[0])};input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
    await until(()=>main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).some(button=>button.textContent.includes(${JSON.stringify(spec.manifest.name)})&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`),'搜索结果')
    await pause(100)
    await main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes(${JSON.stringify(spec.manifest.name)})).click()`)
    const page=await until(async()=>(await main.invoke('get_sessions')).find(page=>page.session.id===spec.manifest.id&&page.session.windowLabel==='main'&&page.runtime.state==='ready'),'附着页面')
    const connection=await openConnection(await until(async()=>(await discover()).find(target=>target.url.includes(page.session.token.slice(7))),'插件CDP'))
    await until(()=>connection.evaluate('!!window.windowProbe'),'插件脚本')
    return {token:page.session.token,connection}
  }
  const detach=async page=>{
    const before=windows().map(item=>item.Handle)
    await main.evaluate('document.querySelector("[aria-label=分离为独立窗口]").click()')
    await until(async()=>(await main.invoke('get_session',{token:page.token})).session.windowLabel!=='main','分离完成')
    return until(()=>windows().find(item=>!before.includes(item.Handle)&&item.Title.includes(specs[0].manifest.name)),'独立窗口HWND')
  }
  const first=await open(specs[0]);const firstWindow=await detach(first)
  const second=await open(specs[0]);const secondWindow=await detach(second)
  const attached=await open(specs[1])
  const pages=[first,second,attached]
  const initial=await main.invoke('get_sessions')
  assert.equal(initial.length,3)
  assert.equal(initial.filter(page=>page.session.id===specs[0].manifest.id&&page.session.windowLabel!=='main').length,2)
  assert.equal(initial.find(page=>page.session.windowLabel==='main').session.id,specs[1].manifest.id)
  await attached.connection.evaluate('document.querySelector("#draft").value="another plugin draft";bbar.storage.set("preserve",{other:true})')
  await main.invoke('set_window_hold',{enabled:false})
  explorer('open');explorerOpened=true
  const counts=()=>Promise.all(pages.map(page=>page.connection.evaluate('windowProbe.handles.length')))
  const drag=async(page,handle,fileName)=>{
    const before=await page.connection.evaluate('windowProbe.handles.length')
    const evidence=explorer('drag',['-ProcessId',String(child.pid),'-WindowHandle',String(handle),'-FileName',fileName])
    await until(()=>page.connection.evaluate(`windowProbe.handles.length===${before+1}`),'真实Explorer文件进入目标会话')
    const file=await page.connection.evaluate('windowProbe.handles.at(-1)')
    assert.equal(file.name,fileName)
    assert.equal(await page.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(file.id)}).then(bytes=>new TextDecoder().decode(bytes))`),`mixed-drag:${fileName}`)
    report.drags.push({token:page.token,fileName,file,evidence})
    return file
  }
  const firstFile=await drag(first,firstWindow.Handle,'first.txt')
  assert.deepEqual(await counts(),[1,0,0])
  assert.equal(windows().find(item=>item.Title==='bBar').Visible,false)
  const secondFile=await drag(second,secondWindow.Handle,'second.txt')
  assert.deepEqual(await counts(),[1,1,0])
  for(const [page,file] of [[first,secondFile],[second,firstFile],[attached,firstFile],[attached,secondFile]]) {
    assert.equal(await page.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(file.id)}).then(()=>null,error=>error.code)`),'PERMISSION_DENIED')
  }
  check('同插件双独立窗与另一插件附着页同时存在，真实拖放分别路由且文件句柄跨页/跨插件拒绝',{sessions:initial,counts:await counts()})
  native('show-main')
  await main.invoke('set_window_hold',{enabled:true})
  const mainWindow=windows().find(item=>item.Title==='bBar')
  const attachedFile=await drag(attached,mainWindow.Handle,'third.txt')
  assert.deepEqual(await counts(),[1,1,1])
  assert.equal(await second.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(attachedFile.id)}).then(()=>null,error=>error.code)`),'PERMISSION_DENIED')
  assert.equal(await attached.connection.evaluate('document.querySelector("#draft").value'),'another plugin draft')
  assert.deepEqual(await attached.connection.evaluate('bbar.storage.get("preserve")'),{other:true})
  check('另一插件附着页临时保持后接收自己的真实拖放，两个独立页输入和草稿保持隔离')
  await main.invoke('session_action',{token:first.token,action:'close'})
  await drag(second,secondWindow.Handle,'remaining.txt')
  assert.equal(await second.connection.evaluate('windowProbe.handles.length'),2)
  assert.equal(await attached.connection.evaluate('windowProbe.handles.length'),1)
  await main.invoke('session_action',{token:second.token,action:'close'})
  await main.invoke('session_action',{token:attached.token,action:'close'})
  assert.equal((await main.invoke('get_sessions')).length,0)
  check('关闭第一个独立页后第二页继续接收拖入，另一插件保全，测试会话最终归零')
  report.passed=true
} catch(error) {
  report.passed=false;report.error=error.stack;console.error(error);process.exitCode=1
  if(main)try{report.sessions=await main.invoke('get_sessions');await writeFile(join(root,'failure.txt'),await main.evaluate('document.body.innerText'))}catch(captureError){report.captureError=captureError.message}
} finally {
  if(explorerOpened)try{explorer('close')}catch(error){report.explorerCleanupError=error.message;report.passed=false;process.exitCode=1}
  connections.forEach(connection=>connection.socket.close())
  if(child.pid&&child.exitCode===null)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true})
  report.finishedAt=new Date().toISOString();await writeFile(join(root,'process.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n');console.log(`报告：${join(root,'report.json')}`)
}
