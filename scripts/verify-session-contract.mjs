import assert from 'node:assert/strict'
import { mkdir,readFile,writeFile,cp,access } from 'node:fs/promises'
import { spawn,spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { join,resolve,toNamespacedPath } from 'node:path'
import { openPluginManager, connect,targets,until,pause } from './lib/webview-test.mjs'

const buildRoot=resolve('debug-review')
const runningOnly=process.argv.includes('--running-only')
const build=JSON.parse(await readFile(join(buildRoot,'build.json'),'utf8'))
assert.equal(build.profile,'debug')
assert.match(build.identifier,/^dev\.bbar\.review\d+$/)
const executable=join(buildRoot,'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'),build.sha256)
const root=resolve(`artifacts/session-contract/run-${Date.now()}`)
const data=join(root,'data')
await mkdir(data,{recursive:true})
const editor=join(root,'editor')
await cp('tests/fixtures/window-probe',editor,{recursive:true})
const editorManifest=JSON.parse(await readFile(join(editor,'bbar.json'),'utf8'))
editorManifest.id='test.bbar.contract-editor'
editorManifest.permissions=['storage:plugin'];editorManifest.features[0].matches=[]
await writeFile(join(editor,'bbar.json'),JSON.stringify(editorManifest))
const nativeSource=join(root,'native-source')
await cp(resolve(process.env.BBAR_NATIVE_TEMPLATE||'artifacts/verification/run-1794119985100/native/plugin'),nativeSource,{recursive:true})
const nativeManifest=JSON.parse(await readFile(join(nativeSource,'bbar.json'),'utf8'))
Object.assign(nativeManifest,{id:'test.bbar.contract-native',name:'契约原生插件',permissions:['native:run','storage:plugin'],features:[{code:'native',title:'契约原生插件',commands:['contract-native'],matches:[]}]})
await writeFile(join(nativeSource,'bbar.json'),JSON.stringify(nativeManifest))
const otherNativeRoot=join(root,'other-native')
await cp(nativeSource,otherNativeRoot,{recursive:true})
const otherNativeManifest={...nativeManifest,id:'test.bbar.contract-other-native',name:'另一原生插件',features:[{code:'native',title:'另一原生插件',commands:['other-native'],matches:[]}]}
await writeFile(join(otherNativeRoot,'bbar.json'),JSON.stringify(otherNativeManifest))
const stubbornRoot=join(root,'stubborn')
if(runningOnly) {
  await cp(editor,stubbornRoot,{recursive:true})
  await mkdir(join(stubbornRoot,'native'),{recursive:true})
  await cp('src-tauri/target/debug/examples/native-protocol-probe.exe',join(stubbornRoot,'native/helper.exe'))
  await writeFile(join(stubbornRoot,'probe-mode.txt'),'stubborn')
  await writeFile(join(stubbornRoot,'bbar.json'),JSON.stringify({...editorManifest,id:'test.bbar.stubborn',permissions:['native:run'],native:{executable:'native/helper.exe',platform:'windows-x86_64',background:true,protocolVersion:1}}))
}
const db=new DatabaseSync(join(data,'bbar.db'))
db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(editorManifest.id,JSON.stringify(editorManifest),editor,1,'package')
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(otherNativeManifest.id,JSON.stringify(otherNativeManifest),otherNativeRoot,1,'package')
if(runningOnly)db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run('test.bbar.stubborn',await readFile(join(stubbornRoot,'bbar.json'),'utf8'),stubbornRoot,1,'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F10',launchAtLogin:false,hideOnBlur:true}));db.close()
const report={build,dataDir:data,startedAt:new Date().toISOString(),checks:[]}
const environment=spawnSync('powershell.exe',['-NoProfile','-Command',"[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false);$os=Get-CimInstance Win32_OperatingSystem;$edge=(Get-ChildItem -LiteralPath 'C:\\Program Files (x86)\\Microsoft\\EdgeWebView\\Application' -Directory|Where-Object Name -match '^\\d+\\.'|Sort-Object Name -Descending|Select-Object -First 1).Name;@{os=$os.Caption;version=$os.Version;webview2=$edge}|ConvertTo-Json -Compress"],{windowsHide:true,encoding:'utf8'})
assert.equal(environment.status,0,environment.stderr)
report.environment=JSON.parse(environment.stdout.replace(/^\uFEFF/,''))
let output=''
const launch=()=>{
  const process=spawn(executable,[],{windowsHide:true,env:{...globalThis.process.env,BBAR_DATA_DIR:data,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe']})
  process.stdout.on('data',chunk=>output+=chunk);process.stderr.on('data',chunk=>output+=chunk)
  return process
}
let child=launch()
const connections=[]
const openConnection=async target=>{const value=await connect(target);connections.push(value);return value}
const discover=()=>targets([data,join(process.env.LOCALAPPDATA,build.identifier)])
const check=(name,detail)=>{report.checks.push({name,status:'passed',detail});console.log(`PASS ${name}`)}
const nativeWindow=(action,args=[])=>{
  const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action',action,'-FunctionKey','10',...args],{windowsHide:true,encoding:'utf8'})
  if(result.status!==0&&result.status!==2)throw new Error(result.stderr||result.stdout)
  return result
}
const show=()=>{const result=nativeWindow('show-main');assert.equal(result.status,0)}
const selectFile=(title,path)=>until(()=>nativeWindow('select-file',['-DialogTitle',title,'-FilePath',path]).status===0,'文件选择')
const alive=pid=>{try{process.kill(pid,0);return true}catch(error){if(error.code==='ESRCH')return false;throw error}}
const readKv=(id,key)=>{const connection=new DatabaseSync(join(data,'bbar.db'));try{const row=connection.prepare('SELECT value FROM plugin_kv WHERE plugin_id=? AND key=?').get(id,key);return row&&JSON.parse(row.value)}finally{connection.close()}}
let main
try {
  main=await openConnection(await until(async()=>(await discover()).find(target=>target.type==='page'&&!target.url.includes('bbar-plugin')),'review宿主'))
  await until(()=>main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'),'主界面')
  const snapshot=await main.invoke('get_snapshot')
  assert.equal(toNamespacedPath(snapshot.dataDir).toLowerCase(),toNamespacedPath(data).toLowerCase())
  assert.equal(snapshot.settings.shortcut,'Ctrl+Alt+Shift+F10')
  report.scale=await main.evaluate('devicePixelRatio')
  await main.invoke('set_window_hold',{enabled:true})
  const getSessions=()=>main.invoke('get_sessions')
  const open=async(id,code)=>{
    show()
    const result=await main.invoke('execute_command',{id:`plugin:${id}:${code}`,query:''})
    const token=result.plugin.token
    await until(async()=>(await main.invoke('get_session',{token})).runtime.state==='ready','插件ready')
    const connection=await openConnection(await until(async()=>(await discover()).find(target=>target.url.includes(token.slice(7))),'插件CDP'))
    await until(()=>connection.evaluate('!!window.bbar'),'插件SDK')
    return {token,connection}
  }
  const close=page=>main.invoke('session_action',{token:page.token,action:'close'})
  const detach=page=>main.invoke('detach_session',{token:page.token})
  if(!runningOnly) {
  const first=await open(editorManifest.id,'edit')
  const draft=Array.from({length:80},(_,i)=>`line-${i}: editor state`).join('\n')
  await first.connection.evaluate('document.querySelector("#draft").focus()')
  await first.connection.send('Input.insertText',{text:draft})
  const before=await first.connection.evaluate(`(()=>{const field=document.querySelector('#draft');field.setSelectionRange(35,62,'backward');field.scrollTop=180;window.scrollTo(0,80);return {text:field.value,start:field.selectionStart,end:field.selectionEnd,direction:field.selectionDirection,fieldScroll:field.scrollTop,pageScroll:scrollY,identity:window.windowProbe.identity,entered:window.windowProbe.entered}})()`)
  await detach(first)
  const after=await first.connection.evaluate(`(()=>{const field=document.querySelector('#draft');return {text:field.value,start:field.selectionStart,end:field.selectionEnd,direction:field.selectionDirection,fieldScroll:field.scrollTop,pageScroll:scrollY,identity:window.windowProbe.identity,entered:window.windowProbe.entered}})()`)
  assert.deepEqual(after,before)
  const editKey=async(key,code)=>{
    await first.connection.send('Input.dispatchKeyEvent',{type:'keyDown',key,code,windowsVirtualKeyCode:key.charCodeAt(0),modifiers:2})
    await first.connection.send('Input.dispatchKeyEvent',{type:'keyUp',key,code,windowsVirtualKeyCode:key.charCodeAt(0),modifiers:2})
  }
  await editKey('Z','KeyZ')
  assert.equal(await first.connection.evaluate('document.querySelector("#draft").value'),'')
  await editKey('Y','KeyY')
  assert.equal(await first.connection.evaluate('document.querySelector("#draft").value'),draft)
  await writeFile(join(root,'editor-state.json'),JSON.stringify({before,after,undoBlank:true,redoRestored:true},null,2))
  check('原WebView分离保持真实编辑撤销/重做栈、选区方向、文本区和页面滚动位置',before)
  await close(first)
  for(let index=0;index<10;index++) {
    const page=await open(editorManifest.id,'edit')
    const results=await Promise.allSettled([detach(page),close(page)])
    assert.ok(results[1].status==='fulfilled')
    await until(async()=>(await getSessions()).length===0,'分离关闭竞争后归零')
    const windows=[JSON.parse(nativeWindow('list').stdout)].flat()
    assert.equal(windows.some(window=>window.Title.includes('窗口验收编辑器')),false)
    page.connection.socket.close()
  }
  check('10次同时分离与关闭只有一次关闭结果，不残留独立窗口或会话')
  }
  const previewPackage=async()=>{
    const packagePath=join(root,`native-${nativeManifest.version}-${Date.now()}.bbar`)
    await writeFile(join(nativeSource,'bbar.json'),JSON.stringify(nativeManifest))
    const packed=spawnSync(resolve('bbar-plugin-dev/target/debug/bbar-plugin.exe'),['pack',nativeSource,'--out',packagePath],{windowsHide:true,encoding:'utf8'})
    assert.equal(packed.status,0,packed.stderr)
    show()
    const choosing=main.invoke('choose_plugin',{kind:'package'});void choosing.catch(()=>{})
    await selectFile('安装 bBar 插件',packagePath)
    return choosing
  }
  const install=async()=>{
    const preview=await previewPackage()
    return main.invoke('install_plugin',{token:preview.token,approvedPermissions:preview.plugin.permissions})
  }
  await install()
  const nativeStatus=async()=>(await main.invoke('get_native_status')).find(process=>process.id===nativeManifest.id)
  const createPair=async()=>{
    const one=await open(nativeManifest.id,'native')
    await one.connection.evaluate('window.pendingNative=bbar.native.request("delay",{ms:3000});void 0')
    await detach(one)
    assert.deepEqual(await one.connection.evaluate('window.pendingNative'),{completed:true})
    const two=await open(nativeManifest.id,'native');await detach(two)
    await one.connection.evaluate('bbar.native.request("echo",{})')
    await one.connection.evaluate('bbar.native.tasks.start("count",{steps:300})')
    const status=await nativeStatus();assert.equal(status.running,true)
    return {one,two,status}
  }
  let pair=await createPair()
  if(runningOnly) {
    const editorPage=await open(editorManifest.id,'edit');await detach(editorPage)
    show()
    await openPluginManager(main)
    await until(()=>main.evaluate('!!document.querySelector(".plugins-page")'),'我的插件列表')
    const countExpression=`Number(Array.from(document.querySelectorAll('.filter-tabs button')).find(button=>button.textContent.includes('运行中'))?.querySelector('span').textContent)`
    await until(async()=>await main.evaluate(countExpression)===2,'运行中按插件去重统计两项')
    await main.evaluate(`Array.from(document.querySelectorAll('.filter-tabs button')).find(button=>button.textContent.includes('运行中')).click()`)
    assert.equal(await main.evaluate('document.querySelectorAll(".plugin-card").length'),2)
    await close(pair.one);await close(pair.two)
    await pause(250)
    assert.equal(await main.evaluate(countExpression),2)
    await main.invoke('stop_plugin_native',{id:nativeManifest.id})
    await until(async()=>await main.evaluate(countExpression)===1,'helper停止后移出运行中')
    await editorPage.connection.evaluate('setTimeout(()=>{throw new Error("running-filter-fault")},0);void 0')
    await until(async()=>await main.evaluate(countExpression)===0,'故障壳不计运行中')
    const retry=await main.invoke('session_action',{token:editorPage.token,action:'reload'})
    await until(async()=>(await main.invoke('get_session',{token:retry.token})).runtime.state==='ready','故障页重新加载')
    await until(async()=>await main.evaluate(countExpression)===1,'重试恢复运行中')
    await main.invoke('session_action',{token:retry.token,action:'close'})
    await until(async()=>await main.evaluate(countExpression)===0,'关闭最后有效页面后归零')
    const shot=await main.send('Page.captureScreenshot',{format:'png'})
    await writeFile(join(root,'running-filter.png'),Buffer.from(shot.data,'base64'))
    check('我的插件运行中筛选按插件去重，含无页面后台，排除故障壳，停止/重试/关闭实时更新')
    const stubborn=await open('test.bbar.stubborn','edit');await detach(stubborn)
    const context=await stubborn.connection.evaluate('bbar.native.request("context",{})')
    assert.ok(alive(context.pid)&&alive(context.childPid))
    const began=performance.now()
    await main.invoke('stop_plugin_native',{id:'test.bbar.stubborn'})
    await until(()=>!alive(context.pid)&&!alive(context.childPid),'忽略shutdown的helper与子进程回收')
    const elapsedMs=performance.now()-began
    assert.ok(elapsedMs>=1800&&elapsedMs<=2500,`清理预算测量包含IPC与进程退出观察：${elapsedMs}ms`)
    const frames=(await readFile(join(data,'plugin-data/test.bbar.stubborn/data/frames.jsonl'),'utf8')).trim().split('\n').map(line=>JSON.parse(line))
    assert.ok(frames.some(frame=>frame.method==='__shutdown'))
    await pause(2500)
    assert.equal((await main.invoke('get_native_status')).find(process=>process.id==='test.bbar.stubborn').running,false)
    check('忽略__shutdown的helper及立即子进程在2秒清理预算后强制回收，停止后不自启',{elapsedMs,pid:context.pid,childPid:context.childPid,measurementToleranceMs:500})
    await close(stubborn)
    assert.equal((await getSessions()).length,0)
  } else {
  check('分离时普通在途native请求在原页面完成，无重建会话')
  const otherNative=await open(otherNativeManifest.id,'native');await detach(otherNative)
  await otherNative.connection.evaluate('bbar.native.tasks.start("count",{steps:300})')
  const otherNativeStatus=(await main.invoke('get_native_status')).find(process=>process.id===otherNativeManifest.id)
  const otherPaths=await otherNative.connection.evaluate('bbar.native.request("paths",{})')
  await writeFile(join(otherPaths.data,'restart-sentinel.txt'),'data-survives-restart')
  const paths=await pair.one.connection.evaluate('bbar.native.request("paths",{})')
  report.nativePaths=paths
  assert.ok(paths.data&&paths.cache)
  assert.ok(toNamespacedPath(paths.data).toLowerCase().startsWith(toNamespacedPath(data).toLowerCase()+'\\'))
  await writeFile(join(paths.data,'upgrade-sentinel.txt'),'native-data-survives-upgrade')
  await writeFile(join(paths.cache,'cache-sentinel.txt'),'cache-stable-across-upgrade')
  await pair.one.connection.evaluate('bbar.storage.set("managed",{version:1,values:[1,2,3]})')
  let survivor=await open(editorManifest.id,'edit')
  await survivor.connection.evaluate('document.querySelector("#draft").value="other plugin unsaved";bbar.storage.set("survivor",42)')
  const survivorIdentity=await survivor.connection.evaluate('window.windowProbe.identity')
  const assertSurvivor=async()=>{
    assert.ok((await getSessions()).some(page=>page.session.token===survivor.token))
    assert.equal(await survivor.connection.evaluate('window.windowProbe.identity'),survivorIdentity)
    assert.equal(await survivor.connection.evaluate('document.querySelector("#draft").value'),'other plugin unsaved')
    assert.equal(await survivor.connection.evaluate('bbar.storage.get("survivor")'),42)
    const other=(await main.invoke('get_native_status')).find(process=>process.id===otherNativeManifest.id)
    assert.equal(other.running,true);assert.equal(other.pid,otherNativeStatus.pid);assert.equal(other.generation,otherNativeStatus.generation)
    assert.deepEqual(await otherNative.connection.evaluate('bbar.native.request("echo",{unaffected:true})'),{unaffected:true})
  }
  const assertVictimClosed=async(old,reason)=>{
    assert.equal((await getSessions()).some(page=>page.session.id===nativeManifest.id),false)
    await until(()=>!alive(old.status.pid),'管理操作结束helper进程')
    await assertSurvivor()
    check(reason,{closedTokens:[old.one.token,old.two.token],oldPid:old.status.pid,survivor:survivor.token})
  }
  nativeManifest.version='0.2.0'
  await install();await assertVictimClosed(pair,'升级关闭目标双独立页及helper，另一个插件附着页和未保存数据保留')
  await detach(survivor)
  pair=await createPair()
  const upgradedPaths=await pair.one.connection.evaluate('bbar.native.request("paths",{})')
  assert.deepEqual(upgradedPaths,paths)
  assert.equal(await readFile(join(paths.data,'upgrade-sentinel.txt'),'utf8'),'native-data-survives-upgrade')
  assert.equal(await readFile(join(paths.cache,'cache-sentinel.txt'),'utf8'),'cache-stable-across-upgrade')
  check('升级后helper使用相同data/cache目录，原文件逐字节保留',paths)
  await pair.one.connection.evaluate('bbar.storage.set("managed",{version:2})')
  const history=await main.invoke('get_plugin_history',{id:nativeManifest.id})
  await main.invoke('rollback_plugin',{id:nativeManifest.id,historyId:history.find(entry=>entry.version==='0.1.0').id,approvedPermissions:nativeManifest.permissions,restoreData:true})
  await assertVictimClosed(pair,'程序与数据一起回退关闭全部目标页/helper，保留其他插件')
  assert.deepEqual(readKv(nativeManifest.id,'managed'),{version:1,values:[1,2,3]})
  pair=await createPair()
  assert.deepEqual(await pair.one.connection.evaluate('bbar.native.request("paths",{})'),paths)
  assert.equal(await readFile(join(paths.data,'upgrade-sentinel.txt'),'utf8'),'native-data-survives-upgrade')
  const rollbackHistory=await main.invoke('get_plugin_history',{id:nativeManifest.id})
  await main.invoke('rollback_plugin',{id:nativeManifest.id,historyId:rollbackHistory.find(entry=>entry.version==='0.2.0').id,approvedPermissions:nativeManifest.permissions,restoreData:true})
  await assertVictimClosed(pair,'回退前快照可再恢复到新版与新版数据')
  assert.deepEqual(readKv(nativeManifest.id,'managed'),{version:2})
  pair=await createPair()
  await pair.one.connection.evaluate('bbar.storage.set("managed",{version:1,values:[1,2,3]})')
  const backupPath=join(root,'backup.json')
  const exporting=main.invoke('export_backup');void exporting.catch(()=>{})
  await selectFile('导出 bBar 本地备份',backupPath);await exporting
  await pair.one.connection.evaluate('bbar.storage.set("managed",{version:2})')
  const choosing=main.invoke('choose_backup');void choosing.catch(()=>{})
  await selectFile('选择设置与 SDK 数据备份',backupPath)
  const backupPreview=await choosing
  await main.invoke('restore_backup',{token:backupPreview.token,selection:{settings:false,pins:false,pluginIds:[nativeManifest.id]}})
  await assertVictimClosed(pair,'恢复所选插件数据关闭其双页/helper，另一插件页面及KV不变')
  assert.deepEqual(readKv(nativeManifest.id,'managed'),{version:1,values:[1,2,3]})
  pair=await createPair()
  await main.invoke('set_plugin_enabled',{id:nativeManifest.id,enabled:false})
  await assertVictimClosed(pair,'停用关闭目标双页/helper，其他插件保持运行')
  await assert.rejects(main.invoke('execute_command',{id:`plugin:${nativeManifest.id}:native`,query:''}))
  await pause(2500)
  assert.equal((await nativeStatus()).running,false)
  check('停用后不可执行且没有请求时不会自行重启helper')
  await main.invoke('set_plugin_enabled',{id:nativeManifest.id,enabled:true})
  pair=await createPair()
  await main.invoke('uninstall_plugin',{id:nativeManifest.id,removeData:false})
  await assertVictimClosed(pair,'卸载保留数据时关闭目标全部页面/helper，另一插件不受影响')
  assert.deepEqual(readKv(nativeManifest.id,'managed'),{version:1,values:[1,2,3]})
  assert.equal(await readFile(join(paths.data,'upgrade-sentinel.txt'),'utf8'),'native-data-survives-upgrade')
  assert.ok((await main.invoke('get_data_overview')).some(item=>item.id===nativeManifest.id&&!item.installed))
  const orphanPath=join(root,'orphan-data.json')
  const orphanExport=main.invoke('export_plugin_data',{id:nativeManifest.id,raw:false});void orphanExport.catch(()=>{})
  await selectFile('导出插件 SDK 数据备份',orphanPath);await orphanExport
  assert.deepEqual(JSON.parse(await readFile(orphanPath,'utf8')).pluginData[0].entries.managed,{version:1,values:[1,2,3]})
  await main.invoke('clear_plugin_data',{id:nativeManifest.id,scope:'all'})
  assert.equal(readKv(nativeManifest.id,'managed'),undefined)
  await assert.rejects(access(paths.data),error=>error.code==='ENOENT')
  assert.ok(await readFile(join(nativeSource,'bbar.json'),'utf8'))
  await assertSurvivor()
  check('遗留数据可导出和全部清理，外部源目录与其他插件数据/进程保留')
  await close(survivor)
  await close(otherNative)
  assert.equal((await getSessions()).length,0)
  assert.equal((await main.invoke('get_native_status')).find(process=>process.id===otherNativeManifest.id).running,true)
  const previousHost=child
  spawnSync('taskkill.exe',['/PID',String(previousHost.pid),'/F'],{windowsHide:true})
  await until(()=>previousHost.exitCode!==null&&!alive(otherNativeStatus.pid),'异常宿主退出回收后台')
  connections.forEach(connection=>connection.socket.close())
  child=launch()
  await pause(1500)
  main=await openConnection(await until(async()=>(await discover()).find(target=>target.type==='page'&&!target.url.includes('bbar-plugin')),'重启宿主'))
  await until(()=>main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'),'重启主界面')
  assert.equal((await getSessions()).length,0)
  assert.equal((await main.invoke('get_native_status')).length,0)
  assert.equal((await main.invoke('get_snapshot')).plugins.some(plugin=>plugin.id===nativeManifest.id),false)
  await pause(2500)
  assert.equal((await main.invoke('get_native_status')).length,0)
  const restarted=await open(otherNativeManifest.id,'native')
  assert.deepEqual(await restarted.connection.evaluate('bbar.native.request("paths",{})'),otherPaths)
  assert.equal(await readFile(join(otherPaths.data,'restart-sentinel.txt'),'utf8'),'data-survives-restart')
  assert.equal((await restarted.connection.evaluate('bbar.native.tasks.list()')).length,0)
  check('异常退出后重启不续开页面/任务/helper或重装已卸载插件，按需新helper仍使用原数据目录')
  await close(restarted)
  await main.invoke('stop_plugin_native',{id:otherNativeManifest.id})
  assert.equal((await main.invoke('get_native_status')).some(process=>process.running),false)
  }
  report.passed=true
} catch(error) {
  report.passed=false;report.error=error.stack;console.error(error);process.exitCode=1
  if(main)try{report.sessions=await main.invoke('get_sessions');await writeFile(join(root,'failure.txt'),await main.evaluate('document.body.innerText'))}catch(captureError){report.captureError=captureError.message}
} finally {
  connections.forEach(connection=>connection.socket.close())
  if(child.pid&&child.exitCode===null)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true})
  await writeFile(join(root,'process.log'),output)
  report.finishedAt=new Date().toISOString()
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n')
  console.log(`报告：${join(root,'report.json')}`)
}
