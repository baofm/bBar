import { readdir,readFile } from 'node:fs/promises'
import { join } from 'node:path'

export const pause = ms => new Promise(resolve=>setTimeout(resolve,ms))
export async function until(action,description,timeout=20000) {
  const began=Date.now()
  while(Date.now()-began<timeout) {
    const value=await action()
    if(value)return value
    await pause(50)
  }
  throw new Error(`超时：${description}`)
}
export async function openPluginManager(main) {
  await until(()=>main.evaluate('!!document.querySelector(".brand-button")&&!document.querySelector(".brand-button").disabled'),'设置入口可用')
  await main.evaluate('document.querySelector(".brand-button").click()')
  await until(()=>main.evaluate('!!document.querySelector(".sidebar")'),'设置管理页')
  await main.evaluate(`Array.from(document.querySelectorAll('.sidebar button')).find(button=>button.textContent.includes('我的插件')).click()`)
}

// Management UI lives in its own plugin WebView. Keep the host client for shell
// navigation and use this client for settings DOM and authenticated management IPC.
export async function connectSettings(main, directories, destination = { page: 'settings' }) {
  const session = await main.invoke('open_settings', { destination })
  return until(async () => {
    for (const target of await targets(directories)) {
      if (!target.url.includes('bbar-plugin.')) continue
      const client = await connect(target)
      if (await client.evaluate(`window.__TAURI_INTERNALS__?.metadata?.currentWebview?.label===${JSON.stringify(session.token)}`)) {
        await until(() => client.evaluate('!!document.querySelector(".sidebar")'), '设置插件就绪')
        return { ...client, invoke: (command, args = {}) => client.invoke('management_request', { command, args }) }
      }
      client.socket.close()
    }
  }, '设置插件 WebView')
}
async function ports(directory,depth=0) {
  if(depth>6)return []
  let entries
  try {entries=await readdir(directory,{withFileTypes:true})}
  catch(error){if(error.code==='ENOENT')return [];throw error}
  const result=[]
  for(const entry of entries) {
    if(entry.name==='DevToolsActivePort')result.push(join(directory,entry.name))
    else if(entry.isDirectory())result.push(...await ports(join(directory,entry.name),depth+1))
  }
  return result
}
export async function targets(directories) {
  const result=[]
  for(const directory of directories)for(const path of await ports(directory)) {
    const port=Number((await readFile(path,'utf8')).split('\n')[0])
    if(!port)continue
    try {result.push(...await(await fetch(`http://127.0.0.1:${port}/json/list`)).json())}
    catch(error){if(error.cause?.code!=='ECONNREFUSED')throw error}
  }
  return result
}
export async function connect(target) {
  const socket=new WebSocket(target.webSocketDebuggerUrl)
  await new Promise((resolve,reject)=>{
    socket.addEventListener('open',resolve,{once:true})
    socket.addEventListener('error',reject,{once:true})
  })
  let serial=0
  const pending=new Map()
  socket.addEventListener('message',event=>{
    const value=JSON.parse(event.data)
    const request=pending.get(value.id)
    if(!request)return
    pending.delete(value.id);clearTimeout(request.timer)
    value.error?request.reject(new Error(value.error.message)):request.resolve(value.result)
  })
  const send=(method,params={},timeout=20000)=>new Promise((resolve,reject)=>{
    const id=++serial
    const timer=setTimeout(()=>{pending.delete(id);reject(new Error(`CDP 超时：${method}`))},timeout)
    pending.set(id,{resolve,reject,timer});socket.send(JSON.stringify({id,method,params}))
  })
  const evaluate=async expression=>{
    const result=await send('Runtime.evaluate',{expression,awaitPromise:true,returnByValue:true})
    if(result.exceptionDetails)throw new Error(result.exceptionDetails.exception?.description??String(result.exceptionDetails.exception?.value??result.exceptionDetails.text))
    return result.result.value
  }
  return {socket,send,evaluate,invoke:(command,args={})=>evaluate(`window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)},${JSON.stringify(args)})`)}
}
