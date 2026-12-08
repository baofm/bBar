import assert from 'node:assert/strict'
import { mkdir,readFile,writeFile,cp,access } from 'node:fs/promises'
import { spawn,spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { resolve,join,toNamespacedPath } from 'node:path'
import { connect,targets,until,pause } from './lib/webview-test.mjs'

const buildRoot=resolve('debug-review/performance')
const build=JSON.parse(await readFile(join(buildRoot,'build.json'),'utf8'))
assert.equal(build.profile,'release')
assert.match(build.identifier,/^dev\.bbar\.perf\d+$/)
const executable=join(buildRoot,'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'),build.sha256)
const root=resolve(`artifacts/performance/run-${Date.now()}`)
const data=join(process.env.APPDATA,build.identifier)
try {await access(data);throw new Error('此性能构建已运行过；重新 performance:build 生成独立 identifier 后再测')}
catch(error){if(error.code!=='ENOENT')throw error}
await mkdir(root,{recursive:true});await mkdir(data,{recursive:true})
const plugin=join(root,'plugin')
await cp(resolve('tests/fixtures/window-probe'),plugin,{recursive:true})
const manifest=JSON.parse(await readFile(join(plugin,'bbar.json'),'utf8'))
manifest.permissions=['storage:plugin']
manifest.features[0].matches=[]
await writeFile(join(plugin,'bbar.json'),JSON.stringify(manifest))
await writeFile(join(plugin,'probe.js'),`window.paintMarks={ready:0,shows:[]};
const paint=action=>requestAnimationFrame(()=>requestAnimationFrame(action));
bbar.onEnter(()=>paint(()=>window.paintMarks.ready=Date.now()));
bbar.onShow(()=>{window.paintMarks.hidden=false;paint(()=>window.paintMarks.shows.push(Date.now()))});
bbar.onHide(()=>window.paintMarks.hidden=true);
`)
const db=new DatabaseSync(join(data,'bbar.db'))
db.exec('CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES(\'bundled-seeded\',\'1\');')
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id,JSON.stringify(manifest),plugin,1,'directory')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F11',launchAtLogin:false,hideOnBlur:false}))
db.close()
const environment=spawnSync('powershell.exe',['-NoProfile','-Command',"[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); $os=Get-CimInstance Win32_OperatingSystem; $cpu=Get-CimInstance Win32_Processor; $system=Get-CimInstance Win32_ComputerSystem; $edge=(Get-ChildItem -LiteralPath 'C:\\Program Files (x86)\\Microsoft\\EdgeWebView\\Application' -Directory | Where-Object Name -match '^\\d+\\.' | Sort-Object Name -Descending | Select-Object -First 1).Name; @{os=$os.Caption;version=$os.Version;cpu=$cpu.Name;memoryBytes=$system.TotalPhysicalMemory;webview2=$edge} | ConvertTo-Json -Compress"],{encoding:'utf8',windowsHide:true})
assert.equal(environment.status,0,environment.stderr)
const report={build,dataDir:data,environment:JSON.parse(environment.stdout.replace(/^\uFEFF/,'')),samples:[],warmSamples:[],definitions:{first:'宿主已启动；每次新建插件 WebView（无页面缓存），从搜索结果 click 之前到插件 onEnter 后第二帧。首轮 WebView 进程/磁盘缓存较冷，其余轮次系统缓存已热；不是100次宿主冷启动。',warm:'同一页面隐藏后，从 Windows SendInput 发出注册全局快捷键 Ctrl+Alt+Shift+F11 到插件 onShow 后第二帧；排除 PowerShell 启动时间。',clock:'各进程 Unix 毫秒时钟，保留原始起止；第二帧作为已提交首帧的近似，非光学屏幕扫描。',measurement:'Release 编译，仅此测试进程启用回环 CDP；不含 Debug。'}}
const child=spawn(executable,[],{windowsHide:true,env:{...process.env,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe']})
let output='';child.stdout.on('data',chunk=>output+=chunk);child.stderr.on('data',chunk=>output+=chunk)
const connections=[]
const discover=()=>targets([data,join(process.env.LOCALAPPDATA,build.identifier)])
const openConnection=async target=>{const value=await connect(target);connections.push(value);return value}
const summary=values=>{const sorted=[...values].sort((a,b)=>a-b);return {count:values.length,min:sorted[0],p50:sorted[Math.ceil(sorted.length*.5)-1],p95:sorted[Math.ceil(sorted.length*.95)-1],max:sorted.at(-1)}}
try {
  const main=await openConnection(await until(async()=>(await discover()).find(target=>target.type==='page'&&!target.url.includes('bbar-plugin')),'性能宿主'))
  await until(()=>main.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".boot-state")'),'主界面')
  const snapshot=await main.invoke('get_snapshot')
  assert.equal(toNamespacedPath(snapshot.dataDir).toLowerCase(),toNamespacedPath(data).toLowerCase())
  assert.equal(snapshot.version,build.version)
  assert.equal(snapshot.settings.shortcut,'Ctrl+Alt+Shift+F11')
  report.plugins=snapshot.plugins
  assert.ok(snapshot.commands.some(command=>command.title==='窗口验收编辑器'),'性能夹具必须注册可运行命令')
  report.scale=await main.evaluate('devicePixelRatio')
  let lastPage
  for(let index=0;index<100;index++) {
    await main.evaluate(`(()=>{const input=document.querySelector('.search-field input');input.value='window-probe';input.dispatchEvent(new Event('input',{bubbles:true}));})()`)
    await until(()=>main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).some(button=>button.textContent.includes('窗口验收编辑器')&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`),'性能搜索结果')
    const started=await main.evaluate(`(()=>{const button=Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes('窗口验收编辑器'));const started=Date.now();button.click();return started;})()`)
    const session=await until(async()=>(await main.invoke('get_sessions')).find(page=>page.runtime.state==='ready'),'新页面')
    const target=await until(async()=>(await discover()).find(target=>target.url.includes(session.session.token.slice(7))),'插件端点')
    const connection=await openConnection(target)
    const ended=await until(()=>connection.evaluate('window.paintMarks?.ready'),'首帧标记')
    assert.ok(ended>=started)
    report.samples.push({index:index+1,started,ended,durationMs:ended-started})
    if(index<99) {
      await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()')
      await until(async()=>(await main.invoke('get_sessions')).length===0,'返回后关闭页面')
      connection.socket.close()
    } else lastPage={session,connection}
    if((index+1)%20===0)console.log(`首次开页 ${index+1}/100`)
  }
  report.first=summary(report.samples.map(sample=>sample.durationMs))
  for(let index=0;index<100;index++) {
    await main.invoke('hide_window')
    await until(()=>lastPage.connection.evaluate('window.paintMarks.hidden===true'),'隐藏页面')
    await pause(150)
    const before=await lastPage.connection.evaluate('window.paintMarks.shows.length')
    const sent=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/performance-shortcut.ps1'),'-ProcessId',String(child.pid)],{windowsHide:true,encoding:'utf8'})
    assert.equal(sent.status,0,sent.stderr||sent.stdout)
    const started=Number(sent.stdout.trim())
    const ended=await until(()=>lastPage.connection.evaluate(`window.paintMarks.shows[${before}]`),'唤起首帧')
    assert.ok(ended>=started)
    report.warmSamples.push({index:index+1,started,ended,durationMs:ended-started})
    if((index+1)%20===0)console.log(`热唤起 ${index+1}/100`)
  }
  report.warm=summary(report.warmSamples.map(sample=>sample.durationMs))
  await main.invoke('session_action',{token:lastPage.session.session.token,action:'close'})
  assert.equal((await main.invoke('get_sessions')).length,0)
  report.budgets={firstP95Ms:600,warmP95Ms:150}
  report.passed=report.first.p95<=600&&report.warm.p95<=150
  if(!report.passed)process.exitCode=1
  console.log(JSON.stringify({first:report.first,warm:report.warm,passed:report.passed}))
} catch(error) {
  report.passed=false;report.error=error.stack;process.exitCode=1;console.error(error)
  if(connections.length) {
    try {
      report.sessionsAtFailure=await connections[0].invoke('get_sessions')
      await writeFile(join(root,'failure-page.txt'),await connections[0].evaluate('document.body.innerText'))
      const shot=await connections[0].send('Page.captureScreenshot',{format:'png'})
      await writeFile(join(root,'failure-page.png'),Buffer.from(shot.data,'base64'))
    } catch(captureError) {report.captureError=captureError.message}
  }
} finally {
  connections.forEach(connection=>connection.socket.close())
  if(child.pid&&child.exitCode===null)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true})
  report.finishedAt=new Date().toISOString()
  await writeFile(join(root,'process.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n')
  console.log(`性能报告：${join(root,'report.json')}`)
}
