import assert from 'node:assert/strict'
import { mkdir,readFile,writeFile,cp } from 'node:fs/promises'
import { spawn,spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { join,resolve,toNamespacedPath } from 'node:path'
import { arch,release } from 'node:os'
import { openPluginManager, connect,targets,until } from './lib/webview-test.mjs'

const build=JSON.parse(await readFile('debug-review/build.json','utf8'))
assert.equal(build.profile,'debug');assert.match(build.identifier,/^dev\.bbar\.review\d+$/)
const executable=resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'),build.sha256)
const root=resolve(`artifacts/data-recovery-ui/run-${Date.now()}`)
const data=join(root,'data');await mkdir(data,{recursive:true})
const plugin=join(root,'plugin');await cp('tests/fixtures/window-probe',plugin,{recursive:true})
const manifest=JSON.parse(await readFile(join(plugin,'bbar.json'),'utf8'))
Object.assign(manifest,{id:'test.bbar.recovery-ui',permissions:['storage:plugin'],data:{version:1},features:[{code:'edit',title:'数据恢复验收',commands:['recovery-ui'],matches:[]}]})
await writeFile(join(plugin,'bbar.json'),JSON.stringify(manifest))
await writeFile(join(plugin,'probe.js'),`bbar.onEnter(async()=>{const snapshot=await bbar.storage.snapshot();if(snapshot.dataVersion<1)throw new Error('fixture rejects restored legacy format');window.recoveryReady=true;document.querySelector('#draft').value=JSON.stringify(snapshot.entries);});`)
const db=new DatabaseSync(join(data,'bbar.db'))
db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id,JSON.stringify(manifest),plugin,1,'package')
const settings={theme:'dark',shortcut:'Ctrl+Alt+Shift+F10',launchAtLogin:false,hideOnBlur:true}
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify(settings));db.close()
const report={build,dataDir:data,startedAt:new Date().toISOString(),checks:[]}
const child=spawn(executable,[],{windowsHide:true,env:{...process.env,BBAR_DATA_DIR:data,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe']})
let output='';child.stdout.on('data',chunk=>output+=chunk);child.stderr.on('data',chunk=>output+=chunk)
let reservation,main
const connections=[]
const openConnection=async target=>{const connection=await connect(target);connections.push(connection);return connection}
const discover=()=>targets([data,join(process.env.LOCALAPPDATA,build.identifier)])
const check=(name,detail)=>{report.checks.push({name,status:'passed',detail});console.log(`PASS ${name}`)}
const native=(action,args=[])=>spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action',action,'-FunctionKey','10',...args],{windowsHide:true,encoding:'utf8'})
const selectFile=(title,path)=>until(()=>{const result=native('select-file',['-DialogTitle',title,'-FilePath',path]);if(result.status===2)return false;assert.equal(result.status,0,result.stderr);return true},'系统文件对话框')
const readData=()=>{const db=new DatabaseSync(join(data,'bbar.db'));try{return {version:db.prepare('SELECT data_version FROM plugin_data_meta WHERE plugin_id=?').get(manifest.id)?.data_version,entries:db.prepare('SELECT key,value FROM plugin_kv WHERE plugin_id=? ORDER BY key').all(manifest.id).map(row=>({...row}))}}finally{db.close()}}
try {
  main=await openConnection(await until(async()=>(await discover()).find(target=>target.type==='page'&&!target.url.includes('bbar-plugin')),'测试主窗'))
  report.environment={platform:process.platform,architecture:arch(),osVersion:release(),webview2:await main.send('Browser.getVersion')}
  await until(()=>main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'),'主界面')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(),toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold',{enabled:true})
  const openPlugin=async(expected)=>{
    await until(()=>main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'),'返回搜索入口')
    await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value='recovery-ui';input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
    await until(()=>main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).some(button=>button.textContent.includes('数据恢复验收')&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`),'插件搜索')
    await main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes('数据恢复验收')).click()`)
    return until(async()=>(await main.invoke('get_sessions')).find(page=>page.session.id===manifest.id&&page.runtime.state===expected),'期望插件状态')
  }
  const first=await openPlugin('ready')
  const firstConnection=await openConnection(await until(async()=>(await discover()).find(target=>target.url.includes(first.session.token.slice(7))),'插件CDP'))
  await until(()=>firstConnection.evaluate('window.recoveryReady'),'正常数据格式')
  await firstConnection.evaluate('bbar.storage.set("stable",{schema:1,value:"preserved"})')
  const original=readData()
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  const gotoData=async()=>{
    await until(()=>main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled&&!document.querySelector(".plugin-viewport")'),'管理入口可用')
    await openPluginManager(main)
    await until(()=>main.evaluate('!!document.querySelector(".sidebar")'),'管理页')
    await main.evaluate(`Array.from(document.querySelectorAll('.sidebar button')).find(button=>button.textContent.includes('数据与备份')).click()`)
    await until(()=>main.evaluate('!!document.querySelector(".plugin-data-card")'),'数据管理')
  }
  const restoreUi=async(path,select)=>{
    await main.evaluate(`Array.from(document.querySelectorAll('.data-backup-actions button')).find(button=>button.textContent.includes('恢复')).click()`)
    await selectFile('选择设置与 SDK 数据备份',path)
    await until(()=>main.evaluate('!!document.querySelector("dialog[open] .restore-selection")'),'恢复预览')
    await main.evaluate(select)
    await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.includes('恢复所选')).click()`)
    await until(()=>main.evaluate('!document.querySelector("dialog[open]")'),'恢复提交')
  }
  const undoUi=async()=>{
    await main.evaluate('document.querySelector(".restore-point button").click()')
    await until(()=>main.evaluate('!!document.querySelector("dialog[open]")'),'撤销确认')
    await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.includes('确认恢复到检查点')).click()`)
    await until(()=>main.evaluate('!document.querySelector("dialog[open]")'),'检查点恢复')
  }
  await gotoData()
  const legacy={formatVersion:2,appVersion:build.version,createdAt:Math.floor(Date.now()/1000),settings:null,pinnedIds:null,plugins:[],pluginData:[{pluginId:manifest.id,dataVersion:0,entries:{legacy:'restored-but-unmigrated'}}]}
  const legacyPath=join(root,'legacy-backup.json');await writeFile(legacyPath,JSON.stringify(legacy))
  await restoreUi(legacyPath,`document.querySelector('dialog[open] input[value="${manifest.id}"]').click()`)
  assert.equal(readData().version,0)
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  const failed=await openPlugin('failed')
  assert.match(failed.runtime.message,/本次数据迁移未提交/)
  assert.match(failed.runtime.message,/撤销恢复/)
  const afterFailure=readData()
  assert.deepEqual(afterFailure,{version:0,entries:[{key:'legacy',value:'"restored-but-unmigrated"'}]})
  await writeFile(join(root,'migration-failure.txt'),await main.evaluate('document.body.innerText'))
  const screenshot=await main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(join(root,'migration-failure.png'),Buffer.from(screenshot.data,'base64'))
  await main.evaluate(`Array.from(document.querySelectorAll('.plugin-runtime-actions button')).find(button=>button.textContent.includes('重新加载')).click()`)
  await until(async()=>(await main.invoke('get_sessions')).some(page=>page.session.token!==failed.session.token&&page.runtime.state==='failed'),'失败页可重试但不改数据')
  assert.deepEqual(readData(),afterFailure)
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  await gotoData();await undoUi()
  assert.deepEqual(readData(),original)
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  await openPlugin('ready')
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  check('低版本备份已恢复后迁移失败保留恢复数据，故障页可重试，界面撤销恢复后重新打开正常',{failure:failed.runtime,sqlWritesByRunnerAfterStartup:false})
  await gotoData()
  reservation=spawn('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/reserve-test-shortcut.ps1')],{windowsHide:true,stdio:['pipe','pipe','pipe']})
  let reserveOutput='';reservation.stdout.on('data',chunk=>reserveOutput+=chunk);reservation.stderr.on('data',chunk=>reserveOutput+=chunk)
  await until(()=>{if(reservation.exitCode!==null)throw new Error(reserveOutput);return reserveOutput.includes('READY')},'占用测试F9快捷键')
  const conflicted={...legacy,settings:{...settings,shortcut:'Ctrl+Alt+Shift+F9'},pluginData:[]}
  const conflictPath=join(root,'settings-conflict.json');await writeFile(conflictPath,JSON.stringify(conflicted))
  await restoreUi(conflictPath,`document.querySelector('dialog[open] .data-option input[type=checkbox]').click()`)
  await until(()=>main.evaluate('document.querySelector(".data-warning")?.textContent.includes("Ctrl+Alt+Shift+F9")'),'数据库恢复但快捷键应用失败说明')
  assert.equal((await main.invoke('get_snapshot')).settings.shortcut,'Ctrl+Alt+Shift+F9')
  const warning=await main.evaluate('document.querySelector(".data-warning").textContent')
  await undoUi()
  const undone=await main.invoke('get_snapshot')
  assert.equal(undone.settings.shortcut,'Ctrl+Alt+Shift+F10')
  assert.equal(undone.shortcutError,null,'直接撤销恢复应复用仍持有的原快捷键')
  assert.equal(await main.evaluate('!!document.querySelector(".data-warning")'),false)
  await main.invoke('hide_window')
  const shown=native('show-main');assert.equal(shown.status,0,shown.stderr)
  await main.invoke('set_window_hold',{enabled:true})
  check('快捷键恢复失败后直接撤销，不把宿主仍持有的原快捷键误报为冲突')
  await restoreUi(conflictPath,`document.querySelector('dialog[open] .data-option input[type=checkbox]').click()`)
  await until(()=>main.evaluate('document.querySelector(".data-warning")?.textContent.includes("Ctrl+Alt+Shift+F9")'),'再次恢复冲突快捷键')
  await main.evaluate('document.querySelector(".data-warning button").click()')
  await until(()=>main.evaluate('!!document.querySelector(".data-warning button")&&!document.querySelector(".data-warning button").disabled'),'仍占用时重试可解释')
  reservation.stdin.end('\n');await until(()=>reservation.exitCode!==null,'释放F9测试快捷键')
  assert.equal(reservation.exitCode,0)
  await main.evaluate('document.querySelector(".data-warning button").click()')
  await until(()=>main.evaluate('!document.querySelector(".data-warning")'),'释放占用后重试成功')
  await undoUi()
  assert.equal((await main.invoke('get_snapshot')).settings.shortcut,'Ctrl+Alt+Shift+F10')
  assert.equal(await main.evaluate('!!document.querySelector(".data-warning")'),false)
  await main.invoke('hide_window')
  const reshown=native('show-main');assert.equal(reshown.status,0,reshown.stderr)
  await main.invoke('set_window_hold',{enabled:true})
  check('设置恢复提交后真实快捷键冲突单独提示，重试失败/成功及界面撤销均可完成',{warning})
  const installVersion=async version=>{
    const source=join(root,`source-${version}`);await cp(plugin,source,{recursive:true})
    await writeFile(join(source,'bbar.json'),JSON.stringify({...manifest,version}))
    const packagePath=join(root,`history-${version}.bbar`)
    const packed=spawnSync(resolve('bbar-plugin-dev/target/debug/bbar-plugin.exe'),['pack',source,'--out',packagePath],{windowsHide:true,encoding:'utf8'})
    assert.equal(packed.status,0,packed.stderr)
    const choosing=main.invoke('choose_plugin',{kind:'package'});void choosing.catch(()=>{})
    await selectFile('安装 bBar 插件',packagePath)
    const preview=await choosing
    await main.invoke('install_plugin',{token:preview.token,approvedPermissions:preview.plugin.permissions})
  }
  const historyUi=async()=>{
    await until(()=>main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled&&!document.querySelector(".plugin-viewport")'),'历史管理入口可用')
    await openPluginManager(main)
    await until(()=>main.evaluate('!!document.querySelector(".plugin-card, .plugin-details-page")'),'插件管理')
    if(!await main.evaluate('!!document.querySelector(".plugin-details-page")'))await main.evaluate(`Array.from(document.querySelectorAll('.plugin-card button')).find(button=>button.textContent.includes('详情')).click()`)
    await until(()=>main.evaluate('!!document.querySelector(".plugin-details-page")'),'插件详情')
    await main.evaluate(`Array.from(document.querySelectorAll('.plugin-detail-tabs button')).find(button=>button.textContent.includes('历史')).click()`)
    await until(()=>main.evaluate('!!document.querySelector(".plugin-history-card")&&!document.querySelector(".plugin-history-card button").disabled'),'历史快照')
  }
  const rollbackUi=async(id,restoreData)=>{
    const history=await main.invoke('get_plugin_history',{id:manifest.id})
    const index=history.findIndex(entry=>entry.id===id);assert.ok(index>=0)
    await main.evaluate(`document.querySelectorAll('.plugin-history-card')[${index}].querySelector('button').click()`)
    await until(()=>main.evaluate('document.querySelectorAll("dialog[open] input[type=radio]").length===2'),'回退范围单选')
    assert.equal(await main.evaluate('document.querySelectorAll("dialog[open] input[type=radio]")[0].checked'),true)
    if(restoreData)await main.evaluate('document.querySelectorAll("dialog[open] input[type=radio]")[1].click()')
    await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.includes('确认回退')).click()`)
    await until(()=>main.evaluate('!document.querySelector("dialog[open]")&&!document.querySelector(".plugin-history-card button").disabled'),'回退已完成')
  }
  await installVersion('1.1.0')
  const originalHistory=(await main.invoke('get_plugin_history',{id:manifest.id})).find(entry=>entry.version===manifest.version)
  assert.ok(originalHistory)
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  const updated=await openPlugin('ready')
  const updatedConnection=await openConnection(await until(async()=>(await discover()).find(target=>target.url.includes(updated.session.token.slice(7))),'更新后插件CDP'))
  await updatedConnection.evaluate('bbar.storage.set("stable",{schema:1,value:"newer-data"})')
  const newer=readData()
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  await historyUi();await rollbackUi(originalHistory.id,false)
  assert.deepEqual(readData(),newer)
  check('历史界面默认仅回退程序，保留当前SDK数据')
  await installVersion('1.2.0')
  const dataHistory=(await main.invoke('get_plugin_history',{id:manifest.id})).find(entry=>entry.version===manifest.version)
  assert.ok(dataHistory)
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  const newest=await openPlugin('ready')
  const newestConnection=await openConnection(await until(async()=>(await discover()).find(target=>target.url.includes(newest.session.token.slice(7))),'再次更新插件CDP'))
  await newestConnection.evaluate('bbar.storage.set("stable",{schema:1,value:"newest-data"})')
  const newestData=readData()
  await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
  await historyUi();await rollbackUi(dataHistory.id,true)
  assert.deepEqual(readData(),newer)
  const undoHistory=(await main.invoke('get_plugin_history',{id:manifest.id})).find(entry=>entry.version==='1.2.0')
  assert.ok(undoHistory)
  await rollbackUi(undoHistory.id,true)
  assert.deepEqual(readData(),newestData)
  assert.equal((await main.invoke('get_snapshot')).plugins.find(item=>item.id===manifest.id).version,'1.2.0')
  check('历史界面选择程序与关联数据一起回退，并可通过回退前快照撤销')
  report.passed=true
} catch(error) {
  report.passed=false;report.error=error.stack;console.error(error);process.exitCode=1
  if(main)try{await writeFile(join(root,'failure.txt'),await main.evaluate('document.body.innerText'));report.sessions=await main.invoke('get_sessions')}catch(captureError){report.captureError=captureError.message}
} finally {
  connections.forEach(connection=>connection.socket.close())
  if(reservation&&reservation.exitCode===null)reservation.kill()
  if(child.pid&&child.exitCode===null)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true})
  report.finishedAt=new Date().toISOString();await writeFile(join(root,'process.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n');console.log(`报告：${join(root,'report.json')}`)
}
