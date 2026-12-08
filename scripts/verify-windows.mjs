import { openPluginManager } from './lib/webview-test.mjs'
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { mkdir, readFile, writeFile, cp, readdir, access, appendFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { resolve, join, toNamespacedPath } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createHash } from 'node:crypto';

// Run only against a Debug build with an isolated application identifier.
const executable = resolve(process.argv[2] || 'debug-review/pf05/bbar-test.exe');
const executableSha256=createHash('sha256').update(await readFile(executable)).digest('hex');
let buildMetadata=null;
try { buildMetadata=JSON.parse(await readFile(join(resolve(executable,'..'),'build.json'),'utf8')); }
catch(error){if(error.code!=='ENOENT')throw error;}
const environmentResult=spawnSync('powershell.exe',['-NoProfile','-Command',"[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); $os=Get-CimInstance Win32_OperatingSystem; $edge=(Get-ChildItem -LiteralPath 'C:\\Program Files (x86)\\Microsoft\\EdgeWebView\\Application' -Directory -ErrorAction SilentlyContinue | Where-Object Name -match '^\\d+\\.' | Sort-Object Name -Descending | Select-Object -First 1).Name; [pscustomobject]@{os=$os.Caption;build=$os.Version;architecture=$os.OSArchitecture;webview2=$edge} | ConvertTo-Json -Compress"],{windowsHide:true,encoding:'utf8'});
if(environmentResult.status!==0)throw new Error(environmentResult.stderr);
const environment=JSON.parse(environmentResult.stdout.replace(/^\uFEFF/,''));
const commit=spawnSync('git',['rev-parse','HEAD'],{encoding:'utf8'}).stdout.trim();
const dirty=Boolean(spawnSync('git',['status','--porcelain'],{encoding:'utf8'}).stdout.trim());
let appVersion=null;
const root = resolve(`artifacts/pf05/run-${Date.now()}`);
const data = join(root, 'data');
const fixture = join(root, 'plugin');
const sourceFixture = join(root, 'source');
const migrationSpec = process.env.BBAR_TEST_MIGRATION === '1' ? {id:'test.bbar.migration',name:'迁移提交故障验收',query:'migration-probe',root:join(root,'migration')} : null;
const protocolSpecs = process.env.BBAR_TEST_PROTOCOL === '1' ? ['legacy','timeout','mismatch','minimal','ready','child'].map(mode=>({id:'test.bbar.protocol-'+mode,name:'原生协议 '+mode,query:'protocol-'+mode,root:join(root,'protocol-'+mode),mode})) : [];
const templatePackages=process.env.BBAR_TEST_PACKAGES ? resolve(process.env.BBAR_TEST_PACKAGES) : null;
const catalogSize=Number(process.env.BBAR_TEST_CATALOG || 0);
assert.ok(Number.isInteger(catalogSize)&&catalogSize>=0&&catalogSize<=100,'BBAR_TEST_CATALOG must be 0..100');
const catalogPackages=[];
const diagnosticsOnly=process.env.BBAR_TEST_DIAGNOSTICS==='1';
const desktopInputOnly=process.env.BBAR_TEST_DESKTOP_INPUT==='1';
const subInputFocusOnly=process.env.BBAR_TEST_SUB_INPUT_FOCUS==='1';
const explorerOnly=process.env.BBAR_TEST_EXPLORER==='1';
const legacyExampleOnly=process.env.BBAR_TEST_LEGACY_EXAMPLE==='1';
const soakMinutes=Number(process.env.BBAR_TEST_SOAK_MINUTES || 0);
const taskMinutes=Number(process.env.BBAR_TEST_TASK_MINUTES || Math.min(60,soakMinutes));
assert.ok(Number.isInteger(soakMinutes)&&soakMinutes>=0&&soakMinutes<=1440,'BBAR_TEST_SOAK_MINUTES must be 0..1440');
assert.ok(Number.isFinite(taskMinutes)&&taskMinutes>=0&&taskMinutes<=soakMinutes,'BBAR_TEST_TASK_MINUTES must be 0..SOAK_MINUTES');
const nativeTemplate=resolve(process.env.BBAR_NATIVE_TEMPLATE || 'artifacts/plugin-v1/templates/native');
const nativeSpecs = process.env.BBAR_TEST_NATIVE === '1'||soakMinutes ? [
  {id:'test.bbar.native-background',name:'原生后台验收',query:'native-background',background:true},
  {id:'test.bbar.native-foreground',name:'原生前台验收',query:'native-foreground',background:false},
] : [];
const cycles = Number(process.env.BBAR_TEST_CYCLES || 0);
assert.ok(Number.isInteger(cycles) && cycles >= 0 && cycles <= 500, 'BBAR_TEST_CYCLES must be 0..500');
await mkdir(data, { recursive: true });
await cp(resolve('tests/fixtures/window-probe'), fixture, { recursive: true });
await cp(fixture, sourceFixture, {recursive:true});
const manifest = JSON.parse(await readFile(join(fixture, 'bbar.json'), 'utf8'));
if(catalogSize) {
  const source=join(root,'catalog-source');
  await mkdir(join(source,'native'),{recursive:true});
  await writeFile(join(source,'index.html'),'<!doctype html><html><body>Installed but never opened</body></html>');
  await cp(resolve('src-tauri/target/debug/examples/native-protocol-probe.exe'),join(source,'native/helper.exe'));
  for(let index=1;index<=catalogSize;index++) {
    const id='test.bbar.catalog-'+String(index).padStart(3,'0');
    const record={...manifest,id,name:'批量安装验收 '+index,permissions:['native:run'],features:[{code:'test',title:'批量安装验收 '+index,commands:['catalog-'+index],matches:[]}],native:{executable:'native/helper.exe',platform:'windows-x86_64',background:true,protocolVersion:1}};
    await writeFile(join(source,'bbar.json'),JSON.stringify(record));
    const file=join(root,id+'.bbar');
    const packed=spawnSync(resolve('bbar-plugin-dev/target/debug/bbar-plugin.exe'),['pack',source,'--out',file],{windowsHide:true,encoding:'utf8'});
    if(packed.status!==0)throw new Error(packed.stderr||packed.stdout);
    catalogPackages.push({id,file});
    if(index%20===0)console.log('准备静态安装包 '+index+'/'+catalogSize);
  }
}
if (migrationSpec) {
  await cp(fixture,migrationSpec.root,{recursive:true});
  migrationSpec.manifest={...manifest,id:migrationSpec.id,name:migrationSpec.name,data:{version:1},features:[{...manifest.features[0],title:migrationSpec.name,commands:[migrationSpec.query]}]};
  await writeFile(join(migrationSpec.root,'bbar.json'),JSON.stringify(migrationSpec.manifest));
}
for (const spec of protocolSpecs) {
  await cp(fixture,spec.root,{recursive:true});
  spec.manifest={...manifest,id:spec.id,name:spec.name,permissions:['native:run','storage:plugin'],features:[{code:'probe',title:spec.name,commands:[spec.query],matches:[]}],native:{executable:'native/helper.exe',platform:'windows-x86_64',background:true,...(spec.mode==='legacy'?{}:{protocolVersion:1})}};
  await mkdir(join(spec.root,'native'),{recursive:true});
  await cp(resolve('src-tauri/target/debug/examples/native-protocol-probe.exe'),join(spec.root,'native/helper.exe'));
  await writeFile(join(spec.root,'bbar.json'),JSON.stringify(spec.manifest));
  await writeFile(join(spec.root,'probe-mode.txt'),spec.mode);
}
for (const spec of nativeSpecs) {
  spec.root=join(root,spec.query);
  await cp(join(nativeTemplate,'plugin'),spec.root,{recursive:true});
  spec.manifest=JSON.parse(await readFile(join(spec.root,'bbar.json'),'utf8'));
  Object.assign(spec.manifest,{id:spec.id,name:spec.name,features:[{code:'native',title:spec.name,commands:[spec.query],matches:[]}]});
  spec.manifest.native.background=spec.background;
  await mkdir(join(spec.root,'native'),{recursive:true});
  await cp(resolve(process.env.BBAR_NATIVE_HELPER || join(nativeTemplate,'native-src/target/release/bbar-native-template.exe')),join(spec.root,'native/helper.exe'));
  await writeFile(join(spec.root,'bbar.json'),JSON.stringify(spec.manifest));
}
const db = new DatabaseSync(join(data, 'bbar.db'));
db.exec(`CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);
CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);
CREATE TABLE plugin_development(plugin_id TEXT PRIMARY KEY,source_path TEXT NOT NULL);
INSERT INTO metadata VALUES('bundled-seeded','1');`);
if(!catalogSize) {
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), fixture, 1, 'directory');
  db.prepare('INSERT INTO plugin_development VALUES(?,?)').run(manifest.id,sourceFixture);
}
for (const spec of nativeSpecs) db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(spec.id,JSON.stringify(spec.manifest),spec.root,1,'package');
for (const spec of protocolSpecs) db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(spec.id,JSON.stringify(spec.manifest),spec.root,1,'package');
if (migrationSpec) {
  db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(migrationSpec.id,JSON.stringify(migrationSpec.manifest),migrationSpec.root,1,'package');
  db.exec('CREATE TABLE plugin_kv(plugin_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(plugin_id,key)); CREATE TABLE plugin_data_meta(plugin_id TEXT PRIMARY KEY,revision TEXT NOT NULL,data_version INTEGER NOT NULL);');
  db.prepare('INSERT INTO plugin_data_meta VALUES(?,?,?)').run(migrationSpec.id,'migration-fixture',0);
  db.prepare('INSERT INTO plugin_kv VALUES(?,?,?)').run(migrationSpec.id,'old','1');
}
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F12',launchAtLogin:false,hideOnBlur:true}));
db.close();

const server = createServer((_request, response) => { setTimeout(() => { response.setHeader('Content-Type', 'text/plain'); response.end('window-request-preserved'); }, 2000); });
await new Promise((resolve, reject) => { server.once('error', reject); server.listen(53349, '127.0.0.1', resolve); });
const templateServer=templatePackages ? createServer((_request,response)=>{response.setHeader('Content-Type','application/json');response.end(JSON.stringify({source:'installed-template-test'}));}) : null;
if(templateServer)await new Promise((resolve,reject)=>{templateServer.once('error',reject);templateServer.listen(53331,'127.0.0.1',resolve);});
const child = spawn(executable, [], { windowsHide: true, env: {...process.env, BBAR_DATA_DIR:data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'}, stdio:['ignore','pipe','pipe'] });
let output = '';
child.stdout.on('data', chunk => { output += chunk; });
child.stderr.on('data', chunk => { output += chunk; });
const connections = [];
const checks = [];
let hostKilled = false;
const cleanupNativePids = [];
let processMonitor;
let explorerFolder;
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
async function until(action, description, timeout = 15000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    const result = await action();
    if (result) return result;
    await pause(80);
  }
  throw new Error(`超时：${description}`);
}
async function portFiles(directory, depth = 0) {
  if (depth > 6) return [];
  let entries;
  try { entries = await readdir(directory, {withFileTypes:true}); } catch (error) { if (error.code === 'ENOENT') return []; throw error; }
  const result = [];
  for (const entry of entries) {
    if (entry.name === 'DevToolsActivePort') result.push(join(directory, entry.name));
    else if (entry.isDirectory()) result.push(...await portFiles(join(directory, entry.name), depth + 1));
  }
  return result;
}
async function targets() {
  const files = [...await portFiles(data), ...await portFiles(join(process.env.LOCALAPPDATA, buildMetadata?.identifier ?? 'dev.bbar.pf05-test'))];
  const result = [];
  for (const file of files) {
    const port = Number((await readFile(file, 'utf8')).split('\n')[0]);
    if (!port) continue;
    try { result.push(...await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()); }
    catch (error) { if (error.cause?.code !== 'ECONNREFUSED') throw error; }
  }
  return result;
}
async function connect(target) {
  const socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { socket.addEventListener('open', resolve, {once:true}); socket.addEventListener('error', reject, {once:true}); });
  let serial = 0;
  const pending = new Map();
  socket.addEventListener('message', event => {
    const value = JSON.parse(event.data);
    if (!value.id) return;
    const request = pending.get(value.id);
    if (!request) return;
    pending.delete(value.id);
    clearTimeout(request.timer);
    value.error ? request.reject(new Error(value.error.message)) : request.resolve(value.result);
  });
  const send = (method, params = {}, timeout = 20000) => new Promise((resolve, reject) => {
    const id = ++serial;
    const timer = setTimeout(() => { pending.delete(id); reject(new Error(`CDP 超时：${method}`)); }, timeout);
    pending.set(id, {resolve,reject,timer}); socket.send(JSON.stringify({id,method,params}));
  });
  const evaluate = async (expression, timeout = 20000) => {
    const result = await send('Runtime.evaluate', {expression, awaitPromise:true, returnByValue:true}, timeout);
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.exception?.value || result.exceptionDetails.text);
    return result.result.value;
  };
  const invoke = (command, args = {}) => evaluate(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)},${JSON.stringify(args)})`);
  const connection = {socket,send,evaluate,invoke,target}; connections.push(connection); return connection;
}
const check = (name, detail) => { checks.push({name,status:'passed',detail}); console.log(`PASS ${name}`); };
function showMain() {
  const result = spawnSync('powershell.exe', ['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action','show-main'], {windowsHide:true,encoding:'utf8'});
  if (result.status !== 0) throw new Error(result.stderr || result.stdout);
}
function detachShortcut() {
  const result = spawnSync('powershell.exe', ['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action','ctrl-d'], {windowsHide:true,encoding:'utf8'});
  if (result.status !== 0) throw new Error(result.stderr || result.stdout);
}
function nativeWindows() {
  const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action','list'],{windowsHide:true,encoding:'utf8'});
  if(result.status!==0)throw new Error(result.stderr||result.stdout);
  return [JSON.parse(result.stdout)].flat();
}
function mainWindowState() { return nativeWindows().find(window=>window.Title==='bBar'); }
function desktopInput(handle,action,parameters={}) {
  const args=['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-input-native.ps1'),'-ProcessId',String(child.pid),'-WindowHandle',String(handle),'-Action',action];
  for(const [key,value] of Object.entries(parameters))args.push('-'+key,String(value));
  const result=spawnSync('powershell.exe',args,{windowsHide:true,encoding:'utf8'});
  if(result.status!==0)throw new Error(result.stderr||result.stdout);
  return result.stdout.trim()?JSON.parse(result.stdout):null;
}
function explorerAction(action,parameters={}) {
  const args=['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-explorer-drag.ps1'),'-Folder',explorerFolder,'-Action',action];
  for(const [key,value] of Object.entries(parameters))args.push('-'+key,String(value));
  const result=spawnSync('powershell.exe',args,{windowsHide:true,encoding:'utf8'});
  if(result.status!==0)throw new Error(result.stderr||result.stdout);
  return result.stdout.trim()?JSON.parse(result.stdout):null;
}
async function selectFile(title, path) {
  return until(() => {
    const result = spawnSync('powershell.exe', ['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action','select-file','-DialogTitle',title,'-FilePath',path], {windowsHide:true,encoding:'utf8'});
    if (result.status === 2) return false;
    if (result.status !== 0) throw new Error(result.stderr + '\n' + result.stdout);
    return true;
  }, '操作隔离进程文件对话框');
}
function dataVersion(version) {
  const connection = new DatabaseSync(join(data,'bbar.db'));
  try { connection.prepare('UPDATE plugin_data_meta SET data_version=? WHERE plugin_id=?').run(version,manifest.id); }
  finally { connection.close(); }
}
async function exists(path) { try { await access(path); return true; } catch (error) { if(error.code === 'ENOENT') return false; throw error; } }
function storedValue(key,id=manifest.id) {
  const connection = new DatabaseSync(join(data,'bbar.db'));
  try { return JSON.parse(connection.prepare('SELECT value FROM plugin_kv WHERE plugin_id=? AND key=?').get(id,key).value); }
  finally { connection.close(); }
}
function processAlive(pid) { try { process.kill(pid,0); return true; } catch(error) { if(error.code==='ESRCH') return false; throw error; } }
try {
  await until(async () => (await targets()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')), '主窗口调试端点');
  const main = await connect((await targets()).find(target => target.type === 'page' && !target.url.includes('bbar-plugin')));
  await until(() => main.evaluate('!!document.querySelector(".search-field input") && !document.querySelector(".boot-state")'), '主界面加载');
  const snapshot = await main.invoke('get_snapshot');
  appVersion=snapshot.version;
  assert.equal(toNamespacedPath(snapshot.dataDir).toLowerCase(), toNamespacedPath(data).toLowerCase());
  assert.equal(snapshot.plugins.length, (catalogSize?0:1) + nativeSpecs.length + protocolSpecs.length + (migrationSpec ? 1 : 0));
  await main.invoke('set_window_hold', {enabled:true});
  async function openPage(query = 'window-probe', title = '窗口验收编辑器', probe = true, waitReady = true) {
    showMain();
    const before = (await main.invoke('get_sessions')).map(page => page.session.token);
    await main.evaluate(`(() => {const input=document.querySelector('.search-field input');input.value=${JSON.stringify(query)};input.dispatchEvent(new Event('input',{bubbles:true}));})()`);
    await until(() => main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).some(button=>button.textContent.includes(${JSON.stringify(title)})&&!button.disabled&&button.getAttribute('aria-disabled')!=='true')`), '搜索插件');
    await main.evaluate(`Array.from(document.querySelectorAll('.command-activate')).find(button=>button.textContent.includes(${JSON.stringify(title)})).click()`);
    const page = await until(async () => (await main.invoke('get_sessions')).find(page => !before.includes(page.session.token) && (!waitReady || page.runtime.state === 'ready')), '插件页面就绪');
    const target = await until(async () => (await targets()).find(target => target.url.includes(page.session.token.slice(7))), '插件调试端点');
    const connection = await connect(target);
    await until(() => connection.evaluate(probe ? '!!window.windowProbe' : '!!window.bbar'), '验收脚本');
    return {page, connection};
  }
  if(soakMinutes) {
    const spec=nativeSpecs[0];
    const page=await openPage(spec.query,spec.name,false);
    await page.connection.evaluate('bbar.native.request("echo",{soak:true})');
    const native=(await main.invoke('get_native_status')).find(process=>process.id===spec.id);
    await main.invoke('hide_window');
    await until(()=>!mainWindowState().Visible,'长测宿主隐藏驻留');
    const measurement=join(root,'process-tree');
    const sampleInterval=soakMinutes<10?5:60;
    processMonitor=spawn('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/monitor-process-tree.ps1'),'-ProcessId',String(child.pid),'-OutputDirectory',measurement,'-Minutes',String(soakMinutes),'-IntervalSeconds',String(sampleInterval)],{windowsHide:true,stdio:['ignore','pipe','pipe']});
    let monitorOutput='';processMonitor.stdout.on('data',chunk=>{monitorOutput+=chunk;});processMonitor.stderr.on('data',chunk=>{monitorOutput+=chunk;});
    const began=Date.now();const taskDeadline=began+taskMinutes*60000;const deadline=began+soakMinutes*60000;
    let nextSummary=began+10*60000;let rounds=0;let completed=0;let cancelled=0;
    const audit=join(root,'task-rounds.jsonl');
    console.log('长测启动：隐藏驻留 '+soakMinutes+' 分钟，任务循环 '+taskMinutes+' 分钟；PID '+child.pid);
    while(Date.now()<taskDeadline) {
      assert.equal(child.exitCode,null,'长测宿主提前退出');
      assert.equal(processMonitor.exitCode,null,'采样脚本提前退出');
      const cancelling=rounds%2===1;
      const startedAt=new Date().toISOString();
      const task=await page.connection.evaluate('bbar.native.tasks.start("count",{steps:20})');
      if(cancelling) { await pause(180);await page.connection.evaluate(`bbar.native.tasks.cancel(${JSON.stringify(task.id)})`); }
      const terminal=await until(async()=>{const tasks=await page.connection.evaluate('bbar.native.tasks.list()');const current=tasks.find(item=>item.id===task.id);return current&&['completed','cancelled','failed'].includes(current.state)&&current;},'长测任务到达终态',8000);
      assert.equal(terminal.state,cancelling?'cancelled':'completed');
      assert.equal(terminal.generation,native.generation);
      rounds++;if(cancelling)cancelled++;else completed++;
      await appendFile(audit,JSON.stringify({round:rounds,startedAt,finishedAt:new Date().toISOString(),expected:cancelling?'cancelled':'completed',id:task.id,generation:terminal.generation,state:terminal.state,revision:terminal.revision})+'\n');
      if(Date.now()>=nextSummary) {console.log('长测任务阶段：已完成 '+completed+' / 已取消 '+cancelled+'，经过 '+Math.floor((Date.now()-began)/60000)+' 分钟');nextSummary=Date.now()+10*60000;}
    }
    assert.equal((await page.connection.evaluate('bbar.native.tasks.list()')).some(task=>['running','cancelling'].includes(task.state)),false);
    console.log('长测任务阶段结束：完成 '+completed+' / 取消 '+cancelled+'；转入空闲驻留。');
    while(Date.now()<deadline) {
      await pause(Math.min(30000,deadline-Date.now()));
      assert.equal(child.exitCode,null,'空闲驻留宿主提前退出');
      assert.equal((await main.invoke('get_session',{token:page.page.session.token})).runtime.state,'ready');
      const current=(await main.invoke('get_native_status')).find(process=>process.id===spec.id);
      assert.equal(current.running,true);assert.equal(current.generation,native.generation);
      if(Date.now()>=nextSummary) {console.log('长测空闲阶段：已驻留 '+Math.floor((Date.now()-began)/60000)+' 分钟');nextSummary=Date.now()+10*60000;}
    }
    assert.equal(mainWindowState().Visible,false,'长测驻留不主动弹出主窗');
    showMain();
    await until(async()=>(await main.invoke('get_session',{token:page.page.session.token})).visible,'长测结束真实快捷键唤起原会话');
    assert.equal((await main.invoke('get_session',{token:page.page.session.token})).runtime.state,'ready');
    await main.invoke('session_action',{token:page.page.session.token,action:'close'});
    await main.invoke('stop_plugin_native',{id:spec.id});
    await until(()=>!processAlive(native.pid),'长测结束回收后台');
    assert.equal((await main.invoke('get_sessions')).length,0);
    assert.equal((await main.invoke('get_native_status')).some(process=>process.running),false);
    await until(()=>processMonitor.exitCode!==null,'整树采样完成',70000);
    assert.equal(processMonitor.exitCode,0,monitorOutput);
    await writeFile(join(root,'monitor.log'),monitorOutput);
    const measured=JSON.parse(await readFile(join(measurement,'report.json'),'utf8'));
    assert.equal(measured.endedEarly,false);assert.ok(measured.samples>=1);
    const samples=(await readFile(join(measurement,'process-tree.jsonl'),'utf8')).trim().split('\n').map(line=>JSON.parse(line));
    const taskRounds=rounds?(await readFile(audit,'utf8')).trim().split('\n').map(line=>JSON.parse(line)):[];
    const largestGap=times=>times.slice(1).reduce((largest,time,index)=>Math.max(largest,(time-times[index])/1000),0);
    const sampleGap=largestGap([began,...samples.map(sample=>Date.parse(sample.time)),Date.now()]);
    const taskGap=largestGap([began,...taskRounds.flatMap(round=>[Date.parse(round.startedAt),Date.parse(round.finishedAt)])]);
    const coverage={sampling:{intervalSeconds:sampleInterval,minimumSamples:Math.max(1,Math.floor(soakMinutes*60/(sampleInterval+5))),samples:samples.length,maximumGapSeconds:sampleGap,allowedGapSeconds:sampleInterval*2+15},tasks:{minimumRounds:Math.ceil(taskMinutes*60/8),rounds:taskRounds.length,maximumGapSeconds:taskGap,allowedGapSeconds:15}};
    coverage.passed=coverage.sampling.samples>=coverage.sampling.minimumSamples&&sampleGap<=coverage.sampling.allowedGapSeconds&&coverage.tasks.rounds>=coverage.tasks.minimumRounds&&taskGap<=coverage.tasks.allowedGapSeconds;
    const summary={residency:'hidden; resumed through registered test shortcut before cleanup',requestedMinutes:soakMinutes,taskMinutes,elapsedMinutes:(Date.now()-began)/60000,rounds,completed,cancelled,sampling:measured,coverage,fullDuration:soakMinutes>=480&&taskMinutes>=60&&coverage.passed};
    await writeFile(join(root,'soak-summary.json'),JSON.stringify(summary,null,2));
    assert.equal(coverage.passed,true,'采样或任务循环覆盖不足，可能发生了长时间中断/挂起，不能满足驻留验收');
    check(summary.fullDuration?'8小时驻留与至少1小时任务循环完成，进程资源最终回收':'长测入口短时验证完成，不能替代8小时驻留验收',summary);
  } else if(legacyExampleOnly) {
    const source=resolve('tests/fixtures/development-probe');
    const record=JSON.parse(await readFile(join(source,'bbar.json'),'utf8'));
    const packagePath=join(root,'legacy-api-probe.bbar');
    const packed=spawnSync(resolve('bbar-plugin-dev/target/debug/bbar-plugin.exe'),['pack',source,'--out',packagePath],{windowsHide:true,encoding:'utf8'});
    if(packed.status!==0)throw new Error(packed.stderr||packed.stdout);
    const choosing=main.invoke('choose_plugin',{kind:'package'});void choosing.catch(()=>{});
    await selectFile('安装 bBar 插件',packagePath);
    const inspection=await choosing;assert.equal(inspection.plugin.id,record.id);
    await main.invoke('install_plugin',{token:inspection.token,approvedPermissions:inspection.plugin.permissions});
    const first=await openPage('dev-probe','开发调试验收',false);
    await first.connection.evaluate('document.querySelector("#save").click()');
    await until(()=>first.connection.evaluate('bbar.storage.get("saved").then(value=>value==="persisted-through-reload")'),'API 1 保存数据');
    await first.connection.evaluate('setTimeout(()=>bbar.back(),20);void 0');
    await until(async()=>(await main.invoke('get_sessions')).length===0&&await main.evaluate('!!document.querySelector(".launcher-content")'),'API 1 返回主搜索');
    const second=await openPage('dev-probe','开发调试验收',false);
    await until(()=>second.connection.evaluate('document.querySelector("#state").textContent.includes("persisted-through-reload")'),'API 1 重开恢复存储');
    assert.equal((await main.invoke('get_session',{token:second.page.session.token})).runtime.state,'ready');
    await second.connection.evaluate('bbar.storage.remove("saved")');
    assert.equal(await second.connection.evaluate('bbar.storage.get("saved")'),null);
    const screenshot=await second.connection.send('Page.captureScreenshot',{format:'png'});
    await writeFile(join(root,'legacy-api-probe.png'),Buffer.from(screenshot.data,'base64'));
    await second.connection.evaluate('setTimeout(()=>bbar.back(),20);void 0');
    await until(async()=>(await main.invoke('get_sessions')).length===0,'API 1 页面回收');
    check('API 1 测试页打包安装、存储写入、重开恢复、删除与SDK返回兼容',{pluginId:record.id,version:record.version});
  } else if(subInputFocusOnly) {
    const page=await openPage();
    const token=page.page.session.token;
    async function verifySubInputFocus(host,hwnd,name) {
      const inputState=()=>host.evaluate('(()=>{const input=document.querySelector(".search-field input");return {documentFocused:document.hasFocus(),inputFocused:document.activeElement===input,value:input?.value,start:input?.selectionStart,end:input?.selectionEnd,caret:getComputedStyle(input).caretColor}})()');
      async function focusContent() {
        await main.invoke('session_action',{token,action:'focus'});
        await page.connection.evaluate('document.querySelector("#draft").focus()');
        await until(()=>page.connection.evaluate('document.hasFocus()&&document.activeElement.id==="draft"'),'插件内容获得原生焦点');
      }
      await focusContent();
      await page.connection.evaluate('bbar.configureSubInput({visible:false})');
      await until(()=>host.evaluate('!document.querySelector(".search-field input")'),'隐藏子输入');
      await page.connection.evaluate('bbar.setSubInput("focus-probe")');
      await page.connection.evaluate('bbar.configureSubInput({visible:true,focus:true})');
      await until(()=>host.evaluate('document.activeElement===document.querySelector(".search-field input")'),'子输入恢复DOM焦点');
      const restored=await inputState();
      await writeFile(join(root,name+'-focus.json'),JSON.stringify(restored,null,2));
      assert.equal(restored.documentFocused,true,'输入框所在 WebView 必须获得实际焦点，才能显示光标');
      assert.equal(restored.value,'focus-probe');
      assert.equal(restored.start,restored.end,'恢复焦点不能意外全选查询');
      assert.notEqual(restored.caret,'rgba(0, 0, 0, 0)');
      const inputMethod=desktopInput(hwnd,'status');
      desktopInput(hwnd,'ime-mode',{OpenStatus:0});
      try {
        await host.evaluate('(()=>{const input=document.querySelector(".search-field input");input.setSelectionRange(input.value.length,input.value.length)})()');
        desktopInput(hwnd,'keys',{Keys:'X'});
        await until(()=>page.connection.evaluate('window.windowProbe.inputs.includes("focus-probex")'),'真实键盘文字输入插件子输入');
        for(let frame=0;frame<3;frame++) {
          desktopInput(hwnd,'screenshot',{OutputPath:join(root,`${name}-caret-${frame}.png`)});
          await pause(120);
        }
        await focusContent();
        await page.connection.evaluate('bbar.focusSubInput()');
        await until(async()=>{const value=await inputState();return value.documentFocused&&value.inputFocused},'显式focusSubInput切换原生焦点');
        await focusContent();
        await page.connection.evaluate('bbar.selectSubInput()');
        await until(async()=>{const value=await inputState();return value.documentFocused&&value.start===0&&value.end===value.value.length},'selectSubInput实际聚焦并全选');
        desktopInput(hwnd,'keys',{Keys:'Y'});
        await until(()=>page.connection.evaluate('window.windowProbe.inputs.includes("y")'),'真实输入替换全选文字');
        await page.connection.evaluate('bbar.blurSubInput()');
        await until(()=>host.evaluate('document.activeElement!==document.querySelector(".search-field input")'),'blurSubInput移除输入框焦点');
        await focusContent();
        await page.connection.evaluate('bbar.blurSubInput()');
        assert.equal(await page.connection.evaluate('document.hasFocus()'),true,'blur不能抢走插件内容焦点');
      } finally { desktopInput(hwnd,'ime-mode',{OpenStatus:inputMethod.imeOpen,Conversion:inputMethod.conversion}); }
      check(`${name}：子输入恢复后实际聚焦、显示光标、接收真实文字，focus/select/blur行为正确`,restored);
    }
    await verifySubInputFocus(main,mainWindowState().Handle,'sub-input-main');
    const previousHandles=nativeWindows().map(window=>window.Handle);
    await main.invoke('detach_session',{token});
    const detachedWindow=await until(()=>nativeWindows().find(window=>!previousHandles.includes(window.Handle)&&window.Title.includes(manifest.name)),'独立原生窗口');
    const shell=await connect(await until(async()=>(await targets()).find(target=>target.url.includes('window=plugin')),'独立可信输入区'));
    await until(()=>shell.evaluate('!!document.querySelector(".search-field input")'),'独立输入区就绪');
    await verifySubInputFocus(shell,detachedWindow.Handle,'sub-input-detached');
    await main.invoke('session_action',{token,action:'close'});
  } else if(desktopInputOnly) {
    const page=await openPage();
    async function verifyIme(host,page,hwnd,name,keys,expected) {
      await main.invoke('session_action',{token:page.page.session.token,action:'focus'});
      await main.invoke('set_session_input',{token:page.page.session.token,value:''});
      const position=await host.evaluate('(()=>{const rect=document.querySelector(".search-field input").getBoundingClientRect();return {X:rect.left+rect.width/2,Y:rect.top+rect.height/2};})()');
      desktopInput(hwnd,'click',position);
      await host.evaluate('window.imeAudit=[];for(const type of ["compositionstart","compositionupdate","compositionend","keydown","input"])document.querySelector(".search-field input").addEventListener(type,event=>window.imeAudit.push({type:event.type,trusted:event.isTrusted,composing:event.isComposing,key:event.key,data:event.data,value:event.target.value}));void 0');
      const inputMethod=desktopInput(hwnd,'status');
      inputMethod.activated=desktopInput(hwnd,'ime-mode');
      try {
        await page.connection.evaluate('window.windowProbe.inputs=[];void 0');
        desktopInput(hwnd,'keys',{Keys:keys});
        await pause(200);
        const composing=await host.evaluate('({events:window.imeAudit,value:document.querySelector(".search-field input").value})');
        await writeFile(join(root,name+'-composing.json'),JSON.stringify({inputMethod,...composing},null,2));
        desktopInput(hwnd,'screenshot',{OutputPath:join(root,name+'-candidates.png')});
        assert.ok(composing.events.some(event=>event.type==='compositionstart'&&event.trusted),'真实输入必须经过中文 IME composition');
        assert.equal((await page.connection.evaluate('window.windowProbe.inputs')).length,0,'拼音组合中不能发送子输入');
        desktopInput(hwnd,'keys',{Keys:'SPACE'});
        await until(()=>page.connection.evaluate(`window.windowProbe.inputs.includes(${JSON.stringify(expected)})`),'中文组合完成后发送完整输入');
        const finished=await host.evaluate('window.imeAudit');
        await writeFile(join(root,name+'-committed.json'),JSON.stringify(finished,null,2));
        assert.ok(finished.some(event=>event.type==='compositionupdate'&&event.trusted&&event.data===expected));
        assert.ok(finished.some(event=>event.type==='compositionend'&&event.data===expected));
        desktopInput(hwnd,'keys',{Keys:'N,I'});
        desktopInput(hwnd,'keys',{Keys:'ESC'});
        assert.equal((await main.invoke('get_session',{token:page.page.session.token})).runtime.state,'ready');
        assert.equal(await host.evaluate('document.querySelector(".search-field input").value'),expected);
        desktopInput(hwnd,'keys',{Keys:'TAB'});
        assert.equal(await host.evaluate('document.activeElement.tagName'),'BUTTON');
      } finally { desktopInput(hwnd,'ime-mode',{OpenStatus:inputMethod.imeOpen,Conversion:inputMethod.conversion}); }
    }
    await verifyIme(main,page,mainWindowState().Handle,'ime-main','N,I,H,A,O','你好');
    check('真实微软拼音组合期间不发送拼音，提交后按会话发送中文，Esc取消组合保留页面');
    const previousHandles=nativeWindows().map(window=>window.Handle);
    const identity=await page.connection.evaluate('window.windowProbe.identity');
    await main.invoke('detach_session',{token:page.page.session.token});
    const detachedWindow=await until(()=>nativeWindows().find(window=>!previousHandles.includes(window.Handle)&&window.Title.includes(manifest.name)),'独立原生窗口');
    const shell=await connect(await until(async()=>(await targets()).find(target=>target.url.includes('window=plugin')),'独立可信输入区'));
    await until(()=>shell.evaluate('!!document.querySelector(".search-field input")&&!document.querySelector(".search-field input").disabled'),'独立输入区就绪');
    const other=await openPage();
    const otherInput=await other.connection.evaluate('window.windowProbe.inputs');
    await verifyIme(shell,page,detachedWindow.Handle,'ime-detached','S,H,I,J,I,E','世界');
    assert.deepEqual(await other.connection.evaluate('window.windowProbe.inputs'),otherInput);
    assert.equal(await page.connection.evaluate('window.windowProbe.identity'),identity);
    await main.invoke('session_action',{token:page.page.session.token,action:'focus'});
    await page.connection.evaluate('document.querySelector("#draft").focus()');
    desktopInput(detachedWindow.Handle,'keys',{Keys:'ESC'});
    assert.equal((await main.invoke('get_sessions')).length,2);
    check('独立窗口真实中文子输入只进入原会话，Tab可到达操作按钮，插件内容Esc不关闭窗口');
    const draftPosition=await page.connection.evaluate('(()=>{const rect=document.querySelector("#draft").getBoundingClientRect();return {X:rect.left+rect.width/2,Y:64+rect.top+rect.height/2};})()');
    desktopInput(detachedWindow.Handle,'click',draftPosition);
    await page.connection.evaluate('window.draftImeAudit=[];for(const type of ["compositionstart","compositionupdate","compositionend","input"])document.querySelector("#draft").addEventListener(type,event=>window.draftImeAudit.push({type:event.type,trusted:event.isTrusted,composing:event.isComposing,data:event.data,value:event.target.value}));void 0');
    const draftMode=desktopInput(detachedWindow.Handle,'status');
    const subInputs=await page.connection.evaluate('window.windowProbe.inputs');
    desktopInput(detachedWindow.Handle,'ime-mode');
    try {
      desktopInput(detachedWindow.Handle,'keys',{Keys:'Z,H,O,N,G,W,E,N'});
      const composing=await page.connection.evaluate('window.draftImeAudit');
      assert.ok(composing.some(event=>event.type==='compositionstart'&&event.trusted));
      desktopInput(detachedWindow.Handle,'screenshot',{OutputPath:join(root,'ime-reparented-draft-candidates.png')});
      desktopInput(detachedWindow.Handle,'keys',{Keys:'SPACE'});
      await until(()=>page.connection.evaluate('document.querySelector("#draft").value==="中文"'),'迁移后的原插件WebView中文提交');
      const events=await page.connection.evaluate('window.draftImeAudit');
      assert.ok(events.some(event=>event.type==='compositionupdate'&&event.trusted&&event.data==='中文'));
      await writeFile(join(root,'ime-reparented-draft.json'),JSON.stringify({token:page.page.session.token,identity,inputMethod:draftMode,events},null,2));
      desktopInput(detachedWindow.Handle,'screenshot',{OutputPath:join(root,'ime-reparented-draft.png')});
    } finally { desktopInput(detachedWindow.Handle,'ime-mode',{OpenStatus:draftMode.imeOpen,Conversion:draftMode.conversion}); }
    await main.invoke('session_action',{token:other.page.session.token,action:'focus'});
    await pause(150);
    assert.equal(await page.connection.evaluate('document.querySelector("#draft").value'),'中文');
    assert.equal(await page.connection.evaluate('window.windowProbe.identity'),identity);
    assert.deepEqual(await page.connection.evaluate('window.windowProbe.inputs'),subInputs);
    assert.deepEqual(await other.connection.evaluate('window.windowProbe.inputs'),otherInput);
    check('reparent迁移后的原插件文本区能真实中文组合/提交，切换窗口后保留草稿、原token与DOM');
    await main.invoke('session_action',{token:page.page.session.token,action:'close'});
    await main.invoke('session_action',{token:other.page.session.token,action:'close'});
  } else if(explorerOnly) {
    explorerFolder=join(root,'explorer-fixture');
    await mkdir(explorerFolder);
    await writeFile(join(explorerFolder,'first-drag.txt'),'first-native-explorer-file');
    await writeFile(join(explorerFolder,'second-drag.txt'),'second-native-explorer-file');
    const evidence=[];
    const first=await openPage();
    await main.invoke('set_window_hold',{enabled:true});
    evidence.push(explorerAction('open'));
    assert.equal(mainWindowState().Visible,true,'切到Explorer时主窗保持可见');
    evidence.push(explorerAction('drag',{ProcessId:child.pid,WindowHandle:mainWindowState().Handle,FileName:'first-drag.txt'}));
    await until(()=>first.connection.evaluate('window.windowProbe.handles.length===1'),'真实Explorer拖入附着页');
    const firstFile=await first.connection.evaluate('window.windowProbe.handles[0]');
    assert.equal(firstFile.name,'first-drag.txt');
    assert.equal(await first.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(firstFile.id)}).then(bytes=>new TextDecoder().decode(bytes))`),'first-native-explorer-file');
    check('默认失焦隐藏下启用临时保持显示，可从真实Explorer拖入文件到附着页面');
    const beforeFirst=nativeWindows().map(window=>window.Handle);
    await main.invoke('detach_session',{token:first.page.session.token});
    const firstWindow=await until(()=>nativeWindows().find(window=>!beforeFirst.includes(window.Handle)&&window.Title.includes(manifest.name)),'第一个独立窗口');
    const second=await openPage();
    const beforeSecond=nativeWindows().map(window=>window.Handle);
    await main.invoke('detach_session',{token:second.page.session.token});
    const secondWindow=await until(()=>nativeWindows().find(window=>!beforeSecond.includes(window.Handle)&&window.Title.includes(manifest.name)),'第二个独立窗口');
    const attached=await openPage();
    evidence.push(explorerAction('drag',{ProcessId:child.pid,WindowHandle:firstWindow.Handle,FileName:'second-drag.txt'}));
    await until(()=>first.connection.evaluate('window.windowProbe.handles.length===2'),'真实Explorer拖入第一个独立页');
    assert.equal(await second.connection.evaluate('window.windowProbe.handles.length'),0);
    assert.equal(await attached.connection.evaluate('window.windowProbe.handles.length'),0);
    assert.equal(mainWindowState().Visible,false,'未临时保持的主面板随Explorer获得焦点正常隐藏');
    const secondFile=await first.connection.evaluate('window.windowProbe.handles[1]');
    assert.equal(await first.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(secondFile.id)}).then(bytes=>new TextDecoder().decode(bytes))`),'second-native-explorer-file');
    assert.equal(await second.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(secondFile.id)}).then(()=>null,error=>error.code)`),'PERMISSION_DENIED');
    check('两个独立页与附着页共存，真实Explorer拖入只送到目标会话，其他页面不能读取其句柄');
    await main.invoke('session_action',{token:first.page.session.token,action:'close'});
    evidence.push(explorerAction('drag',{ProcessId:child.pid,WindowHandle:secondWindow.Handle,FileName:'first-drag.txt'}));
    await until(()=>second.connection.evaluate('window.windowProbe.handles.length===1'),'关闭一页后拖入另一个独立页');
    assert.equal(await attached.connection.evaluate('window.windowProbe.handles.length'),0);
    const remainingFile=await second.connection.evaluate('window.windowProbe.handles[0]');
    assert.equal(await second.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(remainingFile.id)}).then(bytes=>new TextDecoder().decode(bytes))`),'first-native-explorer-file');
    await main.invoke('session_action',{token:second.page.session.token,action:'focus'});
    desktopInput(secondWindow.Handle,'screenshot',{OutputPath:join(root,'explorer-detached-drop.png')});
    await writeFile(join(root,'explorer-drops.json'),JSON.stringify(evidence,null,2));
    await main.invoke('session_action',{token:second.page.session.token,action:'close'});
    await main.invoke('session_action',{token:attached.page.session.token,action:'close'});
    assert.equal((await main.invoke('get_sessions')).length,0);
    check('关闭一个独立页后另一页仍接收真实拖入，全部测试会话最终回收');
  } else if(diagnosticsOnly) {
    const page=await openPage();
    await main.invoke('detach_session',{token:page.page.session.token});
    showMain();
    await main.invoke('set_window_hold',{enabled:true});
    await main.invoke('session_action',{token:page.page.session.token,action:'focus'});
    await pause(300);
    assert.equal(mainWindowState().Visible,true);
    await main.invoke('hide_window');
    await until(()=>!mainWindowState().Visible,'显式隐藏主窗');
    showMain();
    assert.equal(mainWindowState().Foreground,true);
    await main.invoke('session_action',{token:page.page.session.token,action:'focus'});
    await until(()=>!mainWindowState().Visible,'再次失焦恢复隐藏');
    showMain();
    const reviewed=await openPage();
    await main.invoke('session_action',{token:reviewed.page.session.token,action:'review'});
    await main.invoke('hide_window');
    showMain();
    assert.equal(mainWindowState().Foreground,true);
    await main.invoke('session_action',{token:page.page.session.token,action:'focus'});
    await pause(300);
    assert.equal(mainWindowState().Visible,true);
    await main.invoke('session_action',{token:reviewed.page.session.token,action:'resume'});
    await main.invoke('session_action',{token:reviewed.page.session.token,action:'close'});
    await main.invoke('set_window_hold',{enabled:true});
    showMain();
    check('主窗隐藏后临时保持显示结束，审核保持状态仍独立有效');

    const inputPath=join(root,'cleanup-input.txt');
    await writeFile(inputPath,'diagnostic-cleanup-private-file');
    const selecting=main.invoke('capture_session_input',{token:page.page.session.token,source:'files'});void selecting.catch(()=>{});
    await selectFile('选择交给当前插件页面的文件',inputPath);assert.equal(await selecting,true);
    await page.connection.invoke('plugin_request',{method:'request.prepare',payload:{id:'reserved-unstarted'}});
    await page.connection.invoke('plugin_request',{method:'request.prepare',payload:{id:'reserved-pending'}});
    await page.connection.evaluate('window.pendingCleanup=window.__TAURI_INTERNALS__.invoke("plugin_request",{method:"http.request",payload:{url:"http://127.0.0.1:53349/slow"},requestId:"reserved-pending"}).catch(error=>error.code);void 0');
    const before=await main.invoke('preview_plugin_diagnostics',{id:manifest.id,includeLogs:false});
    assert.deepEqual(before.report.pages.find(item=>item.token===page.page.session.token).resourceCounts,{fileHandles:1,requestReservations:2});
    await main.invoke('cancel_plugin_diagnostics',{token:before.token});
    await page.connection.evaluate('setTimeout(()=>{throw new Error("diagnostic-resource-cleanup")},0);void 0');
    await until(async()=>(await main.invoke('get_session',{token:page.page.session.token})).runtime.state==='failed','故障壳保留');
    const after=await main.invoke('preview_plugin_diagnostics',{id:manifest.id,includeLogs:false});
    assert.deepEqual(after.report.pages.find(item=>item.token===page.page.session.token).resourceCounts,{fileHandles:0,requestReservations:0});
    await main.invoke('cancel_plugin_diagnostics',{token:after.token});
    check('页面故障保留可信故障壳，文件句柄、已启动及未启动请求登记均释放');

    showMain();
    await openPluginManager(main);
    await until(()=>main.evaluate('!!document.querySelector(".plugin-card")'),'打开插件管理');
    await main.evaluate(`Array.from(document.querySelectorAll('.plugin-card')).find(card=>card.textContent.includes(${JSON.stringify(manifest.name)})).querySelectorAll('button').forEach(button=>{if(button.textContent.trim()==='详情')button.click()})`);
    await until(()=>main.evaluate('!!document.querySelector(".plugin-details-page")'),'打开插件详情');
    await main.evaluate(`Array.from(document.querySelectorAll('.plugin-detail-actions button')).find(button=>button.textContent.includes('导出诊断')).click()`);
    await until(()=>main.evaluate('!!document.querySelector(".diagnostic-preview")'),'实际诊断预览');
    assert.equal(await main.evaluate('document.querySelector("dialog[open] input[type=checkbox]").checked'),false);
    let preview=await main.evaluate('JSON.parse(document.querySelector(".diagnostic-preview").textContent)');
    assert.equal(preview.logs,null);assert.equal(Object.hasOwn(preview,'pluginData'),false);
    assert.equal(preview.pages[0].state,'failed');assert.deepEqual(preview.pages[0].resourceCounts,{fileHandles:0,requestReservations:0});
    await main.evaluate('document.querySelector("dialog[open] input[type=checkbox]").click()');
    await until(()=>main.evaluate('!!document.querySelector(".diagnostic-preview") && Array.isArray(JSON.parse(document.querySelector(".diagnostic-preview").textContent).logs)'),'勾选日志重新预览');
    preview=await main.evaluate('JSON.parse(document.querySelector(".diagnostic-preview").textContent)');
    assert.ok(preview.logs.some(log=>log.message.includes('diagnostic-resource-cleanup')));
    await main.evaluate('document.querySelector("dialog[open] input[type=checkbox]").click()');
    await until(()=>main.evaluate('!!document.querySelector(".diagnostic-preview") && JSON.parse(document.querySelector(".diagnostic-preview").textContent).logs===null'),'取消日志重新预览');
    preview=await main.evaluate('JSON.parse(document.querySelector(".diagnostic-preview").textContent)');
    const screenshot=await main.send('Page.captureScreenshot',{format:'png'});
    await writeFile(join(root,'diagnostic-preview.png'),Buffer.from(screenshot.data,'base64'));
    const diagnosticsPath=join(root,'ui-diagnostics.json');
    await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.includes('选择保存位置')).click()`);
    await selectFile('导出插件诊断',diagnosticsPath);
    await until(()=>exists(diagnosticsPath),'保存已预览的诊断');
    assert.deepEqual(JSON.parse(await readFile(diagnosticsPath,'utf8')),preview);
    await until(()=>main.evaluate('!Array.from(document.querySelectorAll("dialog[open] .modal-actions button")).find(button=>button.textContent.trim()==="关闭").disabled'),'诊断导出完成');
    await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.trim()==='关闭').click()`);
    await main.invoke('session_action',{token:page.page.session.token,action:'close'});
    assert.equal((await main.invoke('get_sessions')).length,0);
    check('诊断默认不含日志，切换可检查完整内容，保存内容与已预览快照完全一致');
  } else if(catalogSize) {
    const initialTargets=(await targets()).filter(target=>target.type==='page').length;
    for(const [index,entry] of catalogPackages.entries()) {
      const choosing=main.invoke('choose_plugin',{kind:'package'});void choosing.catch(()=>{});
      await selectFile('安装 bBar 插件',entry.file);
      const inspection=await choosing;
      assert.equal(inspection.plugin.id,entry.id);
      await main.invoke('install_plugin',{token:inspection.token,approvedPermissions:inspection.plugin.permissions});
      if(index===19||index===catalogSize-1) {
        const current=await main.invoke('get_snapshot');
        const pages=await main.invoke('get_sessions');
        const helpers=await main.invoke('get_native_status');
        const views=(await targets()).filter(target=>target.type==='page');
        assert.equal(current.plugins.length,index+1);assert.equal(pages.length,0);assert.equal(helpers.length,0);
        assert.equal(views.length,initialTargets);assert.equal(views.some(target=>target.url.includes('bbar-plugin')),false);
        check('安装 '+(index+1)+' 个声明原生后台的插件后没有创建页面或启动 helper',{plugins:current.plugins.length,sessions:pages.length,nativeProcesses:helpers.length,webviews:views.length});
      }
      if((index+1)%10===0)console.log('真实安装 '+(index+1)+'/'+catalogSize);
    }
    await openPluginManager(main);
    await until(async()=>await main.evaluate('document.querySelectorAll(".plugin-card").length')===catalogSize,'全部插件管理列表');
    const shot=await main.send('Page.captureScreenshot',{format:'png'});
    await writeFile(join(root,'catalog-'+catalogSize+'.png'),Buffer.from(shot.data,'base64'));
  } else if (migrationSpec) {
    const preclosed=await openPage(migrationSpec.query,migrationSpec.name,true,false);
    const command=snapshot.commands.find(command=>command.title===migrationSpec.name);
    const secondPageError=await main.invoke('execute_command',{id:command.id,query:migrationSpec.query}).then(()=>null,error=>String(error));
    assert.ok(secondPageError.includes('正在准备'));
    assert.equal((await main.invoke('get_sessions')).length,1);
    assert.equal(await preclosed.connection.evaluate('bbar.http.request("http://127.0.0.1:53349/blocked").then(()=>null,error=>error.code)'),'BUSY');
    assert.equal(await preclosed.connection.evaluate('bbar.storage.set("forbidden",1).then(()=>null,error=>error.code)'),'BUSY');
    const beforeClose=await preclosed.connection.evaluate('bbar.storage.snapshot()');
    await preclosed.connection.evaluate(`setTimeout(()=>bbar.storage.commit({expectedRevision:${JSON.stringify(beforeClose.revision)},dataVersion:1,operations:[{type:'set',key:'old',value:999}]}).catch(()=>{}),1500); void 0`);
    await main.invoke('session_action',{token:preclosed.page.session.token,action:'close'});
    await pause(2000);
    assert.equal(storedValue('old',migrationSpec.id),1);
    check('迁移准备独占拒绝第二页和外部业务能力；提交前关闭会话使计划中的迟到提交失效');
    const timed=await openPage(migrationSpec.query,migrationSpec.name,true,false);
    const beforeTimeout=await timed.connection.evaluate('bbar.storage.snapshot()');
    await timed.connection.evaluate(`setTimeout(()=>bbar.storage.commit({expectedRevision:${JSON.stringify(beforeTimeout.revision)},dataVersion:1,operations:[{type:'set',key:'old',value:888}]}).catch(()=>{}),18000); void 0`);
    const expired=await until(async()=>{const state=await main.invoke('get_session',{token:timed.page.session.token});return state.runtime.state==='failed'&&state;},'迁移15秒超时',20000);
    assert.equal(expired.runtime.kind,'migration');
    await pause(4000);
    assert.equal(storedValue('old',migrationSpec.id),1);
    await main.invoke('session_action',{token:timed.page.session.token,action:'close'});
    check('迁移15秒超时结束原会话，计划在超时后提交的页面无法改变原KV');
    const page=await openPage(migrationSpec.query,migrationSpec.name,true,false);
    assert.equal((await main.invoke('get_session',{token:page.page.session.token})).runtime.state,'loading');
    const original=await page.connection.evaluate('bbar.storage.snapshot()');
    assert.equal(original.dataVersion,0);assert.equal(original.entries.old,1);
    const commits=await page.connection.evaluate(`Promise.all([1,2].map(()=>bbar.storage.commit({expectedRevision:${JSON.stringify(original.revision)},dataVersion:1,operations:[{type:'set',key:'migrated',value:{retained:true}}]}).then(()=>"committed",error=>error.code)))`);
    assert.equal(commits.filter(result=>result==='committed').length,1);assert.equal(commits.filter(result=>result==='STATE_CONFLICT').length,1);
    await until(async()=>(await main.invoke('get_session',{token:page.page.session.token})).runtime.state==='ready','迁移提交后显示页面');
    await page.connection.evaluate('setTimeout(()=>{throw new Error("post-migration-ui-fault")},0); void 0');
    const failed=await until(async()=>{const state=await main.invoke('get_session',{token:page.page.session.token});return state.runtime.state==='failed'&&state;},'迁移后页面故障');
    assert.ok(failed.runtime.message.includes('本次数据迁移已提交'));
    assert.ok(failed.runtime.message.includes('不会自动回退数据'));
    assert.deepEqual(storedValue('migrated',migrationSpec.id),{retained:true});
    const migrationLogs=await main.invoke('get_plugin_logs',{id:migrationSpec.id});
    assert.equal(migrationLogs.filter(entry=>entry.level==='info'&&entry.message.includes('本次数据迁移已提交')).length,1);
    const shot=await main.send('Page.captureScreenshot',{format:'png'});
    await writeFile(join(root,'post-migration-fault.png'),Buffer.from(shot.data,'base64'));
    await main.invoke('session_action',{token:page.page.session.token,action:'close'});
    check('迁移原子提交仅成功一次，后续页面故障明确显示数据不回退，已提交数据与日志保留');
  } else if(protocolSpecs.length) {
    const frames=async spec=>(await readFile(join(data,'plugin-data',spec.id,'data','frames.jsonl'),'utf8')).trim().split('\n').filter(Boolean).map(line=>JSON.parse(line));
    const status=async spec=>(await main.invoke('get_native_status')).find(process=>process.id===spec.id);
    const closePage=page=>main.invoke('session_action',{token:page.page.session.token,action:'close'});
    const stop=async spec=>{const process=await status(spec);await main.invoke('stop_plugin_native',{id:spec.id});if(process)await until(()=>!processAlive(process.pid),'故障探针进程回收');};
    for (const mode of ['legacy','timeout','mismatch','minimal']) {
      const spec=protocolSpecs.find(spec=>spec.mode===mode);
      const page=await openPage(spec.query,spec.name);
      if(mode==='legacy') {
        assert.equal((await page.connection.evaluate('bbar.native.getCapabilities()')).state,'legacy');
        assert.deepEqual(await page.connection.evaluate('bbar.native.request("echo",{legacy:true})'),{legacy:true});
        assert.equal((await frames(spec)).some(frame=>frame.method==='__hello'),false);
        check('旧原生协议保留 legacy 状态且不发送握手帧');
      } else if(mode==='timeout'||mode==='mismatch') {
        const error=await page.connection.evaluate('bbar.native.request("context").then(()=>null,error=>({code:error.code,message:error.message}))');
        assert.equal(error.code,mode==='timeout'?'TIMEOUT':'UNSUPPORTED');
        assert.equal((await frames(spec)).some(frame=>frame.method==='context'),false);
        await until(async()=>!(await status(spec)).running&&!processAlive((await status(spec)).pid),'握手失败进程被回收');
        check(mode==='timeout'?'握手超时拒绝业务帧并回收进程':'握手版本不匹配拒绝业务帧并回收进程');
      } else {
        await page.connection.evaluate('bbar.native.request("context")');
        assert.equal(await page.connection.evaluate('bbar.native.tasks.start("count").then(()=>null,error=>error.code)'),'UNSUPPORTED');
        await page.connection.evaluate('window.probeAbort=new AbortController();window.probeDelay=bbar.native.request("delay",{}, {signal:probeAbort.signal}).then(()=>null,error=>error.code);setTimeout(()=>probeAbort.abort(),100);void 0');
        assert.equal(await page.connection.evaluate('window.probeDelay'),'CANCELLED');
        await pause(1200);
        const received=await frames(spec);
        assert.equal(received.some(frame=>frame.method==='__cancel'||frame.method==='__task_start'),false);
        assert.equal((await status(spec)).running,true);
        await page.connection.evaluate('bbar.native.request("context")');
        check('未声明任务/取消能力时明确拒绝任务，不发送不支持的取消帧，迟到响应不破坏进程');
      }
      await closePage(page);await stop(spec);
    }
    const ready=protocolSpecs.find(spec=>spec.mode==='ready');
    const first=await openPage(ready.query,ready.name);
    await first.connection.evaluate('bbar.native.request("context")');
    await main.invoke('detach_session',{token:first.page.session.token});
    const second=await openPage(ready.query,ready.name);
    await main.invoke('detach_session',{token:second.page.session.token});
    const contexts=[];
    for (const page of [first,second]) {
      const context=await page.connection.evaluate('bbar.native.request("context",{}, {dialog:true})');
      assert.equal(context.context.sessionId,page.page.session.token);
      assert.ok(context.context.parentHwnd);
      const pending=page.connection.evaluate('bbar.native.request("dialog",{}, {dialog:true})');void pending.catch(()=>{});
      const dialog=await until(()=>{
        const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(context.pid),'-Action','dismiss-message','-DialogTitle','bBar native parent probe'],{windowsHide:true,encoding:'utf8'});
        if(result.status===2)return false;if(result.status!==0)throw new Error(result.stderr+'\n'+result.stdout);return JSON.parse(result.stdout);
      },'原生探针对话框');
      assert.equal(dialog.owner,context.context.parentHwnd);
      assert.equal((await pending).sessionId,page.page.session.token);
      contexts.push(context.context);
    }
    assert.notEqual(contexts[0].parentHwnd,contexts[1].parentHwnd);
    check('同一 helper 为两个独立页面传递不同窗口上下文，真实 MessageBox owner 与各页 HWND 一致');
    assert.equal((await first.connection.evaluate('bbar.native.request("flood")')).printed,10000);
    await main.invoke('get_sessions');
    const limited=await until(async()=>{const logs=await main.invoke('get_plugin_logs',{id:ready.id});return logs.some(log=>log.message.includes('日志速率超限'))&&logs;},'日志洪泛合并诊断',10000);
    assert.ok(limited.length<200);
    check('10000行 stderr 洪泛后宿主管理仍响应，日志受限且记录丢弃数量',{savedLogs:limited.length});
    await closePage(first);await closePage(second);await stop(ready);
    const childSpec=protocolSpecs.find(spec=>spec.mode==='child');
    const childPage=await openPage(childSpec.query,childSpec.name);
    const descendants=await childPage.connection.evaluate('bbar.native.request("context")');
    assert.ok(descendants.childPid);assert.equal(processAlive(descendants.childPid),true);
    cleanupNativePids.push(descendants.pid,descendants.childPid);
    const kill=spawnSync('taskkill.exe',['/PID',String(child.pid),'/F'],{windowsHide:true,encoding:'utf8'});
    if(kill.status!==0)throw new Error(kill.stderr||kill.stdout);
    hostKilled=true;
    await until(()=>!processAlive(descendants.pid)&&!processAlive(descendants.childPid),'异常宿主退出由Job回收helper及立即子进程');
    check('仅强制终止隔离宿主（未使用 /T）后 helper 与启动即创建的 ping 子进程均退出');
  } else if(templatePackages) {
    for(const kind of ['text','files','http','native']) {
      showMain();
      await openPluginManager(main);
      await until(()=>main.evaluate('!!document.querySelector(".plugins-page")'),'插件安装管理');
      await main.evaluate(`Array.from(document.querySelectorAll('.plugins-page button')).find(button=>button.textContent.trim()==='安装插件').click()`);
      await selectFile('安装 bBar 插件',join(templatePackages,kind+'.bbar'));
      await until(()=>main.evaluate('!!document.querySelector("dialog[open] .installation-identity")'),'插件包安装预览');
      assert.ok(await main.evaluate(`document.querySelector('dialog[open]').textContent.includes(${JSON.stringify('验收 '+kind)})`));
      await main.evaluate('document.querySelector("dialog[open] .modal-actions .primary").click()');
      await until(()=>main.evaluate('!document.querySelector("dialog[open]")'),'安装包完成');
      const installed=(await main.invoke('get_snapshot')).plugins.find(plugin=>plugin.id==='dev.verify.'+kind);
      assert.ok(installed);assert.equal(installed.sourceType,'package');
      check(kind+' 模板经 .bbar 选择、预览授权和安装登记完成');
    }
    await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()');
    await until(()=>main.evaluate('!!document.querySelector(".launcher-content")'),'回到搜索测试已安装模板');
    for(const kind of ['text','files','http','native']) {
      const page=await openPage('验收 '+kind,'验收 '+kind,false,false);
      const ready=await until(async()=>{const current=await main.invoke('get_session',{token:page.page.session.token});return current.runtime.state!=='loading'&&current;},'已安装 '+kind+' 模板初始化');
      assert.equal(ready.runtime.state,'ready',ready.runtime.message);
      if(kind==='text') {
        await page.connection.evaluate('document.querySelector("#title").value="pack test";document.querySelector("#input").value="  first  \\n second  ";document.querySelector("#transform").click()');
        assert.equal(await page.connection.evaluate('document.querySelector("#output").value'),'first\nsecond');
        await page.connection.evaluate('document.querySelector("#save").click()');
        await until(()=>page.connection.evaluate('document.querySelector("#status").textContent.includes("已保存")'),'文本模板原子保存');
        const saved=await page.connection.evaluate('bbar.storage.snapshot()');
        assert.equal(saved.dataVersion,1);assert.ok(Object.values(saved.entries).some(value=>value.title==='pack test'));
      } else if(kind==='files') {
        const path=join(root,'package-file.txt');await writeFile(path,'installed-file-template');
        const selecting=main.invoke('capture_session_input',{token:page.page.session.token,source:'files'});void selecting.catch(()=>{});
        await selectFile('选择交给当前插件页面的文件',path);await selecting;
        await until(()=>page.connection.evaluate('document.querySelector("#files").options.length===1'),'文件模板接收');
        await page.connection.evaluate('document.querySelector("#read").click()');
        await until(()=>page.connection.evaluate('document.querySelector("#status").textContent.includes("读取完成")||document.querySelector("#status").classList.contains("error")'),'文件模板完整读取');
        assert.ok(await page.connection.evaluate(`document.querySelector('#output').textContent.includes(${JSON.stringify(createHash('sha256').update('installed-file-template').digest('hex'))})`),await page.connection.evaluate('document.querySelector("#status").textContent'));
      } else if(kind==='http') {
        await page.connection.evaluate('document.querySelector("#url").value="http://127.0.0.1:53331/";document.querySelector("#send").click()');
        await until(()=>page.connection.evaluate('document.querySelector("#status").textContent.includes("完成")'),'HTTP模板请求');
        assert.ok(await page.connection.evaluate('document.querySelector("#output").value.includes("installed-template-test")'));
        const closing=new Promise(resolve=>templateServer.close(resolve));templateServer.closeAllConnections();await closing;
        await page.connection.evaluate('document.querySelector("#send").click()');
        const error=await until(async()=>{const status=await page.connection.evaluate('document.querySelector("#status").textContent');return status.includes('NETWORK_ERROR')&&status;},'HTTP来源暂不可达时显示错误');
        assert.equal((await main.invoke('get_session',{token:page.page.session.token})).runtime.state,'ready');
        const errorScreenshot=await page.connection.send('Page.captureScreenshot',{format:'png'});
        await writeFile(join(root,'http-source-unavailable.png'),Buffer.from(errorScreenshot.data,'base64'));
        await new Promise((resolve,reject)=>{templateServer.once('error',reject);templateServer.listen(53331,'127.0.0.1',resolve);});
        await page.connection.evaluate('document.querySelector("#send").click()');
        await until(()=>page.connection.evaluate('document.querySelector("#status").textContent.includes("完成")'),'HTTP来源恢复后重试成功');
        const response=await page.connection.evaluate('document.querySelector("#output").value');
        assert.ok(response.includes('installed-template-test'));
        await writeFile(join(root,'http-source-recovery.json'),JSON.stringify({url:'http://127.0.0.1:53331/',token:page.page.session.token,error,response},null,2));
        check('HTTP模板在来源暂不可达时显示NETWORK_ERROR，恢复本地服务后原页面可重试成功');
      } else {
        await page.connection.evaluate('document.querySelector("#paths").click()');
        await until(()=>page.connection.evaluate('document.querySelector("#output").textContent.includes("plugin-data")'),'原生模板受管目录');
        await page.connection.evaluate('document.querySelector("#start").click()');
        await until(()=>page.connection.evaluate('document.querySelector("#tasks").textContent.includes("count")'),'原生模板任务UI');
        await page.connection.evaluate('document.querySelector("#stop").click()');
        await until(async()=>!(await main.invoke('get_native_status')).find(process=>process.id==='dev.verify.native')?.running,'原生模板停止');
      }
      await main.invoke('session_action',{token:page.page.session.token,action:'close'});
      check(kind+' 模板从已安装快照运行并完成主要功能');
    }
  } else {
  const first = await openPage();
  await first.connection.evaluate('document.querySelector("#draft").value="review unsaved draft"');
  const reviewIdentity=await first.connection.evaluate('window.windowProbe.identity');
  await writeFile(join(sourceFixture,'bbar.json'),JSON.stringify({...manifest,permissions:[...manifest.permissions,'clipboard:read']}));
  await main.evaluate('document.querySelector("[aria-label=重载当前插件]").click()');
  await until(()=>main.evaluate('!!document.querySelector("dialog[open]")'),'新增权限可信审核');
  assert.equal((await main.invoke('get_session',{token:first.page.session.token})).visible,false);
  assert.equal(await first.connection.evaluate('document.querySelector("#draft").value'),'review unsaved draft');
  const reviewShot=await main.send('Page.captureScreenshot',{format:'png'});
  await writeFile(join(root,'reload-review.png'),Buffer.from(reviewShot.data,'base64'));
  await pause(11000);
  assert.equal((await main.invoke('get_session',{token:first.page.session.token})).runtime.state,'ready');
  await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.trim()==='取消').click()`);
  await until(async()=>!await main.evaluate('!!document.querySelector("dialog[open]")')&&(await main.invoke('get_session',{token:first.page.session.token})).visible,'取消审核恢复原页面');
  assert.equal(await first.connection.evaluate('window.windowProbe.identity'),reviewIdentity);
  assert.equal(await first.connection.evaluate('document.querySelector("#draft").value'),'review unsaved draft');
  await writeFile(join(sourceFixture,'bbar.json'),JSON.stringify(manifest));
  check('新增权限审核仅隐藏原页，等待超过看门狗阈值并取消后仍保留会话和未保存内容');
  const inputFile = join(root,'selected-input.txt');
  await writeFile(inputFile,'window-file-handle-preserved');
  const selecting = main.invoke('capture_session_input',{token:first.page.session.token,source:'files'});
  void selecting.catch(()=>{});
  await selectFile('选择交给当前插件页面的文件',inputFile);
  assert.equal(await selecting,true);
  const fileId = await first.connection.evaluate('window.windowProbe.handles.at(-1).id');
  assert.equal(await first.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(fileId)}).then(bytes=>new TextDecoder().decode(bytes))`),'window-file-handle-preserved');
  await first.connection.evaluate(`document.querySelector('#draft').value='first unsaved draft'; window.beforeDetach=JSON.stringify(window.windowProbe); window.httpWork=bbar.http.request('http://127.0.0.1:53349/slow'); void 0`);
  const identity = await first.connection.evaluate('window.windowProbe.identity');
  await main.evaluate(`document.querySelector('[aria-label="分离为独立窗口"]').click()`);
  await until(async () => (await main.invoke('get_sessions')).find(page => page.session.token === first.page.session.token && page.session.windowLabel !== 'main'), '第一次分离');
  assert.equal(await first.connection.evaluate('window.windowProbe.identity'), identity);
  assert.equal(await first.connection.evaluate('document.querySelector("#draft").value'), 'first unsaved draft');
  assert.equal(await first.connection.evaluate('window.windowProbe.entered'), 1);
  assert.equal(await first.connection.evaluate('window.__BBAR_DETACHED__'), true);
  assert.equal((await first.connection.evaluate('window.httpWork')).body, 'window-request-preserved');
  assert.equal(await first.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(fileId)}).then(bytes=>new TextDecoder().decode(bytes))`),'window-file-handle-preserved');
  check('分离保留 DOM、会话、生命周期与正在进行的 HTTP 请求', {token:first.page.session.token,identity});
  check('文件选择按会话送入，分离前取得的文件句柄在分离后仍有效');
  const second = await openPage();
  assert.notEqual(await second.connection.evaluate('window.windowProbe.identity'), identity);
  assert.equal(await second.connection.evaluate('document.querySelector("#draft").value'), '');
  await second.connection.evaluate('document.querySelector("#draft").value="second unsaved draft"');
  await main.invoke('session_action', {token:second.page.session.token,action:'focus'});
  await second.connection.evaluate('document.querySelector("#draft").focus()');
  assert.equal(await second.connection.evaluate('document.hasFocus() && document.activeElement.id === "draft"'),true);
  detachShortcut();
  await until(async () => (await main.invoke('get_sessions')).find(page => page.session.token === second.page.session.token && page.session.windowLabel !== 'main'), '插件子页获得焦点时原生 Ctrl+D 分离');
  assert.equal((await main.invoke('get_sessions')).length, 2);
  check('插件子页原生 Ctrl+D 可分离，同插件两个独立页面并存且编辑状态独立');
  await main.invoke('session_action',{token:second.page.session.token,action:'pin'});
  assert.equal((await main.invoke('get_session',{token:second.page.session.token})).pinned,true);
  await main.invoke('session_action',{token:second.page.session.token,action:'pin'});
  await main.invoke('session_action',{token:second.page.session.token,action:'minimize'});
  await until(async () => (await main.invoke('get_session',{token:second.page.session.token})).minimized, '独立页最小化');
  await main.invoke('session_action',{token:second.page.session.token,action:'focus'});
  await until(async () => !(await main.invoke('get_session',{token:second.page.session.token})).minimized, '独立页恢复显示');
  const originalHeight = await second.connection.evaluate('innerHeight');
  await main.invoke('session_action',{token:second.page.session.token,action:'maximize'});
  await until(async () => await second.connection.evaluate('innerHeight') > originalHeight, '最大化后子页跟随布局');
  await main.invoke('session_action',{token:second.page.session.token,action:'maximize'});
  await second.connection.evaluate('bbar.setHeight(480)');
  await until(async () => await second.connection.evaluate('innerHeight') === 416, '窗口调整高度后保留 64px 宿主栏');
  assert.equal(await second.connection.evaluate('document.querySelector("#draft").value'),'second unsaved draft');
  check('置顶、最小化、恢复、最大化和调整高度保持页面内容与布局');
  await main.invoke('set_session_input', {token:first.page.session.token,value:'only first'});
  assert.equal(await first.connection.evaluate('window.windowProbe.inputs.at(-1)'), 'only first');
  assert.equal(await second.connection.evaluate('window.windowProbe.inputs.includes("only first")'), false);
  check('子输入只进入指定会话');
  const state = await first.connection.evaluate('bbar.storage.snapshot()');
  await first.connection.evaluate(`bbar.storage.commit({expectedRevision:${JSON.stringify(state.revision)},operations:[{type:'set',key:'shared',value:1}]})`);
  const conflict = await second.connection.evaluate(`bbar.storage.commit({expectedRevision:${JSON.stringify(state.revision)},operations:[{type:'set',key:'shared',value:2}]}).then(()=>null,error=>error.code)`);
  assert.equal(conflict,'STATE_CONFLICT');
  assert.equal(await second.connection.evaluate('bbar.storage.get("shared")'),1);
  check('同插件共享 KV，过期提交明确冲突且保留先前值');
  const shellTarget = await until(async () => (await targets()).find(target => target.url.includes('window=plugin')), '可信窗口壳');
  const shell = await connect(shellTarget);
  const forbidden = await shell.invoke('get_snapshot').then(()=>false,()=>true);
  assert.equal(forbidden,true);
  const shellPage = await shell.invoke('get_session');
  const otherToken = shellPage.session.token === first.page.session.token ? second.page.session.token : first.page.session.token;
  assert.equal(await shell.invoke('session_action',{token:otherToken,action:'close'}).then(()=>false,()=>true),true);
  assert.equal(await first.connection.invoke('get_sessions').then(()=>false,()=>true),true);
  check('窗口壳不能调用完整管理命令或操作另一页面，插件不能管理会话');
  assert.equal(await second.connection.evaluate(`bbar.files.readBytes(${JSON.stringify(fileId)}).then(()=>null,error=>error.code)`),'PERMISSION_DENIED');
  check('同插件另一页面不能使用先前页面的文件句柄');
  dataVersion(1);
  const failed = await main.invoke('session_action',{token:first.page.session.token,action:'reload'});
  assert.notEqual(failed.token,first.page.session.token);
  assert.equal((await main.invoke('get_session',{token:failed.token})).runtime.state,'failed');
  assert.notEqual(failed.windowLabel,'main');
  assert.equal((await main.invoke('get_sessions')).length,2);
  assert.equal(await second.connection.evaluate('document.querySelector("#draft").value'),'second unsaved draft');
  dataVersion(0);
  const recovered = await main.invoke('session_action',{token:failed.token,action:'reload'});
  await until(async () => (await main.invoke('get_session',{token:recovered.token})).runtime.state === 'ready','故障壳重新加载后恢复');
  check('数据准备失败保留可管理故障窗口，重试恢复且其他页面不受影响');
  await main.invoke('session_action',{token:recovered.token,action:'close'});
  const remaining = await main.invoke('get_sessions');
  assert.equal(remaining.length,1); assert.equal(remaining[0].session.token,second.page.session.token);
  assert.equal(await second.connection.evaluate('document.querySelector("#draft").value'),'second unsaved draft');
  check('关闭单页保留另一页面及内容');
  await main.invoke('session_action',{token:second.page.session.token,action:'close'});
  assert.equal((await main.invoke('get_sessions')).length,0);
  check('关闭全部测试页面后会话登记归零');
  showMain();
  await openPluginManager(main);
  await until(()=>main.evaluate('!!document.querySelector(".sidebar")'),'管理侧栏');
  await main.evaluate(`Array.from(document.querySelectorAll('.sidebar button')).find(button=>button.textContent.includes('数据与备份')).click()`);
  await until(()=>main.evaluate('!!document.querySelector(".plugin-data-card")'),'数据管理状态');
  const backupPath=join(root,'ui-export-backup.json');
  await main.evaluate(`Array.from(document.querySelectorAll('.data-backup-actions button')).find(button=>button.textContent.includes('导出')).click()`);
  await selectFile('导出 bBar 本地备份',backupPath);
  await until(()=>exists(backupPath),'界面备份导出');
  const backup=JSON.parse(await readFile(backupPath,'utf8'));
  assert.equal(backup.formatVersion,4);
  assert.equal(backup.pluginData.find(item=>item.pluginId===manifest.id).entries.shared,1);
  backup.pluginData.find(item=>item.pluginId===manifest.id).entries.shared=7;
  const restorePath=join(root,'ui-restore-backup.json');
  await writeFile(restorePath,JSON.stringify(backup));
  await until(()=>main.evaluate('Array.from(document.querySelectorAll(".data-backup-actions button")).every(button=>!button.disabled)'),'导出操作完成');
  await main.evaluate(`Array.from(document.querySelectorAll('.data-backup-actions button')).find(button=>button.textContent.includes('恢复')).click()`);
  await selectFile('选择设置与 SDK 数据备份',restorePath);
  await until(()=>main.evaluate('!!document.querySelector("dialog[open] .restore-selection")'),'备份范围预览');
  assert.equal(await main.evaluate('Array.from(document.querySelectorAll("dialog[open] input[type=checkbox]")).filter(input=>input.checked).length'),0);
  await main.evaluate(`document.querySelector('dialog[open] input[value="${manifest.id}"]').click()`);
  await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.includes('恢复所选')).click()`);
  await until(()=>main.evaluate('!document.querySelector("dialog[open]") && !!document.querySelector(".restore-point")'),'所选插件数据恢复');
  assert.equal(storedValue('shared'),7);
  assert.deepEqual((await main.invoke('get_snapshot')).settings,snapshot.settings);
  const points=await main.invoke('get_restore_points');
  assert.equal(points.length,1);assert.deepEqual(points[0].pluginIds,[manifest.id]);assert.equal(points[0].settings,false);
  const dataShot=await main.send('Page.captureScreenshot',{format:'png'});
  await writeFile(join(root,'data-management.png'),Buffer.from(dataShot.data,'base64'));
  await main.evaluate('document.querySelector(".restore-point button").click()');
  await until(()=>main.evaluate('!!document.querySelector("dialog[open]")'),'撤销恢复确认');
  await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.includes('确认恢复')).click()`);
  await until(()=>main.evaluate('!document.querySelector("dialog[open]")'),'撤销恢复完成');
  assert.equal(storedValue('shared'),1);
  check('数据管理实际文件导出、默认空选预览、按插件范围恢复与检查点撤销均完成');
  await main.evaluate(`Array.from(document.querySelectorAll('.sidebar button')).find(button=>button.textContent.includes('我的插件')).click()`);
  await until(()=>main.evaluate('!!document.querySelector(".plugin-card")'),'插件管理返回');
  await main.evaluate(`Array.from(document.querySelectorAll('.plugin-card')).find(card=>card.textContent.includes(${JSON.stringify(manifest.name)})).querySelectorAll('button').forEach(button=>{if(button.textContent.trim()==='详情')button.click()})`);
  await until(()=>main.evaluate('!!document.querySelector(".plugin-details-page")'),'插件详情');
  await main.evaluate(`Array.from(document.querySelectorAll('.plugin-detail-actions button')).find(button=>button.textContent.includes('导出诊断')).click()`);
  await until(()=>main.evaluate('!!document.querySelector("dialog[open] input[type=checkbox]")'),'诊断选项');
  assert.equal(await main.evaluate('document.querySelector("dialog[open] input[type=checkbox]").checked'),false);
  await until(()=>main.evaluate('!!document.querySelector(".diagnostic-preview")'),'诊断实际内容预览');
  const previewedDiagnostics=await main.evaluate('JSON.parse(document.querySelector(".diagnostic-preview").textContent)');
  const diagnosticsPath=join(root,'ui-diagnostics.json');
  await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.includes('选择保存位置')).click()`);
  await selectFile('导出插件诊断',diagnosticsPath);
  await until(()=>exists(diagnosticsPath),'诊断导出');
  const diagnostics=JSON.parse(await readFile(diagnosticsPath,'utf8'));
  assert.deepEqual(diagnostics,previewedDiagnostics);
  assert.equal(diagnostics.logs,null);assert.equal(diagnostics.dataUsage.keys,1);assert.equal(diagnostics.plugin.id,manifest.id);
  assert.equal(Object.hasOwn(diagnostics,'pluginData'),false);
  await until(()=>main.evaluate('!Array.from(document.querySelectorAll("dialog[open] .modal-actions button")).find(button=>button.textContent.trim()==="关闭").disabled'),'诊断导出完成');
  await main.evaluate(`Array.from(document.querySelectorAll('dialog[open] .modal-actions button')).find(button=>button.textContent.trim()==='关闭').click()`);
  check('插件详情诊断导出默认不含日志和 SDK 数据值');
  if (nativeSpecs.length) {
    const [background,foreground]=nativeSpecs;
    const status=async id=>(await main.invoke('get_native_status')).find(process=>process.id===id);
    const nativePage=spec=>openPage(spec.query,spec.name,false);
    const closePage=page=>main.invoke('session_action',{token:page.page.session.token,action:'close'});
    const detachPage=page=>main.invoke('detach_session',{token:page.page.session.token});
    await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()');
    await until(()=>main.evaluate('!!document.querySelector(".launcher-content")'),'回到主搜索开始原生验收');
    const one=await nativePage(background);
    assert.equal((await one.connection.evaluate('bbar.native.getCapabilities()')).state,'unverified');
    assert.deepEqual(await one.connection.evaluate('bbar.native.request("echo",{probe:"shared-native"})'),{probe:'shared-native'});
    const capabilities=await one.connection.evaluate('bbar.native.getCapabilities()');
    assert.equal(capabilities.state,'ready');assert.equal(capabilities.protocolVersion,1);
    assert.ok(capabilities.features.includes('tasks'));assert.equal(capabilities.features.includes('dialog-owner'),false);
    const paths=await one.connection.evaluate('bbar.native.request("paths")');
    assert.equal(toNamespacedPath(paths.data).toLowerCase(),toNamespacedPath(join(data,'plugin-data',background.id,'data')).toLowerCase());
    assert.equal(toNamespacedPath(paths.cache).toLowerCase(),toNamespacedPath(join(data,'plugin-data',background.id,'cache')).toLowerCase());
    await one.connection.evaluate('window.nativeEvents=[]; bbar.native.onEvent(event=>window.nativeEvents.push(event)); void 0');
    const stubborn=await one.connection.evaluate('bbar.native.tasks.start("count",{steps:600,ignoreCancel:true})');
    const initialNative=await status(background.id);
    await detachPage(one);
    const two=await nativePage(background);
    await two.connection.evaluate('window.nativeEvents=[]; bbar.native.onEvent(event=>window.nativeEvents.push(event)); void 0');
    const secondNative=await status(background.id);
    assert.equal(secondNative.pid,initialNative.pid);assert.equal(secondNative.generation,initialNative.generation);
    assert.ok((await two.connection.evaluate('bbar.native.tasks.list()')).some(task=>task.id===stubborn.id));
    await until(()=>two.connection.evaluate('window.nativeEvents.some(event=>event.event==="task")'),'同插件第二页收到共享任务事件');
    check('原生 v1 协商成功，同插件多页面共享同一 helper、任务与事件，稳定目录位于隔离数据区');
    const cooperative=await two.connection.evaluate('bbar.native.tasks.start("count",{steps:100})');
    await two.connection.evaluate(`bbar.native.tasks.cancel(${JSON.stringify(cooperative.id)})`);
    await until(async()=>(await status(background.id)).tasks.find(task=>task.id===cooperative.id)?.state==='cancelled','协作任务完成取消');
    await closePage(one);
    assert.equal((await status(background.id)).pid,initialNative.pid);
    assert.equal((await status(background.id)).running,true);
    assert.deepEqual(await two.connection.evaluate('bbar.native.request("echo",{afterClose:true})'),{afterClose:true});
    await detachPage(two);
    assert.equal(await two.connection.evaluate('bbar.native.request("echo",{}, {dialog:true}).then(()=>null,error=>error.code)'),'UNSUPPORTED');
    check('关闭单页不停止共享后台，协作取消可完成，未声明 dialog-owner 的独立窗交互请求被拒绝');
    showMain();
    await openPluginManager(main);
    await until(()=>main.evaluate('!!document.querySelector(".sidebar")'),'后台管理侧栏');
    await main.evaluate(`Array.from(document.querySelectorAll('.sidebar button')).find(button=>button.textContent.includes('运行中的页面')).click()`);
    await until(()=>main.evaluate('!!document.querySelector(".native-task button")'),'原生任务管理');
    await main.evaluate('document.querySelector(".native-task button").click()');
    await until(async()=>(await status(background.id)).tasks.find(task=>task.id===stubborn.id)?.cancelOverdue,'取消未确认的任务显示超时',15000);
    await until(()=>main.evaluate('document.querySelector(".native-task-list").textContent.includes("取消超时")'),'取消超时管理提示');
    const nativeShot=await main.send('Page.captureScreenshot',{format:'png'});
    await writeFile(join(root,'native-management.png'),Buffer.from(nativeShot.data,'base64'));
    await main.evaluate(`Array.from(document.querySelectorAll('.native-process .heading-actions button')).find(button=>button.textContent.includes('停止进程')).click()`);
    await until(()=>main.evaluate('!!document.querySelector("dialog[open]")'),'共享后台停止确认');
    assert.ok(await main.evaluate('document.querySelector("dialog[open]").textContent.includes("所有页面共享")'));
    await main.evaluate('document.querySelector("dialog[open] .button.danger").click()');
    await until(async()=>!(await status(background.id)).running&&!processAlive(initialNative.pid),'后台进程停止和回收');
    assert.equal((await main.invoke('get_session',{token:two.page.session.token})).runtime.state,'ready');
    check('宿主管理界面可取消任务，取消超时保留等待状态，整进程停止回收 helper 且页面仍可操作');
    await two.connection.evaluate('bbar.native.request("echo",{restart:true})');
    const restarted=await status(background.id);
    assert.notEqual(restarted.generation,initialNative.generation);
    await two.connection.evaluate('bbar.native.tasks.start("count",{steps:300})');
    await closePage(two);
    assert.equal((await status(background.id)).running,true);
    assert.equal(processAlive(restarted.pid),true);
    await main.invoke('stop_plugin_native',{id:background.id});
    await until(()=>!processAlive(restarted.pid),'无页面后台服务由管理入口回收');
    check('background=true 的最后页面正常关闭后保留后台，停止入口可在无页面时终止进程');
    await main.evaluate('document.querySelector("[aria-label=返回搜索]").click()');
    await until(()=>main.evaluate('!!document.querySelector(".launcher-content")'),'回到搜索验证前台 helper');
    const foregroundOne=await nativePage(foreground);
    await foregroundOne.connection.evaluate('bbar.native.request("echo",{})');
    const foregroundProcess=await status(foreground.id);
    await detachPage(foregroundOne);
    const foregroundTwo=await nativePage(foreground);
    await foregroundTwo.connection.evaluate('bbar.native.request("echo",{})');
    assert.equal((await status(foreground.id)).pid,foregroundProcess.pid);
    await closePage(foregroundOne);
    assert.equal((await status(foreground.id)).running,true);
    await closePage(foregroundTwo);
    await until(async()=>!(await status(foreground.id)).running&&!processAlive(foregroundProcess.pid),'非后台最后有效页关闭后回收');
    check('background=false 在仍有有效页时复用 helper，最后一页正常关闭后停止');
    const faultOne=await nativePage(background);
    await faultOne.connection.evaluate('bbar.native.request("echo",{})');
    await detachPage(faultOne);
    const faultTwo=await nativePage(background);
    const faultProcess=await status(background.id);
    await faultOne.connection.evaluate('setTimeout(()=>{throw new Error("first-native-page-fault")},0); void 0');
    await until(async()=>(await main.invoke('get_session',{token:faultOne.page.session.token})).runtime.state==='failed','单页运行故障');
    assert.equal((await status(background.id)).running,true);
    assert.deepEqual(await faultTwo.connection.evaluate('bbar.native.request("echo",{survived:true})'),{survived:true});
    await faultTwo.connection.evaluate('setTimeout(()=>{throw new Error("last-native-page-fault")},0); void 0');
    await until(async()=>(await main.invoke('get_session',{token:faultTwo.page.session.token})).runtime.state==='failed','最后有效页面故障');
    await until(async()=>!(await status(background.id)).running&&!processAlive(faultProcess.pid),'全部页面故障后后台进程被停止');
    await closePage(faultOne);await closePage(faultTwo);
    assert.equal((await main.invoke('get_sessions')).length,0);
    check('单页故障保留其他有效页使用的 helper，全部页面故障则停止共享后台');
  }
  for(let cycle=1;cycle<=cycles;cycle++) {
    const result=await main.invoke('execute_command',{id:snapshot.commands.find(command=>command.title===manifest.features[0].title).id,query:'window-probe'});
    const token=result.plugin.token;
    await until(async ()=>(await main.invoke('get_session',{token})).runtime.state==='ready','循环页面就绪');
    await main.invoke('detach_session',{token});
    await main.invoke('session_action',{token,action:'close'});
    assert.equal((await main.invoke('get_sessions')).length,0);
    if(cycle%10===0) console.log('窗口循环 '+cycle+'/'+cycles);
  }
  if(cycles) check('连续创建、分离、关闭后无残余会话',{cycles});
  }
} catch (error) {
  for (const [index, connection] of connections.entries()) {
    try {
      await writeFile(join(root,`page-${index}-failure.txt`),await connection.evaluate('document.body.innerText',1000));
      const shot=await connection.send('Page.captureScreenshot',{format:'png'},1000);
      await writeFile(join(root,`page-${index}-failure.png`),Buffer.from(shot.data,'base64'));
    } catch (captureError) { console.error('故障证据读取失败', captureError.message); }
  }
  checks.push({name:'验收运行',status:'failed',message:error.stack});
  console.error(error);
  process.exitCode = 1;
} finally {
  connections.forEach(connection=>connection.socket.close());
  if(explorerFolder) {
    try { explorerAction('close'); }
    catch(error) {checks.push({name:'关闭专用Explorer窗口',status:'failed',message:error.message});process.exitCode=1;console.error(error.message);}
  }
  if(processMonitor&&processMonitor.exitCode===null)spawnSync('taskkill.exe',['/PID',String(processMonitor.pid),'/T','/F'],{windowsHide:true});
  if (!hostKilled && child.exitCode === null && child.pid) spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true});
  for(const pid of cleanupNativePids)if(processAlive(pid))spawnSync('taskkill.exe',['/PID',String(pid),'/T','/F'],{windowsHide:true});
  await new Promise(resolve=>server.close(resolve));
  if(templateServer)await new Promise(resolve=>templateServer.close(resolve));
  await writeFile(join(root,'process.log'),output);
  await writeFile(join(root,'report.json'),JSON.stringify({time:new Date().toISOString(),version:appVersion,commit,dirty,executable,executableSha256,build:buildMetadata,environment,dataDir:data,checks},null,2));
  console.log(`报告：${join(root,'report.json')}`);
}
