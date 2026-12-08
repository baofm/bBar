import assert from 'node:assert/strict'
import { mkdir,readFile,writeFile,cp,access } from 'node:fs/promises'
import { spawn,spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { createServer } from 'node:http'
import { arch,release } from 'node:os'
import { join,resolve,toNamespacedPath } from 'node:path'
import { openPluginManager, connect,targets,until,pause } from './lib/webview-test.mjs'

const build=JSON.parse(await readFile('debug-review/build.json','utf8'))
assert.equal(build.profile,'debug');assert.match(build.identifier,/^dev\.bbar\.review\d+$/)
const executable=resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'),build.sha256)
assert.ok(process.argv[2],'Pass the directory of a completed pnpm verify run with all four templates')
const templates=resolve(process.argv[2])
const root=resolve(`artifacts/template-development/run-${Date.now()}`)
const data=join(root,'data');await mkdir(data,{recursive:true})
const kinds=['text','files','http','native']
const sources={}
for(const kind of kinds) {
  const directory=join(root,kind)
  await cp(join(templates,kind,...(kind==='native'?['plugin']:[])),directory,{recursive:true})
  const manifest=JSON.parse(await readFile(join(directory,'bbar.json'),'utf8'))
  sources[kind]={directory,manifest}
}
const db=new DatabaseSync(join(data,'bbar.db'))
db.exec(`CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F10',hideOnBlur:true,launchAtLogin:false}));db.close()
const report={build,templates,dataDir:data,startedAt:new Date().toISOString(),checks:[]}
const child=spawn(executable,[],{windowsHide:true,env:{...process.env,BBAR_DATA_DIR:data,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe']})
let output='',main
child.stdout.on('data',chunk=>output+=chunk);child.stderr.on('data',chunk=>output+=chunk)
const connections=[]
const connectionFor=async target=>{const connection=await connect(target);connections.push(connection);return connection}
const discover=()=>targets([data,join(process.env.LOCALAPPDATA,build.identifier)])
const check=(name,detail)=>{report.checks.push({name,status:'passed',detail});console.log(`PASS ${name}`)}
const native=(action,args=[])=>spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/template-desktop-native.ps1'),'-ProcessId',String(child.pid),'-Action',action,...args],{windowsHide:true,encoding:'utf8'})
const selectFile=(title,path)=>until(()=>{
  const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action','select-file','-DialogTitle',title,'-FilePath',path],{windowsHide:true,encoding:'utf8'})
  if(result.status===2)return false;assert.equal(result.status,0,result.stderr);return true
},'系统选择对话框')
const cancelFile=title=>until(()=>{const result=native('cancel-file',['-DialogTitle',title]);if(result.status===2)return false;assert.equal(result.status,0,result.stderr);return true},'取消系统选择对话框')
const requests=[]
const server=createServer((request,response)=>{
  const entry={url:request.url,completed:false,closed:false};requests.push(entry)
  const send=()=>{response.writeHead(request.url==='/status'?503:200,{'Content-Type':'application/json'});response.end(JSON.stringify({message:'template-development'}));entry.completed=true}
  if(request.url==='/disconnect'){request.socket.destroy();return}
  if(request.url==='/redirect'){response.writeHead(302,{Location:'http://127.0.0.1:53332/other'}).end();entry.completed=true;return}
  const timer=request.url==='/slow'?setTimeout(send,5000):undefined
  response.on('close',()=>{if(timer)clearTimeout(timer);entry.closed=true})
  if(!timer)send()
})
try {
  await new Promise((resolve,reject)=>{server.once('error',reject);server.listen(53331,'127.0.0.1',resolve)})
  main=await connectionFor(await until(async()=>(await discover()).find(target=>target.type==='page'&&!target.url.includes('bbar-plugin')),'开发宿主'))
  report.environment={platform:process.platform,architecture:arch(),osVersion:release(),webview2:await main.send('Browser.getVersion')}
  await until(()=>main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'),'主界面')
  assert.equal(toNamespacedPath((await main.invoke('get_snapshot')).dataDir).toLowerCase(),toNamespacedPath(data).toLowerCase())
  await main.invoke('set_window_hold',{enabled:true})
  const open=async kind=>{
    const source=sources[kind]
    const shown=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action','show-main','-FunctionKey','10'],{windowsHide:true,encoding:'utf8'})
    assert.equal(shown.status,0,shown.stderr)
    await main.invoke('set_window_hold',{enabled:true})
    await until(()=>main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'),'首页搜索')
    await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value=${JSON.stringify(source.manifest.name)};input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
    await until(()=>main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).some(button=>button.textContent.includes(${JSON.stringify(source.manifest.name)})&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`),'开发模板搜索')
    await pause(100)
    await main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes(${JSON.stringify(source.manifest.name)})).click()`)
    const session=await until(async()=>(await main.invoke('get_sessions')).find(page=>page.session.id===source.manifest.id&&page.runtime.state==='ready'),'开发模板ready')
    const connection=await connectionFor(await until(async()=>(await discover()).find(target=>target.url.includes(session.session.token.slice(7))),'模板CDP'))
    return {session,connection}
  }
  const back=async()=>{await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()');await until(()=>main.evaluate('!!document.querySelector("[aria-label=搜索应用和插件]")'),'返回首页')}
  for(const kind of kinds) {
    const source=sources[kind]
    const choosing=main.invoke('choose_plugin',{kind:'directory'});void choosing.catch(()=>{})
    await until(()=>{const result=native('select-folder',['-DialogTitle','选择包含 bbar.json 的插件目录','-FolderPath',source.directory]);if(result.status===2)return false;assert.equal(result.status,0,result.stderr);return true},'开发目录选择')
    const preview=await choosing;assert.equal(preview.plugin.sourceType,'directory')
    await main.invoke('install_plugin',{token:preview.token,approvedPermissions:preview.plugin.permissions})
    const {session,connection}=await open(kind)
    await main.evaluate('document.querySelector("[aria-label=开发调试：暂停失焦隐藏与故障监测]").click()')
    await until(async()=>(await main.invoke('get_session',{token:session.session.token})).runtime.debugging,'显式调试状态')
    const devtools=await until(()=>{const result=native('devtools',['-SessionToken',session.session.token]);if(result.status===2)return false;assert.equal(result.status,0,result.stderr);return JSON.parse(result.stdout)},'真实本地DevTools窗口')
    await connection.send('Debugger.enable')
    let paused=false
    const listener=event=>{if(JSON.parse(event.data).method==='Debugger.paused')paused=true}
    connection.socket.addEventListener('message',listener)
    await connection.send('Debugger.pause')
    await until(()=>paused,'真实调试暂停')
    const began=Date.now();await pause(12000)
    const during=(await main.invoke('get_session',{token:session.session.token})).runtime
    assert.equal(during.state,'ready');assert.equal(during.debugging,true)
    await connection.send('Debugger.resume');await connection.send('Debugger.disable')
    connection.socket.removeEventListener('message',listener)
    const close=native('close-devtools',['-SessionToken',session.session.token]);assert.equal(close.status,0,close.stderr)
    await main.evaluate('document.querySelector("[aria-label=结束调试并恢复故障监测]").click()')
    await until(async()=>!(await main.invoke('get_session',{token:session.session.token})).runtime.debugging,'结束显式调试')
    assert.equal(await connection.evaluate('typeof bbar.getCapabilities'),'function')
    check(`${kind} 开发目录加载、本地DevTools、暂停12秒保留页面、继续与结束调试`,{session:session.session.token,devtools,pausedMilliseconds:Date.now()-began})
    if(kind==='text') {
      await connection.evaluate('document.querySelector("#input").value="unsaved conflict draft";document.querySelector("#title").value="test conflict"')
      await connection.evaluate('bbar.storage.set("other-page",{revisionChange:true})')
      await connection.evaluate('document.querySelector("#save").click()')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("另一页面修改")'),'文本冲突提示')
      assert.equal(await connection.evaluate('document.querySelector("#input").value'),'unsaved conflict draft')
      await connection.evaluate('document.querySelector("#refresh").click()')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("已刷新")'),'刷新存储')
      await connection.evaluate('document.querySelector("#save").click()')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("已保存")'),'冲突后主动保存')
      check('文本模板冲突保留编辑，刷新后主动保存成功（未调用剪贴板）')
    } else if(kind==='files') {
      await connection.evaluate('document.querySelector("#pick").click()');await cancelFile('选择交给插件处理的文件')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("已取消选择")'),'文件选择取消')
      const path=join(root,'template-file.txt');await writeFile(path,'template-file-content')
      await connection.evaluate('document.querySelector("#pick").click()');await selectFile('选择交给插件处理的文件',path)
      await until(()=>connection.evaluate('document.querySelector("#files").options.length===1'),'真实文件接收')
      await connection.evaluate('document.querySelector("#save").click()');await cancelFile('保存插件导出的文件')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("已取消保存")'),'文件保存取消')
      await connection.evaluate('document.querySelector("#release").click()')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("句柄已释放")'),'释放句柄')
      await connection.evaluate('document.querySelector("#read").click()')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("PERMISSION_DENIED")'),'失效句柄错误')
      check('文件模板选择/保存取消，以及释放后读取错误均由界面处理')
    } else if(kind==='http') {
      const send=async path=>{await connection.evaluate(`document.querySelector('#url').value=${JSON.stringify(`http://127.0.0.1:53331${path}`)};document.querySelector('#send').click()`)}
      for(const [path,expected] of [['/status','服务器返回错误状态'],['/redirect','收到重定向'],['/disconnect','NETWORK_ERROR'],['/slow','TIMEOUT']]) {
        await send(path)
        await until(()=>connection.evaluate(`document.querySelector('#status').textContent.includes(${JSON.stringify(expected)})`),`HTTP ${expected}`)
      }
      const previous=requests.length;await send('/slow')
      await until(()=>requests.length>previous,'取消前服务已收到请求')
      await connection.evaluate('document.querySelector("#cancel").click()')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("CANCELLED")'),'HTTP取消提示')
      await until(()=>requests.at(-1).closed&&!requests.at(-1).completed,'HTTP取消关闭服务端连接')
      await send('/')
      await until(()=>connection.evaluate('document.querySelector("#status").textContent.includes("请求完成")'),'HTTP重试成功')
      check('HTTP模板503/重定向/断开/超时/主动取消和重试成功',requests)
    } else {
      await connection.evaluate('document.querySelector("#start").click()')
      await until(()=>connection.evaluate('!!document.querySelector("#tasks button")'),'原生任务开始')
      await connection.evaluate('document.querySelector("#tasks button").click()')
      await until(()=>connection.evaluate('document.querySelector("#tasks").textContent.includes("cancelled")'),'原生任务协作取消')
      await connection.evaluate('document.querySelector("#stubborn").click()')
      await until(()=>connection.evaluate('!!document.querySelector("#tasks button")'),'忽略取消任务开始')
      await connection.evaluate('document.querySelector("#tasks button").click()')
      await until(()=>connection.evaluate('document.querySelector("#tasks").textContent.includes("已等待取消")'),'取消逾时说明')
      await connection.evaluate('document.querySelector("#stop").click()')
      await until(async()=>!(await main.invoke('get_native_status')).find(item=>item.id===source.manifest.id)?.running,'停止原生进程')
      check('原生模板协作取消、忽略取消逾时提示及界面停止')
    }
    connection.socket.close()
    await until(()=>connection.socket.readyState===WebSocket.CLOSED,'断开模板测试CDP连接')
    await back()
    await until(async()=>!(await discover()).some(target=>target.url.includes(session.session.token.slice(7))),'模板WebView已销毁')
    await openPluginManager(main)
    await until(()=>main.evaluate(`!!document.querySelector('[aria-label="卸载 ${source.manifest.name}"]')`),'卸载界面入口')
    await main.evaluate(`document.querySelector('[aria-label="卸载 ${source.manifest.name}"]').click()`)
    await until(()=>main.evaluate('!!document.querySelector("dialog[open] input[type=checkbox]")'),'卸载确认')
    await main.evaluate('document.querySelector("dialog[open] input[type=checkbox]").click()')
    await main.evaluate('document.querySelector("dialog[open] .modal-actions .danger").click()')
    await until(()=>main.evaluate('!document.querySelector("dialog[open]")'),'卸载后确认关闭')
    assert.equal((await main.invoke('get_snapshot')).plugins.some(item=>item.id===source.manifest.id),false)
    let leftover=(await main.invoke('get_data_overview')).find(item=>item.id===source.manifest.id)
    if(leftover) {
      assert.equal(leftover.installed,false)
      assert.ok(leftover.cachePresent||leftover.nativeDataPresent)
      await until(()=>main.evaluate('!!document.querySelector(".data-page")'),'卸载后残留数据入口')
      const warning=await main.evaluate('document.querySelector(".toast-message")?.textContent')
      report.checks.push({name:`${kind} 卸载已提交后的残留清理入口`,status:'passed',detail:{leftover,warning}})
      const clear=async()=>{
        await main.evaluate(`Array.from(document.querySelectorAll('.plugin-data-card')).find(card=>card.textContent.includes(${JSON.stringify(source.manifest.id)})).querySelector('button[title="选择清理范围"]').click()`)
        await until(()=>main.evaluate('!!document.querySelector("dialog[open] input[value=all]")'),'选择全部遗留清理')
        await main.evaluate('document.querySelector("dialog[open] input[value=all]").click();document.querySelector("dialog[open] .modal-actions .danger").click()')
        await until(()=>main.evaluate('!document.querySelector("dialog[open]")||(!document.querySelector("dialog[open] .danger").disabled&&!!document.querySelector("dialog[open] .plugin-inline-error"))'),'清理结果')
        leftover=(await main.invoke('get_data_overview')).find(item=>item.id===source.manifest.id)
        if(leftover) {
          const error=await main.evaluate('document.querySelector(".plugin-inline-error")?.textContent');assert.ok(error)
          report.checks.push({name:`${kind} 系统仍占用缓存时保留可重试项`,status:'observed',detail:{error}})
          await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.includes('取消')).click()`)
        }
        return !leftover
      }
      await until(clear,'从数据界面清理遗留目录',20000)
    }
    for(const path of [join(data,'webviews',source.manifest.id),join(data,'plugin-data',source.manifest.id)]) {
      await assert.rejects(access(path),error=>error.code==='ENOENT')
    }
    check(`${kind} 实际卸载并清除数据/缓存，已提交后的清理失败可从界面处理`)
    await back()
  }
  assert.equal((await main.invoke('get_sessions')).length,0)
  assert.equal((await main.invoke('get_native_status')).some(item=>item.running),false)
  report.passed=true
} catch(error) {
  report.passed=false;report.error=error.stack;console.error(error);process.exitCode=1
  if(main)try{await writeFile(join(root,'failure.txt'),await main.evaluate('document.body.innerText'));report.sessions=await main.invoke('get_sessions')}catch(captureError){report.captureError=captureError.message}
} finally {
  connections.forEach(connection=>connection.socket.close())
  server.closeAllConnections();await new Promise(resolve=>server.close(resolve))
  if(child.pid&&child.exitCode===null)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true})
  report.finishedAt=new Date().toISOString();await writeFile(join(root,'process.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n');console.log(`报告：${join(root,'report.json')}`)
}
