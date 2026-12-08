import assert from 'node:assert/strict'
import { mkdir, writeFile } from 'node:fs/promises'
import { spawn } from 'node:child_process'
import { join, resolve } from 'node:path'
import { createServer } from 'vite'
import vue from '@vitejs/plugin-vue'
import { connect, targets, until } from './lib/webview-test.mjs'

const directory=resolve('artifacts/shortcut-recording/ui-'+Date.now());await mkdir(directory,{recursive:true})
await writeFile(join(directory,'mock.mjs'),`
const handlers=new Set();window.captureCalls=[];
export const isTauri=()=>false;
export async function invoke(command,args){if(command!=='set_shortcut_recording')throw Error(command);captureCalls.push(args.active)}
export async function listen(name,handler){handlers.add(handler);return()=>handlers.delete(handler)}
window.nativeAltSpace=()=>{for(const handler of handlers)handler({payload:{key:' ',code:'Space',altKey:true}})};
`)
await writeFile(join(directory,'entry.mjs'),`
import {createApp,ref,h} from 'vue';import SettingsPanel from '/builtin-plugins/settings/components/SettingsPanel.vue';import {initializeShortcutRecorder} from '/src/shortcutRecorder.ts';import '/src/styles.css';import '/builtin-plugins/settings/manager.css';
window.changes=[];window.errors=[];window.stopRecording=await initializeShortcutRecorder(e=>errors.push(String(e)));
const visible=ref(true),busy=ref(false),settings=ref({shortcut:'Alt+Shift+Space',detachShortcut:'Ctrl+D',theme:'dark',searchMode:'aggregate',autoPasteSeconds:0,autoClearSeconds:0});
window.showRecorder=value=>visible.value=value;window.setBusy=value=>busy.value=value;
createApp({setup:()=>()=>h('div',[h('input',{id:'ordinary',placeholder:'普通输入框'}),visible.value&&h(SettingsPanel,{settings:settings.value,shortcutError:null,autostartError:null,busy:busy.value,onChange:change=>{changes.push(change);settings.value={...settings.value,...change}}})])}).mount('#app');
`)
await writeFile(join(directory,'index.html'),'<!doctype html><html lang="zh-CN" data-theme="dark"><meta charset="utf-8"><style>body{overflow:auto!important}#app{padding:20px}</style><div id="app"></div><script type="module" src="./entry.mjs"></script></html>')
const server=await createServer({configFile:false,plugins:[vue()],optimizeDeps:{entries:[join(directory,'index.html')]},resolve:{alias:{'@tauri-apps/api/core':join(directory,'mock.mjs'),'@tauri-apps/api/event':join(directory,'mock.mjs')}},server:{host:'127.0.0.1',port:0,watch:{ignored:['**/src-tauri/**','**/artifacts/**','**/bbar-plugin-dev/**']}},logLevel:'error'})
let browser,page
const checks=[]
try{
 await server.listen();const port=server.httpServer.address().port,profile=join(directory,'profile'),path=directory.slice(process.cwd().length).replaceAll('\\','/')
 browser=spawn('C:/Program Files/Google/Chrome/Application/chrome.exe',['--headless=new','--remote-debugging-port=0','--user-data-dir='+profile,'--no-first-run','--no-default-browser-check','--window-size=1100,1000',`http://127.0.0.1:${port}${path}/index.html`],{windowsHide:true,stdio:'ignore'})
 page=await connect(await until(async()=>(await targets([profile])).find(t=>t.type==='page'&&t.url.includes('index.html')),'录入组件'))
 await until(()=>page.evaluate('!!document.querySelector("#shortcut")'),'快捷键输入框')
 await page.evaluate('document.querySelector("#shortcut").focus()')
 await until(()=>page.evaluate('captureCalls.at(-1)===true'),'原生录入启用')
 await page.evaluate('nativeAltSpace()')
 await until(()=>page.evaluate('document.querySelector("#shortcut").value==="Alt+Space"&&captureCalls.at(-1)===false'),'Alt+Space保存且退出录入')
 assert.deepEqual(await page.evaluate('changes'),[{shortcut:'Alt+Space'}]);checks.push('原生Alt+Space事件写入快捷键，仅保存一次并结束录入')
 await page.evaluate('document.querySelector("#ordinary").focus();nativeAltSpace()')
 assert.equal(await page.evaluate('changes.length'),1);checks.push('普通输入框不接收录入转发')
 await page.evaluate('document.querySelector("#shortcut").focus()');await until(()=>page.evaluate('captureCalls.at(-1)===true'),'重新录入')
 await page.evaluate('showRecorder(false)');await until(()=>page.evaluate('captureCalls.at(-1)===false'),'切页停止原生录入');checks.push('移除录入组件时清理原生录入状态')
 await page.evaluate('showRecorder(true)');await until(()=>page.evaluate('!!document.querySelector("#shortcut")'),'重建控件')
 await page.evaluate('document.querySelector("#shortcut").focus()');await until(()=>page.evaluate('captureCalls.at(-1)===true'),'再录入')
 await page.evaluate('setBusy(true)');await until(()=>page.evaluate('captureCalls.at(-1)===false'),'禁用停止录入');checks.push('录入控件禁用时清理状态')
 await page.evaluate('setBusy(false)');await until(()=>page.evaluate('!document.querySelector("#shortcut").disabled'),'控件恢复')
 await page.evaluate('document.querySelector("#shortcut").focus()');await until(()=>page.evaluate('captureCalls.at(-1)===true'),'Escape前录入')
 await page.evaluate('document.querySelector("#shortcut").dispatchEvent(new KeyboardEvent("keydown",{key:"Escape",bubbles:true,cancelable:true}))')
 await until(()=>page.evaluate('captureCalls.at(-1)===false'),'Escape退出');assert.equal(await page.evaluate('changes.length'),1);checks.push('Escape退出录入且不更改快捷键')
 await page.evaluate('document.querySelector("#detach-shortcut").focus()');await until(()=>page.evaluate('captureCalls.at(-1)===true'),'插件分离录入')
 await page.evaluate('nativeAltSpace()');await until(()=>page.evaluate('document.querySelector("#detach-shortcut").value==="Alt+Space"'),'插件分离录入Alt+Space');checks.push('插件分离输入框使用相同原生转发')
 assert.deepEqual(await page.evaluate('errors'),[])
 await writeFile(join(directory,'recorded.png'),Buffer.from((await page.send('Page.captureScreenshot',{format:'png'})).data,'base64'))
 await writeFile(join(directory,'report.json'),JSON.stringify({passed:true,scope:'真实Vue组件及录入桥接；原生事件模拟，Win32另行验证',checks},null,2))
 console.log(JSON.stringify({passed:true,checks,directory},null,2))
}finally{page?.socket.close();if(browser?.pid){const child=spawn('taskkill.exe',['/PID',String(browser.pid),'/T','/F'],{windowsHide:true,stdio:'ignore'});await new Promise(resolve=>child.once('exit',resolve))}await server.close()}
