import assert from 'node:assert/strict'
import { access,mkdir,readFile,writeFile } from 'node:fs/promises'
import { spawn,spawnSync } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { arch,release } from 'node:os'
import { join,resolve } from 'node:path'
import { until,pause } from './lib/webview-test.mjs'

const build=JSON.parse(await readFile('debug-review/performance/build.json','utf8'))
assert.equal(build.profile,'release');assert.match(build.identifier,/^dev\.bbar\.perf\d+$/)
const executable=resolve('debug-review/performance/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'),build.sha256)
const root=resolve(`artifacts/idle-resources/run-${Date.now()}`)
const data=join(process.env.APPDATA,build.identifier)
const profile=join(process.env.LOCALAPPDATA,build.identifier)
for(const path of [data,profile])await assert.rejects(access(path),error=>error.code==='ENOENT','需要新建的隔离performance identifier，不能覆盖已存在的数据')
await mkdir(root,{recursive:true});await mkdir(data,{recursive:true})
const db=new DatabaseSync(join(data,'bbar.db'))
db.exec(`CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1');`)
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F11',hideOnBlur:true,launchAtLogin:false}));db.close()
const env={...process.env}
delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
delete env.BBAR_DATA_DIR
const report={build,dataDir:data,webviewProfile:profile,startedAt:new Date().toISOString(),environment:{platform:process.platform,architecture:arch(),osVersion:release()},definition:'隔离Release、全新浏览器配置、不启用CDP；无已安装/打开插件或helper，主启动器实际Esc隐藏并等待10秒后采样1分钟。包含宿主及全部子进程的工作集、私有内存、CPU和句柄；不是8小时稳定性或插件运行占用。'}
const child=spawn(executable,[],{windowsHide:true,env,stdio:['ignore','pipe','pipe']})
let output='',monitor
child.stdout.on('data',chunk=>output+=chunk);child.stderr.on('data',chunk=>output+=chunk)
const desktop=action=>{const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action',action,'-FunctionKey','11'],{windowsHide:true,encoding:'utf8'});assert.equal(result.status,0,result.stderr);return result.stdout}
const mainWindow=()=>[JSON.parse(desktop('list'))].flat().find(item=>item.Title==='bBar')
const summary=values=>{const sorted=[...values].sort((a,b)=>a-b);return {min:sorted[0],median:sorted[Math.floor(sorted.length/2)],max:sorted.at(-1)}}
try {
  await until(()=>mainWindow(),'实际Release主窗')
  desktop('show-main');await pause(2000)
  const window=mainWindow();assert.equal(window.Visible,true)
  const hidden=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-input-native.ps1'),'-ProcessId',String(child.pid),'-WindowHandle',String(window.Handle),'-Action','keys','-Keys','ESC'],{windowsHide:true,encoding:'utf8'})
  assert.equal(hidden.status,0,hidden.stderr)
  await until(()=>!mainWindow().Visible,'实际Esc隐藏主窗');await pause(10000)
  monitor=spawn('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/monitor-process-tree.ps1'),'-ProcessId',String(child.pid),'-OutputDirectory',join(root,'process-tree'),'-Minutes','1','-IntervalSeconds','5'],{windowsHide:true,stdio:['ignore','pipe','pipe']})
  let monitorOutput='';monitor.stdout.on('data',chunk=>monitorOutput+=chunk);monitor.stderr.on('data',chunk=>monitorOutput+=chunk)
  await until(()=>{assert.equal(child.exitCode,null,'测量期间宿主提前退出');return monitor.exitCode!==null},'1分钟整树采样',75000)
  assert.equal(monitor.exitCode,0,monitorOutput)
  await writeFile(join(root,'monitor.log'),monitorOutput)
  assert.equal(mainWindow().Visible,false,'隐藏驻留期间不主动弹窗')
  const samples=(await readFile(join(root,'process-tree/process-tree.jsonl'),'utf8')).trim().split('\n').map(line=>JSON.parse(line))
  assert.ok(samples.length>=10)
  assert.ok(samples.every(sample=>sample.processes.every(item=>item.name!=='helper')))
  const connection=new DatabaseSync(join(data,'bbar.db'))
  assert.equal(connection.prepare('SELECT COUNT(*) AS count FROM plugins').get().count,0);connection.close()
  report.samples=samples.length
  report.resources={processCount:summary(samples.map(item=>item.processCount)),workingSetBytes:summary(samples.map(item=>item.workingSetBytes)),privateBytes:summary(samples.map(item=>item.privateBytes)),handles:summary(samples.map(item=>item.handles)),cpuPercent:summary(samples.slice(1).map(item=>item.processes.reduce((sum,process)=>sum+(process.cpuPercent||0),0)))}
  report.optimizationGoal={workingSetBytes:200_000_000,met:report.resources.workingSetBytes.median<=200_000_000,criterion:'总设计空闲200 MB为优化目标；此字段单独报告，不将短测量视为长期稳定性通过。'}
  report.status='measured'
  console.log(JSON.stringify({resources:report.resources,optimizationGoal:report.optimizationGoal}))
} catch(error) {
  report.status='failed';report.error=error.stack;console.error(error);process.exitCode=1
} finally {
  if(monitor&&monitor.exitCode===null)monitor.kill()
  if(child.exitCode===null)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true})
  report.finishedAt=new Date().toISOString();await writeFile(join(root,'host.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n');console.log(`报告：${join(root,'report.json')}`)
}
