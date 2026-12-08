import assert from 'node:assert/strict'
import {mkdir, readFile, writeFile, access} from 'node:fs/promises'
import {spawn, spawnSync} from 'node:child_process'
import {DatabaseSync} from 'node:sqlite'
import {createHash} from 'node:crypto'
import {resolve, join} from 'node:path'
import {connect, targets, until, pause} from './lib/webview-test.mjs'

const buildRoot = resolve(process.argv[2] || 'debug-review/performance')
const build = JSON.parse(await readFile(join(buildRoot, 'build.json'), 'utf8'))
assert.equal(build.profile, 'release')
assert.match(build.identifier, /^dev\.bbar\.perf\d+$/)
const executable = join(buildRoot, 'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const data = join(process.env.APPDATA, build.identifier)
await assert.rejects(access(data), {code:'ENOENT'})
const root = resolve(`artifacts/host-catalog/${Date.now()}`)
await mkdir(data, {recursive:true})
await mkdir(root, {recursive:true})
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL); CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL)')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({shortcut:'Ctrl+Alt+Shift+F10', hideOnBlur:false, launchAtLogin:false, superPanel:{masterEnabled:false}}))
for (let index=0; index<20; index++) {
  const id = `test.catalog.p${index}`, directory = join(root, id)
  await mkdir(directory)
  const manifest = {schemaVersion:2,id,name:`Catalog fixture ${index}`,version:'1.0.0',engines:{bbar:'>=0.2.0, <1.0.0',api:'2'},main:'index.html',icon:'icon.svg',permissions:['tools:register','schedule:manage'],features:[{code:'main',title:`Catalog ${index}`,instructions:[{id:'open',label:`Catalog ${index}`,trigger:{type:'command'}},...Array.from({length:5},(_,i)=>({id:`match${i}`,label:`Match ${i}`,trigger:{type:'regex',pattern:`^fixture-${index}-${i}-[a-z0-9]{1,32}$`}}))]}],tools:Array.from({length:5},(_,i)=>({name:`tool${i}`,title:`Tool ${i}`,description:'Catalog benchmark tool',commandId:`plugin:${id}:main:open`,inputSchema:{type:'object',properties:{value:{type:'string',pattern:'^[a-z0-9]+$'},options:{type:'array',items:{type:'integer',minimum:0}}},required:['value'],additionalProperties:false}}))}
  await writeFile(join(directory,'bbar.json'),JSON.stringify(manifest))
  await writeFile(join(directory,'index.html'),'<!doctype html><title>Catalog fixture</title>')
  await writeFile(join(directory,'icon.svg'),'<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="red"/></svg>')
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(id,JSON.stringify(manifest),directory,1,'directory')
}
db.close()
const report = {build,startedAt:new Date().toISOString(),scope:'20 plugins, 100 tool schemas, 100 regex instructions; 100 searches and 30 snapshots including IPC; manual application scan includes icon extraction and publication.',samples:{search:[],snapshot:[]}}
const child = spawn(executable,[],{windowsHide:true,env:{...process.env,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe']})
let output='',main
child.stdout.on('data',b=>output+=b);child.stderr.on('data',b=>output+=b)
const summary=values=>{const s=[...values].sort((a,b)=>a-b);return {count:s.length,p50:s[Math.ceil(s.length*.5)-1],p95:s[Math.ceil(s.length*.95)-1],max:s.at(-1)}}
try {
  main=await connect(await until(async()=>(await targets([data,join(process.env.LOCALAPPDATA,build.identifier)])).find(t=>t.url==='http://tauri.localhost/'),'catalog host',30000))
  await until(()=>main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'),'launcher')
  const snapshot=await main.invoke('get_snapshot')
  const fixtures=snapshot.plugins.filter(p=>p.id.startsWith('test.catalog.'))
  assert.equal(fixtures.length,20)
  assert.ok(fixtures.every(p=>!p.issue),JSON.stringify(fixtures.filter(p=>p.issue)))
  const start=performance.now()
  const scanned=await main.invoke('refresh_apps')
  report.fullAppScanMs=performance.now()-start
  report.apps=scanned.commands.filter(c=>c.kind==='app').length
  await pause(1000)
  report.samples=await main.evaluate(`(async()=>{const samples={search:[],snapshot:[]};for(let i=0;i<100;i++){const start=performance.now();const result=await window.__TAURI_INTERNALS__.invoke('search_commands',{query:i%2?'Catalog':'notepad'});samples.search.push(performance.now()-start);if(!i&& !result)throw new Error('Missing search results')}for(let i=0;i<30;i++){const start=performance.now();await window.__TAURI_INTERNALS__.invoke('get_snapshot');samples.snapshot.push(performance.now()-start)}return samples})()`)
  report.summary={search:summary(report.samples.search),snapshot:summary(report.samples.snapshot)}
  report.passed=true
} catch(error){report.passed=false;report.error=error.stack;process.exitCode=1}
finally {
  main?.socket.close()
  if(child.exitCode===null){const exited=new Promise(resolve=>child.once('exit',resolve));spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true});await exited}
  report.finishedAt=new Date().toISOString()
  await writeFile(join(root,'process.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n')
  console.log(JSON.stringify({root,passed:report.passed,summary:report.summary,fullAppScanMs:report.fullAppScanMs,apps:report.apps,error:report.error}))
}
