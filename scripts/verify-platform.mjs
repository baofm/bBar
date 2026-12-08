// evalPage serializes callbacks into the plugin WebView, which owns these fixture globals.
import assert from 'node:assert/strict';
import { mkdir, readFile, writeFile, cp, rm } from 'node:fs/promises';
import { spawn, spawnSync } from 'node:child_process';
import { DatabaseSync } from 'node:sqlite';
import { createHash } from 'node:crypto';
import { createServer } from 'node:http';
import { resolve, join } from 'node:path';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
import { connect, targets, until, pause } from './lib/webview-test.mjs';

const buildRoot=resolve('debug-review');
const build=JSON.parse(await readFile(join(buildRoot,'build.json'),'utf8'));
assert.match(build.identifier,/^dev\.bbar\.review\d+$/);
const executable=join(buildRoot,'bbar-test.exe');
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'),build.sha256);
const root=resolve('artifacts/platform-integration/run-'+Date.now());
const data=join(root,'data');await mkdir(data,{recursive:true});
const fixture=join(root,'plugin');await cp('tests/fixtures/platform-v2-probe',fixture,{recursive:true});
const catalogFiles=new Map();
const desktopOnly=process.argv.includes('--desktop-only');
const distributionOnly=process.argv.includes('--distribution-only');
const responseBytes=Buffer.alloc(6*1024*1024,0x5a);
let uploaded, _serverClosedRequests=0;
const sockets=new Set();
const server=createServer(async(req,res)=>{
  const chunks=[];for await(const chunk of req)chunks.push(chunk);
  const body=Buffer.concat(chunks);
  if(catalogFiles.has(req.url)){const bytes=catalogFiles.get(req.url);res.writeHead(200,{'Content-Length':bytes.length});res.end(bytes);}
  else if(req.url==='/binary'){res.writeHead(200,{'Content-Type':'application/octet-stream','Content-Length':responseBytes.length});res.end(responseBytes);}
  else if(req.url==='/upload'){uploaded=createHash('sha256').update(body).digest('hex');res.setHeader('Content-Type','application/json');res.end(JSON.stringify({bytes:body.length,sha256:uploaded}));}
  else if(req.url==='/slow'){res.writeHead(200,{'Content-Type':'application/octet-stream'});res.flushHeaders();const timer=setTimeout(()=>res.end('late'),20000);res.on('close',()=>{clearTimeout(timer);_serverClosedRequests++;});}
  else if(req.url==='/redirect'){res.writeHead(302,{Location:'http://example.invalid/forbidden'});res.end();}
  else if(req.url==='/models'){res.setHeader('Content-Type','application/json');res.end(JSON.stringify({data:[{id:'fixture'}]}));}
  else if(req.url==='/chat/completions'){
    const request=JSON.parse(body);
    if(request.messages[0]?.content==='slow'){
      res.writeHead(200,{'Content-Type':'application/json'});res.flushHeaders();
      const timer=setTimeout(()=>res.end('{}'),20000);res.on('close',()=>clearTimeout(timer));
    }else if(request.stream){
      res.writeHead(200,{'Content-Type':'text/event-stream'});res.write('data: {"choices":[{"delta":{"content":"你"}}]}\n\n');
      setTimeout(()=>res.end('data: {"choices":[{"delta":{"content":"好"}}]}\n\ndata: [DONE]\n\n'),30);
    }else{res.setHeader('Content-Type','application/json');res.end(JSON.stringify({choices:[{message:{content:'完成',tool_calls:request.tools?[{id:'call1',type:'function',function:{name:'echo',arguments:'{}'}}]:undefined}}]}));}
  }else{res.writeHead(404);res.end();}
});
server.on('connection',socket=>{sockets.add(socket);socket.on('close',()=>sockets.delete(socket));});
server.on('upgrade',(req,socket)=>{
  const accept=createHash('sha1').update(req.headers['sec-websocket-key']+'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
  socket.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: '+accept+'\r\n\r\n');
  let pending=Buffer.alloc(0);
  socket.on('data',chunk=>{
    pending=Buffer.concat([pending,chunk]);
    while(pending.length>=6){
      const opcode=pending[0]&15;let length=pending[1]&127,offset=2;
      if(length===126){if(pending.length<8)return;length=pending.readUInt16BE(2);offset=4;}
      if(length===127){socket.destroy();return;}
      if(pending.length<offset+4+length)return;
      const mask=pending.subarray(offset,offset+4);offset+=4;const data=Buffer.from(pending.subarray(offset,offset+length));
      for(let i=0;i<data.length;i++)data[i]^=mask[i%4];
      pending=pending.subarray(offset+length);
      if(opcode===8){socket.end(Buffer.from([0x88,0]));return;}
      if(length<126)socket.write(Buffer.concat([Buffer.from([0x80|opcode,length]),data]));
      else{const header=Buffer.alloc(4);header[0]=0x80|opcode;header[1]=126;header.writeUInt16BE(length,2);socket.write(Buffer.concat([header,data]));}
    }
  });
});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
const address='http://127.0.0.1:'+server.address().port;
const manifest=JSON.parse(await readFile(join(fixture,'bbar.json'),'utf8'));manifest.permissions.push('http:'+address);
await writeFile(join(fixture,'bbar.json'),JSON.stringify(manifest));
const db=new DatabaseSync(join(data,'bbar.db'));
db.exec("CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')");
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id,JSON.stringify(manifest),fixture,1,'package');
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({theme:'dark',shortcut:'Ctrl+Alt+Shift+F10',launchAtLogin:false,hideOnBlur:true}));db.close();
let output='',main,page,child,client,receiver,receiverCommand;let receiverOutput='',receiverSequence=0;
const connections=[];const extraClients=[];
const report={build,dataDir:data,startedAt:new Date().toISOString(),checks:[]};
const check=(name,detail)=>{report.checks.push({name,status:'passed',detail});console.log('PASS '+name);};
const discover=()=>targets([data,join(process.env.LOCALAPPDATA,build.identifier)]);
const connection=async target=>{const value=await connect(target);connections.push(value);return value;};
const native=(action,args=[])=>spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(child.pid),'-Action',action,'-FunctionKey','10',...args],{windowsHide:true,encoding:'utf8'});
const show=()=>assert.equal(native('show-main').status,0);
const open=async()=>{
  show();const result=await main.invoke('execute_command',{id:'plugin:'+manifest.id+':main:open',query:''});
  const token=result.plugin.token;
  page=await connection(await until(async()=>(await discover()).find(t=>t.url.includes(token.slice(7))),'插件CDP'));
  await until(()=>page.evaluate('window.probe?.initialized===1&&probe.entries.length>0'),'插件初始化和首次进入');
  return token;
};
const evalPage=source=>page.evaluate(source);
const sdk=async(source,...values)=>evalPage('('+source+')('+values.map(value=>JSON.stringify(value)).join(',')+')');
try{
  child=spawn(executable,[],{windowsHide:true,env:{...process.env,BBAR_DATA_DIR:data,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'},stdio:['ignore','pipe','pipe']});
  child.stdout.on('data',chunk=>output+=chunk);child.stderr.on('data',chunk=>output+=chunk);
  main=await connection(await until(async()=>(await discover()).find(t=>t.type==='page'&&!t.url.includes('bbar-plugin')),'验收宿主'));
  await until(()=>main.evaluate('!!document.querySelector(".search-field input")'),'主界面');
  await main.invoke('set_window_hold',{enabled:true});
  if(!distributionOnly&&!desktopOnly){
  const id='plugin:'+manifest.id+':main:open';
  await main.invoke('set_instruction_preferences',{id:manifest.id,commandId:id,enabled:false,aliases:['独立别名']});
  await assert.rejects(()=>main.invoke('execute_command',{id,query:''}));
  await main.invoke('set_instruction_preferences',{id:manifest.id,commandId:id,enabled:true,aliases:['独立别名']});
  const instructions=await main.invoke('get_plugin_instructions',{id:manifest.id});
  assert.deepEqual(instructions.find(i=>i.commandId===id).aliases,['独立别名']);
  let token=await open();
  check('指令设置持久化与执行端禁用校验');

  const entries=await evalPage('probe.entries.length');
  await evalPage('window.retainedDraft="unsaved";bbar.back()');
  const background=await main.invoke('get_sessions');
  assert.ok(background.some(s=>s.session.token===token && s.lifecycle==="background"));
  assert.equal(await open(),token);
  assert.equal(await evalPage('retainedDraft'),'unsaved');
  assert.equal(await evalPage('probe.initialized'),1);
  assert.equal(await evalPage('probe.entries.length'),entries+1);
  check('异步初始化仅一次，后台重入保留同一页面和未保存内容');
  await sdk(async()=>{
    const snapshot=await bbar.features.list();
    await bbar.features.upsert({code:'bookmark',title:'验收书签',instructions:[{id:'open',label:'验收书签',trigger:{type:'command'}}]},snapshot.revision);
  });
  assert.ok((await main.invoke('get_plugin_instructions',{id:manifest.id})).some(item=>item.commandId==='plugin:'+manifest.id+':bookmark:open'));
  await sdk(async()=>{const snapshot=await bbar.features.list();await bbar.features.remove('bookmark',snapshot.revision);});
  assert.ok(!(await main.invoke('get_plugin_instructions',{id:manifest.id})).some(item=>item.commandId==='plugin:'+manifest.id+':bookmark:open'));
  const routed='plugin:'+manifest.id+':task:open';
  await main.invoke('set_instruction_routing',{id:manifest.id,commandId:routed,shortcut:null,panel:true,order:1,inputMode:'none'});
  assert.ok((await main.invoke('get_panel_commands')).some(item=>item.id===routed));
  await main.invoke('execute_panel_command',{id:routed});
  await until(()=>evalPage('probe.entries.at(-1).from==="panel"'),'面板来源');
  await sdk(async(id)=>bbar.redirect(id,{text:'redirect payload'}),routed);
  await until(()=>evalPage('probe.entries.at(-1).from==="redirect"&&probe.entries.at(-1).payload==="redirect payload"'),'跨入口跳转载荷');
  check('动态入口增删更新注册表，超级面板与插件跳转复用指令路由');

  await main.invoke('session_action',{token,action:'close'});
  assert.equal((await main.invoke('get_sessions')).length,0);
  await main.invoke('set_plugin_runtime_settings',{id:manifest.id,settings:{autoDetach:false,terminateOnExit:false,runAtStartup:false,allowSearchPush:true}});
  const results1=await main.invoke('get_dynamic_results',{query:'probe one',revision:100000});
  token=(await main.invoke('get_sessions'))[0].session.token;
  page=await connection(await until(async()=>(await discover()).find(t=>t.url.includes(token.slice(7))),'动态提供者CDP'));
  const results2=await main.invoke('get_dynamic_results',{query:'probe two',revision:100001});
  assert.equal(results1.length,1);assert.equal(results1[0].id,results2[0].id);
  await main.invoke('execute_command',{id:results2[0].id,query:'probe two'});
  assert.equal(await evalPage('probe.selections.at(-1).data.query'),'probe two');
  const slow=main.invoke('get_dynamic_results',{query:'probe slow',revision:100002});
  await pause(150);
  const fast=await main.invoke('get_dynamic_results',{query:'probe fast',revision:100003});
  assert.equal((await slow).length,0);assert.equal(fast[0].title,'probe fast result');
  check('动态结果身份稳定、未打开提供者激活、迟到请求取消');
  await main.invoke('cancel_dynamic_search',{revision:100004});

  await sdk(async()=>{
    const before=await bbar.documents.list();
    const next=await bbar.documents.commit([{type:'put',id:'note',value:{text:'中文'}},{type:'attach',id:'note',name:'附件.bin',mime:'application/octet-stream',data:new Uint8Array([0,128,255])}],before.revision);
    try{await bbar.documents.commit([{type:'put',id:'stale',value:1}],before.revision);throw new Error('stale committed');}catch(error){if(error.code!=='STATE_CONFLICT')throw error;}
    const attachment=await bbar.documents.attachment('note','附件.bin');
    if([...attachment.data].join(',')!=='0,128,255')throw new Error('attachment mismatch');
    try{await bbar.documents.commit([{type:'put',id:'rollback',value:1},{type:'attach',id:'missing',name:'x.bin',mime:'x',data:new Uint8Array([1])}],next.revision);}catch(error){if(error.code!=='NOT_FOUND')throw error;}
    if((await bbar.documents.list()).documents.some(x=>x.id==='rollback'))throw new Error('atomicity failed');
  });
  check('文档附件二进制一致、CAS冲突和批次失败回滚');

  await sdk(async()=>{
    window.directory=await bbar.directory.space('data');
    window.directoryEvents=[];bbar.directory.onChange(event=>directoryEvents.push(event));
    window.watcher=await bbar.directory.watch(directory.id);
    await bbar.directory.write(directory.id,'中文.txt',new TextEncoder().encode('平台测试'),{truncate:true});
    const file=await bbar.directory.open(directory.id,'中文.txt');
    const bytes=await bbar.files.readBytes(file.id);
    if(new TextDecoder().decode(bytes)!=='平台测试')throw new Error('read mismatch');
    try{await bbar.directory.stat(directory.id,'../outside');throw new Error('escaped');}catch(error){if(error.code!=='INVALID_ARGUMENT'&&error.code!=='PERMISSION_DENIED')throw error;}
    window.savedGrant=await bbar.directory.remember(directory.id,'验收目录');
  });
  await until(()=>evalPage('directoryEvents.some(e=>e.paths?.some(p=>p.includes("中文.txt")))'),'目录变更通知');
  check('授权目录分块读写、中文路径、越界拒绝和监听事件');

  const upload=await sdk(async(address)=>{
    const bytes=new Uint8Array(256*1024).fill(123);
    for(let i=0;i<40;i++)await bbar.directory.write(directory.id,'large.bin',bytes,{offset:i*bytes.length,truncate:i===0});
    const file=await bbar.directory.open(directory.id,'large.bin');
    const stream=await bbar.net.open(address+'/upload',{method:'POST',bodyFile:file.id,progressId:'upload'});
    let text='';while(true){const chunk=await bbar.net.read(stream.id);text+=new TextDecoder().decode(chunk.data);if(chunk.done)break;}return JSON.parse(text);
  },address);
  assert.equal(upload.bytes,10*1024*1024);assert.equal(upload.sha256,createHash('sha256').update(Buffer.alloc(10*1024*1024,123)).digest('hex'));
  const download=await sdk(async(address)=>{
    return bbar.net.download(address+'/binary',directory.id,'download.bin',{progressId:'download'});
  },address);
  assert.equal(download.bytes,responseBytes.length);
  assert.equal(createHash('sha256').update(await readFile(join(data,'plugin-data',manifest.id,'data','download.bin'))).digest('hex'),createHash('sha256').update(responseBytes).digest('hex'));
  check('10MiB文件上传与6MiB流式下载逐字节校验');
  await sdk(async()=>{
    await bbar.directory.mkdir(directory.id,'copy-source');
    await bbar.directory.write(directory.id,'copy-source/中文.txt',new TextEncoder().encode('recursive'),{truncate:true});
    await bbar.directory.copy(directory.id,'copy-source',directory.id,'copy-target');
    const file=await bbar.directory.open(directory.id,'copy-target/中文.txt');
    if(new TextDecoder().decode(await bbar.files.readBytes(file.id))!=='recursive')throw new Error('copy mismatch');
    try{await bbar.directory.copy(directory.id,'copy-source',directory.id,'copy-source/self');throw new Error('self copied');}catch(error){if(error.code!=='INVALID_ARGUMENT')throw error;}
    const controller=new AbortController();controller.abort();
    try{await bbar.directory.copy(directory.id,'large.bin',directory.id,'cancelled-copy.bin',{signal:controller.signal});throw new Error('cancelled copy ran');}catch(error){if(error.code!=='CANCELLED')throw error;}
  });
  await assert.rejects(()=>readFile(join(data,'plugin-data',manifest.id,'data','cancelled-copy.bin')),error=>error.code==='ENOENT');
  check('真实SDK目录递归复制、拒绝复制自身与取消不发布半成品');

  const network=await sdk(async(address)=>{
    const controller=new AbortController();
    const response=await bbar.net.open(address+'/slow');
    const wait=bbar.net.read(response.id,{signal:controller.signal}).then(()=>({bad:true}),error=>({code:error.code}));
    setTimeout(()=>controller.abort(),60);const cancelled=await wait;await bbar.net.close(response.id);
    const redirect=await bbar.net.open(address+'/redirect');await bbar.net.close(redirect.id);
    const socket=await bbar.net.socketOpen(address.replace('http:','ws:')+'/echo');
    const first=bbar.net.socketRead(socket.id);await bbar.net.socketSend(socket.id,'hello');
    const text=await first;
    const second=bbar.net.socketRead(socket.id);await bbar.net.socketSend(socket.id,new Uint8Array([0,255,5]));
    const binary=await second;
    const last=bbar.net.socketRead(socket.id).then(()=>({bad:true}),error=>({code:error.code}));
    await bbar.net.socketClose(socket.id);
    return {cancelled,redirect:redirect.status,text,binary:[...binary.data],closed:await last};
  },address);
  assert.equal(network.cancelled.code,'CANCELLED');assert.equal(network.redirect,302);assert.equal(network.text.text,'hello');assert.deepEqual(network.binary,[0,255,5]);assert.equal(network.closed.code,'CANCELLED');
  check('HTTP取消/重定向、WebSocket同时收发/二进制/关闭唤醒');

  await main.invoke('save_ai_provider',{configuration:{id:'fixture',name:'本机模型夹具',baseUrl:address,model:'fixture'},token:'fixture-secret'});
  const ai=await sdk(async()=>{
    const normal=await bbar.ai.complete({provider:'fixture',messages:[{role:'user',content:'hello'}],tools:[{type:'function',function:{name:'echo',parameters:{type:'object'}}}]});
    let text='';for await(const chunk of bbar.ai.stream({provider:'fixture',messages:[{role:'user',content:'stream'}]}))text+=chunk.choices[0].delta.content;
    const controller=new AbortController();const slow=bbar.ai.complete({provider:'fixture',messages:[{role:'user',content:'slow'}],signal:controller.signal}).catch(error=>error.code);setTimeout(()=>controller.abort(),80);
    return {normal,text,cancelled:await slow,models:await bbar.ai.models('fixture')};
  });
  assert.equal(ai.text,'你好');assert.equal(ai.normal.choices[0].message.tool_calls[0].function.name,'echo');assert.equal(ai.cancelled,'CANCELLED');
  check('模型列表、普通/流式/工具调用与响应体阶段取消');

  await sdk(async()=>{
    const bytes=await bbar.desktop.capture({x:0,y:0,width:32,height:24});
    await bbar.directory.write(directory.id,'capture.png',bytes,{truncate:true});
    const file=await bbar.directory.open(directory.id,'capture.png');
    const output=await bbar.media.image(file.id,[{type:'resize',width:16,height:12},{type:'rotate',degrees:90}]);
    if(output.width!==12||output.height!==16)throw new Error('image dimensions');
    await bbar.directory.write(directory.id,'output.png',output.data,{truncate:true});
  });
  const png=await readFile(join(data,'plugin-data',manifest.id,'data','output.png'));assert.equal(png.readUInt32BE(16),12);assert.equal(png.readUInt32BE(20),16);
  check('真实屏幕截图和图像变换结果由PNG头复核');

  await sdk(async(commandId)=>{
    for(const name of ['echo','wait'])await bbar.tools.register({name,title:name,description:'验收工具',commandId,inputSchema:{type:'object',properties:{text:{type:'string'}},required:['text']},outputSchema:{type:'object',properties:{echoed:{type:'string'},initialized:{type:'integer'}},required:['echoed','initialized']}});
  },'plugin:'+manifest.id+':task:open');
  for(const name of ['echo','wait'])await main.invoke('set_tool_enabled',{pluginId:manifest.id,name,enabled:true});
  await main.invoke('session_action',{token,action:'close'});
  const status=await main.invoke('set_mcp_server',{enabled:true});
  const mcpHeaders=(await main.invoke('get_mcp_connection')).configuration.mcpServers.bbar.headers;
  client=new Client({name:'bBar-standard-client-acceptance',version:'1.0.0'});
  await client.connect(new StreamableHTTPClientTransport(new URL(status.url),{requestInit:{headers:mcpHeaders}}));
  const listed=await client.listTools();assert.equal(listed.tools.length,2);
  const progress=[];
  const result=await client.callTool({name:manifest.id+'__echo',arguments:{text:'MCP中文'}},undefined,{onprogress:value=>progress.push(value)});
  assert.equal(result.structuredContent.echoed,'MCP中文');assert.equal(result.structuredContent.initialized,1);assert.ok(progress.some(p=>p.progress===1));
  const controller=new AbortController();const pending=client.callTool({name:manifest.id+'__wait',arguments:{text:'cancel'}},undefined,{signal:controller.signal});setTimeout(()=>controller.abort(),100);await assert.rejects(()=>pending);
  await until(async()=>(await main.invoke('get_mcp_status')).activeRequests.length===0,'MCP取消清理');
  const isolated=[];
  for(let i=0;i<2;i++){
    const other=new Client({name:'bbar-isolation-'+i,version:'1.0.0'});extraClients.push(other);
    const transport=new StreamableHTTPClientTransport(new URL(status.url),{requestInit:{headers:mcpHeaders}});await other.connect(transport);
    isolated.push({client:other,transport,controller:new AbortController()});
  }
  assert.notEqual(isolated[0].transport.sessionId,isolated[1].transport.sessionId);
  const pendingIsolated=isolated.map(({client,controller})=>client.callTool({name:manifest.id+'__wait',arguments:{text:'isolation'}},undefined,{signal:controller.signal}).then(value=>({value}),error=>({error:error.message})));
  await until(async()=>(await main.invoke('get_mcp_status')).activeRequests.length===2,'两个客户端同序号请求');
  isolated[0].controller.abort();assert.ok((await pendingIsolated[0]).error);
  await until(async()=>(await main.invoke('get_mcp_status')).activeRequests.length===1,'取消不跨客户端');
  await main.invoke('set_tool_enabled',{pluginId:manifest.id,name:'wait',enabled:false});
  assert.equal((await pendingIsolated[1]).value.isError,true);
  await until(async()=>(await main.invoke('get_mcp_status')).activeRequests.length===0,'工具停用取消正在执行的请求');
  assert.equal((await fetch(status.url,{method:'POST',headers:{...mcpHeaders,'Content-Type':'application/json'},body:JSON.stringify({jsonrpc:'2.0',id:1,method:'tools/list'})})).status,400);
  assert.equal((await fetch(status.url,{method:'POST',headers:{'Content-Type':'application/json','Origin':'http://example.invalid'},body:JSON.stringify({jsonrpc:'2.0',id:1,method:'initialize'})})).status,403);
  for(const other of extraClients)await other.close();extraClients.length=0;
  await client.close();client=null;await main.invoke('set_mcp_server',{enabled:false});
  check('标准MCP发现、按需启动、Schema、进度、客户端取消隔离与工具停用');

  token=await open();
  await sdk(async(commandId)=>bbar.schedules.propose({id:'once',commandId,at:new Date(Date.now()+2200).toISOString()}),'plugin:'+manifest.id+':task:open');
  const tasks=await main.invoke('get_schedules');assert.equal(tasks.find(x=>x.task.id==='once').task.approved,false);
  await main.invoke('schedule_action',{pluginId:manifest.id,id:'once',action:'approve'});
  await main.invoke('session_action',{token,action:'close'});
  await until(async()=>(await main.invoke('get_schedules')).find(x=>x.task.id==='once')?.task.state==='completed','批准任务启动未运行插件',15000);
  check('一次任务必须用户批准，到期启动插件并记录完成');

  token=await open();
  const grants=await main.invoke('get_directory_grants');
  await main.invoke('revoke_directory_grant',{pluginId:manifest.id,id:grants[0].grant.id});
  assert.equal((await main.invoke('get_sessions')).length,0);
  token=await open();assert.equal((await evalPage('bbar.directory.grants()')).length,0);
  check('撤销目录授权同步结束实例及旧句柄');

  if(process.env.BBAR_FFMPEG){
    await main.invoke('configure_media',{path:resolve(process.env.BBAR_FFMPEG)});
    const job=await sdk(async()=>{
      window.directory=await bbar.directory.space('data');
      return bbar.desktop.recordStart({rectangle:{x:0,y:0,width:320,height:240},directory:directory.id,path:'record.mp4',fps:5,seconds:2});
    });
    await until(async()=>{const current=(await main.invoke('get_media_jobs')).find(x=>x.id===job.id);if(current?.state==='failed')throw new Error(current.message);return current?.state==='completed';},'FFmpeg屏幕录制',20000);
    const source=join(data,'plugin-data',manifest.id,'data','record.mp4');
    const decode=spawnSync(process.env.BBAR_FFMPEG,['-v','error','-i',source,'-f','null','-'],{windowsHide:true,encoding:'utf8'});assert.equal(decode.status,0,decode.stderr);
    check('FFmpeg真实2秒录屏，标准解码器复核输出');
    const converted=await sdk(async()=>{
      const file=await bbar.directory.open(directory.id,'record.mp4');
      return bbar.media.start({id:file.id,directory:directory.id,path:'转换测试.gif',preset:'gif'});
    });
    await until(async()=>{const current=(await main.invoke('get_media_jobs')).find(x=>x.id===converted.id);if(current?.state==='failed')throw new Error(current.message);return current?.state==='completed';},'视频转GIF',20000);
    const gif=await readFile(join(data,'plugin-data',manifest.id,'data','转换测试.gif'));
    assert.match(gif.subarray(0,6).toString(),/^GIF8[79]a$/);
    const cancelled=await sdk(async()=>{
      const file=await bbar.directory.open(directory.id,'record.mp4');
      const job=await bbar.media.start({id:file.id,directory:directory.id,path:'cancelled.mp4',preset:'mp4'});
      await bbar.media.cancel(job.id);return job;
    });
    await until(async()=>{const current=(await main.invoke('get_media_jobs')).find(x=>x.id===cancelled.id);if(current?.state==='failed')throw new Error(current.message);return current?.state==='cancelled';},'转换取消');
    await assert.rejects(()=>readFile(join(data,'plugin-data',manifest.id,'data','cancelled.mp4')),error=>error.code==='ENOENT');
    check('中文路径视频转GIF由文件头复核，转换取消不留下输出');
  }
  await main.invoke('remove_ai_provider',{id:'fixture'});
  }


  if(desktopOnly){
    const receiverRoot=join(root,'receiver');await mkdir(receiverRoot);
    receiver=spawn('powershell.exe',['-STA','-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/desktop-test-receiver.ps1'),'-Directory',receiverRoot],{windowsHide:true,stdio:['ignore','pipe','pipe']});
    receiver.stderr.on('data',chunk=>receiverOutput+=chunk);
    const receiverReady=await until(async()=>{try{return JSON.parse(await readFile(join(receiverRoot,'ready.json'),'utf8'));}catch(error){if(receiver.exitCode!==null)throw new Error(receiverOutput);if(error.code!=='ENOENT')throw error;}},'专用接收窗口');
    receiverCommand=async(op,args={})=>{
      const id=String(++receiverSequence);
      await writeFile(join(receiverRoot,'command-'+id+'.json'),JSON.stringify({id,op,...args}));
      return until(async()=>{try{const response=JSON.parse(await readFile(join(receiverRoot,'response-'+id+'.json'),'utf8'));if(response.id!==id)return;if(response.error)throw new Error(response.error);return {value:response.value};}catch(error){if(error.code!=='ENOENT'&&error.code!=='EBUSY'&&!(error instanceof SyntaxError))throw error;}},'接收窗口 '+op).then(result=>result.value);
    };
    await receiverCommand('focus');
    native('show-main');
    await open();
    await evalPage('bbar.clipboard.writeText("bBar clipboard fixture")');
    assert.equal((await receiverCommand('checkClipboard',{text:'bBar clipboard fixture'})).textMatches,true);
    assert.equal(await evalPage('bbar.clipboard.readText()'),'bBar clipboard fixture');
    await sdk(async()=>{
      window.dir=await bbar.directory.space('data');
      await bbar.directory.write(dir.id,'拖出测试.txt',new TextEncoder().encode('bBar drag fixture'),{truncate:true});
      window.testFile=await bbar.directory.open(dir.id,'拖出测试.txt');
      await bbar.desktop.copyFiles([testFile.id]);
    });
    assert.equal((await receiverCommand('checkClipboard')).files,1);
    const image=await sdk(async()=>{
      const bytes=await bbar.desktop.capture({x:50,y:80,width:20,height:20});
      await bbar.desktop.copyImage(bytes);
      const image=await bbar.desktop.readImage();return image.size;
    });
    assert.ok(image>0);
    const copied=await receiverCommand('checkClipboard');assert.equal(copied.imageWidth,20);assert.equal(copied.imageHeight,20);
    check('文本、文件、图片真实系统剪贴板读写；测试后恢复原内容');

    await main.invoke('hide_window');
    await receiverCommand('focus');
    assert.equal((await receiverCommand('state')).focused,true,'接收窗口焦点');
    assert.equal((await receiverCommand('state')).foreground,true,'接收窗口前台');
    native('show-main');
    assert.equal(await evalPage('bbar.desktop.window().then(value=>value.handle)'),receiverReady.handle,'回填捕获的窗口应为专用接收窗口');
    const result=await evalPage('bbar.desktop.paste("bBar paste fixture")');
    assert.equal(result.sent,true);assert.equal(result.targetAccepted,null);
    await receiverCommand('checkClipboard',{text:'bBar paste fixture'});
    await until(async()=>(await receiverCommand('state')).text==='bBar paste fixture','回填专用文本框').catch(async error=>{error.message+=' '+JSON.stringify(await receiverCommand('state'));throw error;});
    check('呼出前外部目标恢复焦点，真实Ctrl+V写入专用接收窗口');
    show();
    await main.invoke('execute_command',{id:'plugin:'+manifest.id+':main:open',query:''});
    await evalPage('window.selectionPromise=bbar.desktop.selectRegion();void 0');
    const selectionTarget=await until(async()=>(await discover()).find(t=>t.url.includes('window=screen')),'选区覆盖窗');
    const overlay=await connection(selectionTarget);
    await until(()=>overlay.evaluate('!!document.querySelector(".screen-overlay")'),'覆盖窗UI');
    const scale=await overlay.evaluate('devicePixelRatio');
    await overlay.send('Input.dispatchMouseEvent',{type:'mousePressed',x:60,y:70,button:'left',clickCount:1});
    await overlay.send('Input.dispatchMouseEvent',{type:'mouseMoved',x:160,y:150,button:'left',buttons:1});
    await overlay.send('Input.dispatchMouseEvent',{type:'mouseReleased',x:160,y:150,button:'left',clickCount:1});
    const rectangle=await evalPage('selectionPromise');
    assert.equal(rectangle.width,Math.round(100*scale));assert.equal(rectangle.height,Math.round(80*scale));
    await until(async()=>(await discover()).every(t=>!t.url.includes('window=screen')),'选区窗回收');
    await evalPage('window.cancelSelection=bbar.desktop.selectRegion();void 0');
    const cancelOverlay=await connection(await until(async()=>(await discover()).find(t=>t.url.includes('window=screen')),'取消选区覆盖窗'));
    await until(()=>cancelOverlay.evaluate('!!document.querySelector(".screen-overlay")'),'取消覆盖窗UI');
    await cancelOverlay.send('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    assert.equal(await evalPage('cancelSelection'),null);
    check('真实覆盖窗拖动选区坐标、Esc取消和覆盖窗清理',{scale,rectangle});

    show();await receiverCommand('clear');
    const bounds=await evalPage('({x:screenX+innerWidth/2,y:screenY+innerHeight/2})');
    await receiverCommand('press',bounds);
    await evalPage('window.dragged=bbar.desktop.dragFiles([testFile.id]);void 0');
    await pause(150);await receiverCommand('drop');
    const dropped=await evalPage('dragged');
    assert.equal(dropped.dropped,true);
    const received=await receiverCommand('state');assert.equal(received.dropped.length,1);assert.ok(received.dropped[0].endsWith('拖出测试.txt'));
    check('OLE真实文件拖出到外部接收窗口');
    show();
    await evalPage('window.notificationEvents=[];bbar.desktop.onNotification(value=>notificationEvents.push(value));void 0');
    const notify=await evalPage('bbar.desktop.notify({title:"bBar SDK 通知验收",body:"仅用于本机短测",actions:[{id:"done",label:"验收动作"}]})');
    assert.ok(notify.id);
    const action=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/notification-test-action.ps1')],{windowsHide:true,encoding:'utf8',timeout:15000});
    if(action.status===0){
      await until(()=>evalPage('notificationEvents.some(event=>event.id==='+JSON.stringify(notify.id)+'&&event.action==="done")'),'系统通知动作回调');
      check('Windows通知实际动作点击回传所属插件');
    }else if(action.status===2){
      report.checks.push({name:'Windows通知实际动作点击',status:'not-run',detail:'系统未显示可操作横幅；未修改系统通知设置'});
    }else{throw new Error(action.stderr||String(action.error||'通知验收失败'));}
    await evalPage('bbar.desktop.dismissNotification('+JSON.stringify(notify.id)+')');
    check('系统通知创建与主动撤销');
    const environment=await evalPage('bbar.desktop.environment()');assert.equal(environment.os,'windows');assert.ok(environment.locale);
    const deviceId=await evalPage('bbar.desktop.deviceId()');assert.match(deviceId,/^[0-9a-f]{64}$/);
    assert.equal(await evalPage('bbar.desktop.deviceId()'),deviceId);
    check('真实系统环境、区域设置和插件隔离设备标识');
    const routed='plugin:'+manifest.id+':task:open';
    const routing={id:manifest.id,commandId:routed,shortcut:'Ctrl+Alt+Shift+F9',panel:true,order:0,inputMode:'none'};
    await main.invoke('set_instruction_routing',routing);
    await assert.rejects(()=>main.invoke('set_instruction_routing',{...routing,commandId:'plugin:'+manifest.id+':main:open'}));
    await main.invoke('hide_window');await receiverCommand('focus');await receiverCommand('shortcut');
    await until(()=>evalPage('probe.entries.at(-1).from==="hotkey"'),'真实指令快捷键');
    await main.invoke('set_instruction_routing',{...routing,shortcut:null});
    check('真实全局指令快捷键触发后台入口，冲突设置保留原快捷键');
    await receiverCommand('close');receiverCommand=null;
  }

  if(!desktopOnly){
  const catalogRoot=join(root,'catalog');await mkdir(catalogRoot);
  const packageRoot=join(root,'catalog-package');await mkdir(packageRoot);
  await writeFile(join(packageRoot,'index.html'),'<!doctype html><meta charset="utf-8"><script src="app.js"></script>');
  await writeFile(join(packageRoot,'app.js'),'bbar.onReady(()=>{});');
  const catalogId='test.bbar.catalog';
  const catalogManifest={schemaVersion:2,id:catalogId,name:'签名目录验收',description:'本机验收包',version:'1.0.0',engines:{bbar:'>=0.1.0-alpha.29, <1.0.0',api:'2'},main:'index.html',permissions:['storage:plugin'],features:[{code:'open',title:'目录验收',instructions:[{id:'open',label:'目录验收',trigger:{type:'command'}}]}]};
  const runTool=(cmd,args)=>{const result=spawnSync(cmd,args,{windowsHide:true,encoding:'utf8'});assert.equal(result.status,0,result.stderr||result.stdout);return result.stdout;};
  const cli=resolve('bbar-plugin-dev/target/debug/bbar-plugin.exe');
  runTool(process.execPath,['scripts/catalog-tool.mjs','keygen','--out',join(root,'signing')]);
  const entries=[];
  for(const version of ['1.0.0','1.1.0']){
    catalogManifest.version=version;
    catalogManifest.permissions=version==='1.1.0'?['storage:plugin','clipboard:write']:['storage:plugin'];
    await writeFile(join(packageRoot,'bbar.json'),JSON.stringify(catalogManifest));
    const filename=version+'.bbar';
    runTool(cli,['pack',packageRoot,'--out',join(catalogRoot,filename)]);
    catalogFiles.set('/'+filename,await readFile(join(catalogRoot,filename)));
    entries.push({id:catalogId,name:catalogManifest.name,version,description:catalogManifest.description,publisher:'本机测试发布者',url:address+'/'+filename,path:filename,engines:catalogManifest.engines.bbar});
  }
  const entriesPath=join(catalogRoot,'entries.json');await writeFile(entriesPath,JSON.stringify(entries));
  const catalogPath=join(catalogRoot,'catalog.json');
  runTool(process.execPath,['scripts/catalog-tool.mjs','sign','--input',entriesPath,'--key',join(root,'signing','private.pem'),'--out',catalogPath]);
  catalogFiles.set('/catalog.json',await readFile(catalogPath));
  const publicKey=(await readFile(join(root,'signing','public.txt'),'utf8')).trim();
  await main.invoke('save_catalog_source',{source:{id:'fixture',name:'本机签名目录',url:address+'/catalog.json',publicKey}});
  const catalog=await main.invoke('fetch_catalog',{sourceId:'fixture'});assert.equal(catalog.length,2);
  const preview=await main.invoke('download_catalog_plugin',{sourceId:'fixture',id:catalogId,version:'1.0.0',requestId:'install-one'});
  await main.invoke('install_plugin',{token:preview.token,approvedPermissions:preview.plugin.permissions});
  show();const initial=await main.invoke('execute_command',{id:'plugin:'+catalogId+':open:open',query:''});
  const catalogPage=await connection(await until(async()=>(await discover()).find(t=>t.url.includes(initial.plugin.token.slice(7))),'已安装签名插件'));
  await until(()=>catalogPage.evaluate('!!window.bbar'),'签名插件SDK');
  await catalogPage.evaluate('bbar.storage.set("keep","保留数据")');
  const upgrade=await main.invoke('download_catalog_plugin',{sourceId:'fixture',id:catalogId,version:'1.1.0',requestId:'install-two'});
  assert.equal(upgrade.existingVersion,'1.0.0');assert.ok(upgrade.plugin.permissions.includes('clipboard:write'));
  await assert.rejects(()=>main.invoke('install_plugin',{token:upgrade.token,approvedPermissions:['storage:plugin']}));
  const approved=await main.invoke('download_catalog_plugin',{sourceId:'fixture',id:catalogId,version:'1.1.0',requestId:'install-approved'});
  await main.invoke('install_plugin',{token:approved.token,approvedPermissions:approved.plugin.permissions});
  const history=await main.invoke('get_plugin_history',{id:catalogId});
  const previous=history.find(item=>item.version==='1.0.0'||item.plugin?.version==='1.0.0');
  assert.ok(previous,JSON.stringify(history));
  await main.invoke('rollback_plugin',{id:catalogId,historyId:previous.id,approvedPermissions:['storage:plugin'],restoreData:false});
  const database=new DatabaseSync(join(data,'bbar.db'));
  assert.equal(JSON.parse(database.prepare('SELECT manifest FROM plugins WHERE id=?').get(catalogId).manifest).version,'1.0.0');
  assert.equal(JSON.parse(database.prepare('SELECT value FROM plugin_kv WHERE plugin_id=? AND key=?').get(catalogId,'keep').value),'保留数据');database.close();
  const tampered=JSON.parse(await readFile(catalogPath,'utf8'));tampered.entries[0].publisher='篡改来源';catalogFiles.set('/catalog.json',Buffer.from(JSON.stringify(tampered)));
  await assert.rejects(()=>main.invoke('fetch_catalog',{sourceId:'fixture'}));
  catalogFiles.set('/catalog.json',await readFile(catalogPath));await main.invoke('fetch_catalog',{sourceId:'fixture'});
  const originalPackage=catalogFiles.get('/1.0.0.bbar');catalogFiles.set('/1.0.0.bbar',Buffer.concat([originalPackage,Buffer.from('tampered')]));
  await assert.rejects(()=>main.invoke('download_catalog_plugin',{sourceId:'fixture',id:catalogId,version:'1.0.0',requestId:'tampered'}));
  check('签名目录真实下载、安装、权限扩展审核、保数据回退及目录/包篡改拒绝');

  }
  show();
  await until(()=>main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'),'管理入口可用');
  await main.evaluate('document.querySelector(".brand-button").click()');
  await until(()=>main.evaluate('!!document.querySelector(".sidebar")'),'管理界面');
  await main.evaluate('Array.from(document.querySelectorAll(".sidebar button")).find(button=>button.textContent.includes("扩展服务")).click()');
  await until(()=>main.evaluate('!!document.querySelector(".extension-services")'),'扩展服务页面');
  for(const label of ['自动任务','媒体处理','AI 服务','工具与 MCP','目录授权']){
    await main.evaluate('Array.from(document.querySelectorAll(".service-tabs button")).find(button=>button.textContent.includes('+JSON.stringify(label)+')).click()');
    await pause(150);
    assert.equal(await main.evaluate('document.querySelector(".extension-services .plugin-inline-error")?.textContent??""'),'');
  }
  await main.evaluate('document.querySelector(".service-tabs button").click()');
  const screenshot=await main.send('Page.captureScreenshot',{format:'png'});
  await writeFile(join(root,'extension-services.png'),Buffer.from(screenshot.data,'base64'));
  report.passed=true;
}catch(error){report.passed=false;report.error=error.stack;console.error(error);process.exitCode=1;}
finally{
  if(receiverCommand)await receiverCommand("close").catch(()=>{});
  if(receiver)await Promise.race([new Promise(resolve=>receiver.once("exit",resolve)),pause(1000)]);
  if(client)await client.close().catch(()=>{});
  for(const other of extraClients)await other.close().catch(()=>{});
  if(main)await main.invoke('remove_ai_provider',{id:'fixture'}).catch(()=>{});
  for(const item of connections)item.socket.close();
  if(child?.pid)spawnSync('taskkill.exe',['/PID',String(child.pid),'/T','/F'],{windowsHide:true,stdio:'ignore'});
  await rm(join(process.env.APPDATA,'Microsoft','Windows','Start Menu','Programs','bBar ('+build.identifier+').lnk'),{force:true});
  spawnSync('reg.exe',['delete','HKCU\\Software\\Classes\\AppUserModelId\\'+build.identifier,'/f'],{windowsHide:true,stdio:'ignore'});
  for(const socket of sockets)socket.destroy();
  await new Promise(resolve=>server.close(resolve));
  report.finishedAt=new Date().toISOString();await writeFile(join(root,'report.json'),JSON.stringify(report,null,2));await writeFile(join(root,'host.log'),output);
  console.log('报告：'+join(root,'report.json'));
}
