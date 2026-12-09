import { mkdir, copyFile, writeFile, readFile } from 'node:fs/promises'
import { createHash } from 'node:crypto'
import { resolve, join } from 'node:path'
import { parseArgs } from 'node:util'
import { run } from './lib/run.mjs'

const {values} = parseArgs({options:{'release-performance':{type:'boolean',default:false},review:{type:'boolean',default:false},'acceptance-tests':{type:'boolean',default:false}}})
const performanceBuild=values['release-performance']
if(performanceBuild&&values.review)throw new Error('Choose one isolated build mode')
if(values['acceptance-tests']&&!values.review)throw new Error('Acceptance fault injection is restricted to --review Debug builds')
const features=values['acceptance-tests']?['acceptance-tests']:[]
const output = resolve(performanceBuild?'debug-review/performance':values.review?'debug-review':'debug-review/pf05')
await mkdir(output,{recursive:true})
try {
  const identifier=performanceBuild?`dev.bbar.perf${Date.now()}`:values.review?`dev.bbar.review${Date.now()}`:'dev.bbar.pf05-test'
  let config=resolve('src-tauri/tauri.test.conf.json')
  if(performanceBuild||values.review) {
    config=join(output,'tauri.conf.json')
    await writeFile(config,JSON.stringify({identifier,productName:performanceBuild?'bBar Release 性能验收':'bBar 会话契约验收'},null,2)+'\n')
  }
  const profile=performanceBuild?'release':'debug'
  console.log(`构建独立 identifier 的 ${profile} 验收宿主…`)
  await run(process.execPath,['node_modules/@tauri-apps/cli/tauri.js','build',...(performanceBuild?[]:['--debug']),...(features.length?['--features',features.join(',')]:[]),'--no-bundle','--config',config],{logPath:join(output,'build.log')})
  const executable = join(output,'bbar-test.exe')
  await copyFile(`src-tauri/target/${profile}/bbar.exe`,executable)
  await writeFile(join(output,'build.json'),JSON.stringify({
    version:JSON.parse(await readFile('package.json','utf8')).version,
    commit:(await run('git',['rev-parse','HEAD'])).trim(),
    dirty:Boolean((await run('git',['status','--porcelain'])).trim()),
    identifier,profile,features,
    sha256:createHash('sha256').update(await readFile(executable)).digest('hex'),
    builtAt:new Date().toISOString(),
  },null,2) + '\n')
  if (process.platform === 'win32') {
    await run('powershell.exe', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve('scripts/refresh-executable-icon.ps1'), '-Executable', executable], { logPath: join(output, 'icon-refresh.log') })
  }
  console.log(`验收宿主：${executable}`)
} catch (error) {
  console.error(error.message)
  process.exitCode = 1
}
