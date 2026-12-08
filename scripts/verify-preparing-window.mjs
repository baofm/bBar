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
const root=resolve(`artifacts/preparing-window/run-${Date.now()}`)
const data=join(root,'data');await mkdir(data,{recursive:true})
const plugin=join(root,'plugin');await cp('tests/fixtures/window-probe',plugin,{recursive:true})
const manifest=JSON.parse(await readFile(join(plugin,'bbar.json'),'utf8'))
Object.assign(manifest,{id:'test.bbar.preparing-window',name:'准备页分离验收',data:{version:1},features:[{code:'edit',title:'准备页分离验收',commands:['preparing-window'],matches:[]}]})
await writeFile(join(plugin,'bbar.json'),JSON.stringify(manifest))
const db=new DatabaseSync(join(data,'bbar.db'))
db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE plugin_kv(plugin_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(plugin_id,key));
CREATE TABLE plugin_data_meta(plugin_id TEXT PRIMARY KEY,revision TEXT NOT NULL,data_version INTEGER NOT NULL);
INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id,JSON.stringify(manifest),plugin,1,'package')
db.prepare('INSERT INTO plugin_data_meta VALUES(?,?,?)').run(manifest.id,'original-revision',0)
db.prepare('INSERT INTO plugin_kv VALUES(?,?,?)').run(manifest.id,'original',JSON.stringify({preserved:true}))
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F10',hideOnBlur:true,launchAtLogin:false}));db.close()
const readData=()=>{const connection=new DatabaseSync(join(data,'bbar.db'));try{return {metadata:connection.prepare('SELECT revision,data_version FROM plugin_data_meta WHERE plugin_id=?').get(manifest.id),entries:connection.prepare('SELECT key,value FROM plugin_kv WHERE plugin_id=? ORDER BY key').all(manifest.id)}}finally{connection.close()}}
const original=readData()
const report={build,dataDir:data,startedAt:new Date().toISOString(),checks:[]}
const child=spawn(executable,[],{windowsHide:true,env:{...process.env,BBAR_DATA_DIR:data,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe']})
let output='',main
child.stdout.on('data',chunk=>output+=chunk);child.stderr.on('data',chunk=>output+=chunk)
const connections=[]
const openConnection=async target=>{const connection=await connect(target);connections.push(connection);return connection}
const discover=()=>targets([data,join(process.env.LOCALAPPDATA,build.identifier)])
const check=(name,detail)=>{report.checks.push({name,status:'passed',detail});console.log(`PASS ${name}`)}
const native=action=>{const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action',action,'-FunctionKey','10'],{windowsHide:true,encoding:'utf8'});assert.equal(result.status,0,result.stderr);return result.stdout}
try {
  main=await openConnection(await until(async()=>(await discover()).find(target=>target.type==='page'&&!target.url.includes('bbar-plugin')),'测试主窗'))
  report.environment={platform:process.platform,architecture:arch(),osVersion:release(),webview2:await main.send('Browser.getVersion')}
  await until(()=>main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'),'主界面')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(),toNamespacedPath(data).toLowerCase())
  const status=token=>main.invoke('get_session',{token})
  const close=token=>main.invoke('session_action',{token,action:'close'})
  const open=async()=>{
    native('show-main');await main.invoke('set_window_hold',{enabled:true})
    await until(()=>main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'),'首页搜索')
    await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value='preparing-window';input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
    await until(()=>main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).some(button=>button.textContent.includes('准备页分离验收')&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`),'准备页搜索结果')
    await pause(100)
    await main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes('准备页分离验收')).click()`)
    const page=await until(async()=>(await main.invoke('get_sessions')).find(page=>page.session.id===manifest.id&&page.runtime.state==='loading'&&page.runtime.pageReady),'页面已加载且仍在迁移准备')
    const readyAt=Date.now()
    const connection=await openConnection(await until(async()=>(await discover()).find(target=>target.url.includes(page.session.token.slice(7))),'准备页CDP'))
    await until(()=>connection.evaluate('!!window.windowProbe'),'准备页脚本')
    assert.equal(await main.evaluate('document.querySelector("[aria-label=分离为独立窗口]").disabled'),false)
    return {token:page.session.token,connection,readyAt}
  }
  const detach=async page=>{
    const before=await page.connection.evaluate('({identity:windowProbe.identity,entered:windowProbe.entered,left:windowProbe.left,hidden:windowProbe.hidden})')
    await main.evaluate('document.querySelector("[aria-label=分离为独立窗口]").click()')
    const detached=await until(async()=>{const current=await status(page.token);return current.session.windowLabel!=='main'&&current},'准备页从真实按钮分离')
    assert.equal(detached.runtime.state,'loading');assert.equal(detached.runtime.pageReady,true)
    assert.deepEqual(await page.connection.evaluate('({identity:windowProbe.identity,entered:windowProbe.entered,left:windowProbe.left,hidden:windowProbe.hidden})'),before)
    const shell=await openConnection(await until(async()=>(await discover()).find(target=>target.url.includes('window=plugin')),'独立准备页可信操作区'))
    await until(()=>shell.evaluate('document.body.innerText.includes("正在准备插件数据")'),'独立窗保留准备状态')
    const error=await main.invoke('execute_command',{id:`plugin:${manifest.id}:edit`,query:''}).then(()=>null,error=>String(error))
    assert.match(error,/正在准备/)
    assert.equal((await main.invoke('get_sessions')).length,1)
    assert.equal(await page.connection.evaluate('bbar.storage.set("forbidden",true).then(()=>null,error=>error.code)'),'BUSY')
    return shell
  }
  const timed=await open()
  await pause(Math.max(0,7000-(Date.now()-timed.readyAt)))
  const detachedAt=Date.now();await detach(timed)
  const expired=await until(async()=>{const current=await status(timed.token);return current.runtime.state==='failed'&&current},'分离后沿用原15秒计时',12500)
  const expiredAt=Date.now()
  assert.equal(expired.runtime.kind,'migration');assert.equal(expired.runtime.pageReady,false)
  assert.ok(expiredAt-detachedAt<12000,'分离不得重新给予15秒迁移时间')
  assert.deepEqual(readData(),original)
  check('准备页可分离，原会话/生命周期/迁移独占保留，连续可见的15秒计时不因分离重置',{readyAt:timed.readyAt,detachedAt,expiredAt,afterDetachMilliseconds:expiredAt-detachedAt,runtime:expired.runtime})
  await close(timed.token)

  const hidden=await open();const shell=await detach(hidden)
  await shell.invoke('session_action',{action:'minimize'})
  await until(async()=>{const current=await status(hidden.token);return current.minimized&&!current.visible},'实际独立窗最小化')
  const hiddenAt=Date.now();await pause(16500)
  assert.equal((await status(hidden.token)).runtime.state,'loading')
  assert.deepEqual(readData(),original)
  await main.invoke('session_action',{token:hidden.token,action:'focus'})
  await until(async()=>{const current=await status(hidden.token);return current.visible&&!current.minimized},'定位还原准备窗口')
  const restoredAt=Date.now();await pause(7000)
  assert.equal((await status(hidden.token)).runtime.state,'loading')
  const snapshot=await hidden.connection.evaluate('bbar.storage.snapshot()')
  const committed=await hidden.connection.evaluate(`bbar.storage.commit({expectedRevision:${JSON.stringify(snapshot.revision)},dataVersion:1,operations:[{type:'set',key:'migrated',value:{detached:true}}]})`)
  await until(async()=>(await status(hidden.token)).runtime.state==='ready','独立准备页提交后显示原页面')
  assert.equal((await status(hidden.token)).runtime.pageReady,true)
  assert.equal(await shell.evaluate('!!document.querySelector(".plugin-runtime-panel")'),false)
  const after=await hidden.connection.evaluate('bbar.storage.snapshot()')
  assert.equal(after.dataVersion,1);assert.deepEqual(after.entries,{original:{preserved:true},migrated:{detached:true}})
  check('迁移计时跟随独立窗可见性，最小化超过15秒不失败，还原后原页面提交成功',{hiddenAt,restoredAt,hiddenMilliseconds:restoredAt-hiddenAt,committed})
  const second=await main.invoke('execute_command',{id:`plugin:${manifest.id}:edit`,query:''})
  await until(async()=>(await status(second.plugin.token)).runtime.state==='ready','提交后允许新页面')
  assert.notEqual(second.plugin.token,hidden.token)
  assert.equal((await main.invoke('get_sessions')).length,2)
  await close(second.plugin.token);await close(hidden.token)
  assert.equal((await main.invoke('get_sessions')).length,0)
  check('迁移提交后释放独占，可新建同插件页面且逐页正常关闭')
  report.passed=true
} catch(error) {
  report.passed=false;report.error=error.stack;console.error(error);process.exitCode=1
  if(main)try{report.sessions=await main.invoke('get_sessions');await writeFile(join(root,'failure.txt'),await main.evaluate('document.body.innerText'))}catch(captureError){report.captureError=captureError.message}
} finally {
  connections.forEach(connection=>connection.socket.close())
  if(child.pid&&child.exitCode===null)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true})
  report.finishedAt=new Date().toISOString();await writeFile(join(root,'process.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n');console.log(`报告：${join(root,'report.json')}`)
}
