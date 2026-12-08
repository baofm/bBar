import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { resolve, join } from 'node:path'
import { createHash } from 'node:crypto'
import { DatabaseSync } from 'node:sqlite'
import { Client } from '@modelcontextprotocol/sdk/client/index.js'
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js'
import { connect, targets, until } from './lib/webview-test.mjs'

const build = JSON.parse(await readFile('debug-review/build.json', 'utf8'))
assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
const executable = resolve('debug-review/bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
const root = resolve(`artifacts/mcp/run-${Date.now()}`), data = join(root, 'data'), plugin = join(root, 'plugin')
await Promise.all([data, plugin].map(path => mkdir(path, { recursive: true })))
const commandId = 'plugin:test.bbar.mcp-tools:main:open'
const inputSchema = { type: 'object', properties: { text: { type: 'string' }, bad: { type: 'boolean' } }, required: ['text'], additionalProperties: false }
const outputSchema = { type: 'object', properties: { text: { type: 'string' }, initialized: { type: 'integer' } }, required: ['text', 'initialized'], additionalProperties: false }
const manifest = { schemaVersion: 2, id: 'test.bbar.mcp-tools', name: 'MCP 验收插件', version: '1.0.0', main: 'index.html', engines: { bbar: '>=0.1.1, <1.0.0', api: '2' }, permissions: ['tools:register'], features: [{ code: 'main', title: 'MCP 测试', background: true, instructions: [{ id: 'open', label: 'MCP 测试', trigger: { type: 'command' } }] }], tools: ['echo', 'wait'].map(name => ({ name, title: name === 'echo' ? '回显文字' : '可取消任务', description: '隔离的 MCP 验收工具', commandId, inputSchema, outputSchema })) }
await writeFile(join(plugin, 'bbar.json'), JSON.stringify(manifest))
await writeFile(join(plugin, 'index.html'), '<!doctype html><meta charset="utf-8"><p>MCP 验收工具</p><script src="app.js"></script>')
await writeFile(join(plugin, 'app.js'), `let initialized=0;bbar.onReady(()=>{initialized++});bbar.tools.onCall(async({name,arguments:args,signal,reportProgress})=>{if(name==='wait')await new Promise((resolve,reject)=>{const timer=setTimeout(resolve,30000);signal.addEventListener('abort',()=>{clearTimeout(timer);reject(new Error('cancelled'))},{once:true})});await reportProgress({progress:1,total:1,message:'完成'});return args.bad?{text:1}:{text:args.text,initialized}});`)
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec("CREATE TABLE settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);CREATE TABLE plugins(id TEXT PRIMARY KEY,manifest TEXT NOT NULL,root TEXT NOT NULL,enabled INTEGER NOT NULL,source_type TEXT NOT NULL);CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL);INSERT INTO metadata VALUES('bundled-seeded','1')")
db.prepare('INSERT INTO plugins VALUES(?,?,?,?,?)').run(manifest.id, JSON.stringify(manifest), plugin, 1, 'package')
db.prepare('INSERT INTO settings VALUES(1,?)').run(JSON.stringify({ theme: 'dark', shortcut: 'Ctrl+Alt+Shift+F10', hideOnBlur: false, launchAtLogin: false, autoPasteSeconds: -1, superPanel: { masterEnabled: false } })); db.close()
const report = { build, checks: [], startedAt: new Date().toISOString() }
let host, main, log = ''
const connections = [], clients = []
const check = name => { report.checks.push(name); console.log(`PASS ${name}`) }
const discover = () => targets([data, join(process.env.LOCALAPPDATA, build.identifier)])
async function start() {
  host = spawn(executable, [], { windowsHide: true, env: { ...process.env, BBAR_DATA_DIR: data, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=0' }, stdio: ['ignore','pipe','pipe'] })
  host.stdout.on('data', bytes => log += bytes); host.stderr.on('data', bytes => log += bytes)
  main = await connect(await until(async () => (await discover()).find(target => target.type === 'page' && !target.url.includes('window=') && !target.url.includes('bbar-plugin')), '宿主页面'))
  connections.push(main)
  await until(() => main.evaluate('!!document.querySelector(".brand-button")'), '宿主就绪')
}
function stop() {
  for (const connection of connections.splice(0)) connection.socket.close()
  if (host?.exitCode === null) spawnSync('taskkill.exe', ['/PID', String(host.pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' })
}
async function client(config) {
  const value = new Client({ name: 'bbar-mcp-test', version: '1.0.0' })
  const transport = new StreamableHTTPClientTransport(new URL(config.url), { requestInit: { headers: config.headers } })
  await value.connect(transport); clients.push(value); return value
}
async function settingsPage() {
  const native = spawnSync('powershell.exe', ['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts/window-test-native.ps1'),'-ProcessId',String(host.pid),'-Action','show-main','-FunctionKey','10'], { windowsHide: true, encoding: 'utf8' })
  assert.equal(native.status,0,native.stderr)
  await main.evaluate('document.querySelector(".brand-button").click()')
  await until(() => main.evaluate('!!document.querySelector(".sidebar")'), '设置菜单')
  await main.evaluate(`[...document.querySelectorAll('.sidebar button')].find(button=>button.textContent.includes('扩展服务')).click()`)
  await until(() => main.evaluate('!!document.querySelector(".service-tabs")'), '扩展服务')
  await main.evaluate(`[...document.querySelectorAll('.service-tabs button')].find(button=>button.textContent.includes('MCP')).click()`)
  await until(() => main.evaluate('!!document.querySelector(".mcp-manager") && !!document.querySelector(".mcp-summary")'), 'MCP管理页')
}
try {
  await start()
  assert.equal((await main.invoke('get_sessions')).length,0)
  const tools = await main.invoke('get_tools')
  assert.equal(tools.length,2); assert.ok(tools.every(entry => entry.tool.fromManifest && !entry.tool.enabled))
  check('插件从未打开，静态工具已发现且默认不开放')
  await settingsPage()
  await writeFile(join(root,'settings-dark.png'),Buffer.from((await main.send('Page.captureScreenshot')).data,'base64'))
  await main.evaluate(`[...document.querySelectorAll('.mcp-manager button')].find(button=>button.textContent.includes('连接 AI Agent')).click()`)
  await until(() => main.evaluate('!!document.querySelector(".mcp-connection pre")'), '连接对话框')
  let connection = await main.invoke('get_mcp_connection')
  assert.equal(connection.clients[0].id,'claude-code')
  const secret = connection.configuration.mcpServers.bbar.headers.Authorization
  assert.ok(!(await main.evaluate('document.querySelector(".mcp-connection").textContent')).includes(secret))
  await writeFile(join(root,'connection-masked.png'),Buffer.from((await main.send('Page.captureScreenshot')).data,'base64'))
  await main.evaluate('document.querySelector("[aria-label=关闭对话框]").click()')
  check('管理页、密钥遮罩和客户端发现正常；配置写入逻辑由临时目录单测覆盖')
  let status = await main.invoke('set_mcp_server',{enabled:true,port:0})
  connection = await main.invoke('get_mcp_connection')
  let config = connection.configuration.mcpServers.bbar
  const unauth = await fetch(config.url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({jsonrpc:'2.0',id:1,method:'initialize'})})
  assert.equal(unauth.status,401)
  assert.equal((await fetch(config.url,{headers:config.headers})).status,405)
  assert.equal((await fetch(config.url,{method:'POST',headers:{...config.headers,Origin:'https://example.invalid'}})).status,403)
  let first = await client(config)
  assert.equal((await first.listTools()).tools.length,0)
  await main.invoke('set_plugin_tools_enabled',{pluginId:manifest.id,enabled:true})
  assert.equal((await first.listTools()).tools.length,2)
  assert.ok((await main.invoke('get_tools')).every(entry=>entry.available))
  await main.invoke('set_instruction_preferences',{id:manifest.id,commandId,enabled:false,aliases:[]})
  assert.equal((await first.listTools()).tools.length,0)
  assert.ok((await main.invoke('get_tools')).every(entry=>entry.tool.enabled&&!entry.available))
  await main.invoke('set_instruction_preferences',{id:manifest.id,commandId,enabled:true,aliases:[]})
  assert.equal((await first.listTools()).tools.length,2)
  check('停用指令保留工具批准，但管理页可用统计和Agent可见工具同步移除')
  check('标准客户端需密钥连接，未授权工具不公开，浏览器来源被拒绝')
  const progress=[]
  const result=await first.callTool({name:manifest.id+'__echo',arguments:{text:'首次工具调用'}},undefined,{onprogress:value=>progress.push(value)})
  assert.deepEqual(result.structuredContent,{text:'首次工具调用',initialized:1}); assert.ok(progress.some(p=>p.progress===1))
  assert.ok((await main.invoke('get_sessions')).every(view=>view.lifecycle==='background'))
  await assert.rejects(()=>first.callTool({name:manifest.id+'__echo',arguments:{text:123}}))
  assert.equal((await first.callTool({name:manifest.id+'__echo',arguments:{text:'bad',bad:true}})).isError,true)
  check('AI Agent 按需启动未运行插件，返回结构化结果与进度，并验证输入输出Schema')
  const session=(await main.invoke('get_sessions'))[0].session
  const page=await connect(await until(async()=>(await discover()).find(target=>target.url.includes(session.token.slice(7))),'工具后台页面'));connections.push(page)
  const dynamic={...manifest.tools[0],name:'dynamic'}
  await page.evaluate(`bbar.tools.register(${JSON.stringify(dynamic)})`)
  await main.invoke('set_tool_enabled',{pluginId:manifest.id,name:'dynamic',enabled:true})
  await page.evaluate(`bbar.tools.register(${JSON.stringify(dynamic)})`)
  assert.equal((await first.listTools()).tools.length,3)
  assert.equal((await first.callTool({name:manifest.id+'__dynamic',arguments:{text:'runtime'}})).structuredContent.text,'runtime')
  await assert.rejects(()=>page.evaluate(`bbar.tools.register(${JSON.stringify(manifest.tools[0])})`))
  await page.evaluate('bbar.tools.remove("dynamic")')
  assert.equal((await first.listTools()).tools.length,2)
  check('旧版运行时注册仍可调用，重复声明保留批准，静态名称不能被运行时代码覆盖')
  const second=await client(config),third=await client(config)
  const abort=new AbortController()
  const pending1=second.callTool({name:manifest.id+'__wait',arguments:{text:'first'}},undefined,{signal:abort.signal}).then(value=>({value}),error=>({error:error.message}))
  const pending2=third.callTool({name:manifest.id+'__wait',arguments:{text:'second'}})
  await until(async()=>(await main.invoke('get_mcp_status')).activeRequests.length===2,'两个工具请求')
  abort.abort();assert.ok((await pending1).error)
  await until(async()=>(await main.invoke('get_mcp_status')).activeRequests.length===1,'取消不跨客户端')
  await main.invoke('set_plugin_tools_enabled',{pluginId:manifest.id,enabled:false});assert.equal((await pending2).isError,true)
  await until(async()=>(await main.invoke('get_mcp_status')).activeRequests.length===0,'整插件停用取消请求')
  assert.equal((await first.listTools()).tools.length,0)
  check('两个客户端相同请求序号相互隔离，单次取消和整插件停用均生效')
  await main.invoke('set_plugin_tools_enabled',{pluginId:manifest.id,enabled:true})
  const rotating=first.callTool({name:manifest.id+'__wait',arguments:{text:'rotation'}})
  await until(async()=>(await main.invoke('get_mcp_status')).activeRequests.length===1,'轮换前请求')
  await main.invoke('rotate_mcp_key');assert.equal((await rotating).isError,true)
  await assert.rejects(()=>first.listTools())
  for(const value of clients.splice(0)) await value.close().catch(()=>{})
  connection=await main.invoke('get_mcp_connection');config=connection.configuration.mcpServers.bbar
  assert.notEqual(config.headers.Authorization,secret)
  first=await client(config);assert.equal((await first.listTools()).tools.length,2)
  check('轮换密钥立即撤销旧客户端和执行中的请求，新密钥可重新连接')
  const settings=await main.invoke('get_snapshot')
  await main.invoke('save_settings',{settings:{...settings.settings,theme:'light'},panelChanges:{}})
  for(const value of clients.splice(0)) await value.close()
  const oldPort=status.port
  stop();await start()
  status=await until(async()=>{const next=await main.invoke('get_mcp_status');return next.running&&next},'宿主重启自动恢复MCP')
  assert.equal(status.port,oldPort)
  const afterRestart=(await main.invoke('get_mcp_connection')).configuration.mcpServers.bbar
  assert.deepEqual(afterRestart,config)
  await settingsPage()
  await until(()=>main.evaluate('document.documentElement.dataset.theme==="light"'),'重启恢复浅色主题')
  await writeFile(join(root,'settings-light.png'),Buffer.from((await main.send('Page.captureScreenshot')).data,'base64'))
  first=await client(config);assert.equal((await first.listTools()).tools.length,2)
  assert.equal((await main.invoke('get_sessions')).length,0)
  check('重启保留服务开关、端口、密钥及工具授权，不提前启动插件')
  for(const value of clients.splice(0)) await value.close()
  await main.invoke('set_mcp_server',{enabled:false})
  stop();await start()
  status=await main.invoke('get_mcp_status');assert.equal(status.enabled,false);assert.equal(status.running,false);assert.equal(status.port,oldPort)
  check('停止服务后重启仍保持关闭，端口配置保留')
  report.status='passed'
} catch(error) {report.status='failed';report.error=error.stack;console.error(error);process.exitCode=1}
finally {
  for(const value of clients) await value.close().catch(()=>{})
  stop()
  spawnSync('cmdkey.exe',[`/delete:bbar/${build.identifier}/host/mcp/key`],{windowsHide:true,stdio:'ignore'})
  report.finishedAt=new Date().toISOString();await writeFile(join(root,'report.json'),JSON.stringify(report,null,2));await writeFile(join(root,'host.log'),log)
  await writeFile('artifacts/mcp/latest-run.txt',root)
  console.log(`结果：${join(root,'report.json')}`)
}
