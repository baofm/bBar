import assert from 'node:assert/strict'
import {readFile, writeFile, mkdir} from 'node:fs/promises'
import {spawn, spawnSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {join, resolve} from 'node:path'
import {connect, connectSettings, targets, until, pause} from './lib/webview-test.mjs'

// Run after verify-host-catalog.mjs, against the same isolated Release profile.
const buildRoot=resolve(process.argv[2]||'debug-review/performance')
const build=JSON.parse(await readFile(join(buildRoot,'build.json'),'utf8'))
assert.equal(build.profile,'release');assert.match(build.identifier,/^dev\.bbar\.perf\d+$/)
const executable=join(buildRoot,'bbar-test.exe')
assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'),build.sha256)
const data=join(process.env.APPDATA,build.identifier),directories=[data,join(process.env.LOCALAPPDATA,build.identifier)]
const root=resolve(`artifacts/host-review/regression-${Date.now()}`)
await mkdir(root,{recursive:true})
const report={build,checks:[],startedAt:new Date().toISOString()}
const host=spawn(executable,[],{windowsHide:true,stdio:['ignore','pipe','pipe'],env:{...process.env,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:'--remote-debugging-port=0'}})
let output='',main,settings,tray
host.stdout.on('data',b=>output+=b);host.stderr.on('data',b=>output+=b)
const check=(name,detail)=>{report.checks.push({name,detail});console.log(`PASS ${name}`)}
function native(script,args=[]) {
  const result=spawnSync('powershell.exe',['-NoProfile','-ExecutionPolicy','Bypass','-File',resolve('scripts',script),'-ProcessId',String(host.pid),...args],{windowsHide:true,encoding:'utf8'})
  assert.equal(result.status,0,result.stderr||result.stdout)
  return result.stdout.trim()
}
const windows=()=>[JSON.parse(native('window-test-native.ps1',['-Action','list']))].flat()
try {
  main=await connect(await until(async()=>(await targets(directories)).find(t=>t.url==='http://tauri.localhost/'),'host',30000))
  await until(()=>main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'),'launcher')
  await until(()=>output.includes('应用图标扫描：'),'incremental icons',30000)
  report.iconScan=output.match(/应用图标扫描：[^\r\n]+/)?.[0]
  assert.match(report.iconScan,/扫描：0\//)
  check('cached startup skips unchanged icon extraction',report.iconScan)
  settings=await connectSettings(main,directories)
  const snapshot=await settings.invoke('get_snapshot')
  assert.ok(snapshot.commands.every(c=>c.icon===null))
  check('settings snapshots still omit command icons')
  await pause(500)
  await main.evaluate(`(()=>{const fetch=window.fetch;window.__snapshotRequests=0;window.fetch=function(url,options){if(new URL(String(url),location.href).pathname==='/get_snapshot')window.__snapshotRequests++;return fetch.call(this,url,options)}})()`)
  await main.invoke('get_snapshot')
  assert.equal(await main.evaluate('window.__snapshotRequests'),1,'IPC tracing must see an explicit snapshot request')
  await main.evaluate('window.__snapshotRequests=0')
  await settings.invoke('patch_settings',{change:{showRecent:!snapshot.settings.showRecent}})
  await pause(700)
  assert.equal(await main.evaluate('window.__snapshotRequests'),1)
  check('settings and catalog events produce one launcher snapshot')
  await main.evaluate('window.__snapshotRequests=0')
  const command='plugin:test.catalog.p0:main:open'
  assert.equal(await main.invoke('set_pinned',{id:command,pinned:true}),null)
  await pause(700)
  assert.equal(await main.evaluate('window.__snapshotRequests'),1)
  assert.ok((await main.invoke('get_snapshot')).pinnedIds.includes(command))
  check('pinning returns no redundant snapshot and still refreshes launcher')
  const found=await main.invoke('search_commands',{query:'Catalog 0'})
  assert.ok(found.some(item=>item.id===command&&item.icon?.startsWith('data:image/svg+xml')))
  const content=await main.invoke('search_commands',{query:'fixture-0-0-abc'})
  assert.ok(content.some(item=>item.id==='plugin:test.catalog.p0:main:match0'))
  await main.invoke('set_super_panel_pin',{id:'plugin:test.catalog.p0:main:match0',pinned:true})
  assert.ok((await main.invoke('get_snapshot')).settings.superPanel.pins.includes('plugin:test.catalog.p0:main:match0'))
  check('command and regex search, icons and panel pins remain available')
  for(let index=0;index<12;index++) {
    await Promise.all([
      main.invoke('save_command_preferences',{id:command,preference:{enabled:true,aliases:[`alias${index}`],shortcut:index%2?null:'Ctrl+Alt+Shift+F8',inputMode:'none'}}),
      main.invoke('set_pinned',{id:command,pinned:index%2===0}),
      main.invoke('get_snapshot'),
      settings.invoke('patch_settings',{change:{showRecent:index%2===0}}),
    ])
  }
  assert.ok((await main.invoke('search_commands',{query:'alias11'})).some(item=>item.id===command))
  check('12 concurrent shortcut, pin, settings and snapshot rounds complete')
  await settings.invoke('patch_settings',{change:{shortcut:'Ctrl+Alt+Shift+F11'}})
  await main.invoke('hide_window')
  await settings.evaluate(`(()=>{window.__stressFinished=false;window.__stressError=null;void(async()=>{for(let i=0;i<100;i++){await window.__TAURI_INTERNALS__.invoke('management_request',{command:'patch_settings',args:{change:{showRecent:i%2===0}}});await new Promise(r=>setTimeout(r,20))}})().catch(e=>window.__stressError=String(e)).finally(()=>window.__stressFinished=true)})()`)
  native('performance-shortcut.ps1')
  await until(()=>windows().some(window=>window.Title==='bBar'&&window.Visible),'native shortcut wake')
  native('tray-menu-native.ps1')
  await until(()=>windows().some(window=>window.Title==='bBar 托盘菜单'&&window.Visible),'tray response during setting updates')
  tray=await connect(await until(async()=>(await targets(directories)).find(target=>target.url.includes('window=tray-menu')),'tray page'))
  await tray.invoke('tray_menu_action',{action:'dismiss'})
  await until(()=>settings.evaluate('window.__stressFinished'),'100 setting changes',30000)
  assert.equal(await settings.evaluate('window.__stressError'),null)
  check('native shortcut and tray menu respond while 100 setting updates run')
  for(let index=0;index<8;index++) {
    const [warnings]=await Promise.all([
      main.invoke('retry_system_settings'),
      main.invoke('save_command_preferences',{id:command,preference:{enabled:true,aliases:['alias11'],shortcut:index%2?'Ctrl+Alt+Shift+F9':'Ctrl+Alt+Shift+F8',inputMode:'none'}}),
    ])
    assert.deepEqual(warnings,[])
  }
  await pause(300)
  const handle=windows().find(window=>window.Title==='bBar').Handle
  native('window-input-native.ps1',['-WindowHandle',String(handle),'-Action','focus'])
  native('window-input-native.ps1',['-WindowHandle',String(handle),'-Action','keys','-Keys','CTRL+ALT+SHIFT+F9'])
  await until(async()=>(await main.invoke('get_sessions')).some(page=>page.session.id==='test.catalog.p0'),'restored command shortcut launches plugin')
  check('8 concurrent shortcut resets and edits preserve the final native binding')
  const noLogs=await main.invoke('preview_plugin_diagnostics',{id:'test.catalog.p0',includeLogs:false})
  assert.equal(noLogs.report.hostLogs,null)
  await main.invoke('cancel_plugin_diagnostics',{token:noLogs.token})
  const withLogs=await main.invoke('preview_plugin_diagnostics',{id:'test.catalog.p0',includeLogs:true})
  assert.ok(withLogs.report.hostLogs.includes('应用图标扫描'))
  await main.invoke('cancel_plugin_diagnostics',{token:withLogs.token})
  check('host logs are opt-in and present in the exact diagnostic preview')
  report.passed=true
} catch(error){report.passed=false;report.error=error.stack;process.exitCode=1;console.error(error)}
finally {
  tray?.socket.close();settings?.socket.close();main?.socket.close()
  if(host.exitCode===null){const exited=new Promise(resolve=>host.once('exit',resolve));spawnSync('taskkill.exe',['/PID',String(host.pid),'/T','/F'],{windowsHide:true});await exited}
  report.finishedAt=new Date().toISOString()
  await writeFile(join(root,'process.log'),output)
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n')
  console.log(`Report: ${join(root,'report.json')}`)
}
