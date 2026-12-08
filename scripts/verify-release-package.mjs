import assert from 'node:assert/strict'
import { mkdir,readFile,writeFile,copyFile } from 'node:fs/promises'
import { createHash } from 'node:crypto'
import { arch,release } from 'node:os'
import { basename,dirname,join,resolve } from 'node:path'
import { run } from './lib/run.mjs'

assert.equal(process.platform,'win32')
assert.ok(process.argv[2],'Pass the previously compiled and verified native template helper.exe path')
const nativeHelper=resolve(process.argv[2])
const buildFile=resolve(process.argv[3] || 'artifacts/release-tools/build.json')
const build=JSON.parse(await readFile(buildFile,'utf8'))
const installer=build.files.find(file=>basename(file.path).endsWith('_x64-setup.exe'))
assert.ok(installer)
const hash=bytes=>createHash('sha256').update(bytes).digest('hex')
for(const file of build.files) {
  const bytes=await readFile(file.path)
  assert.equal(bytes.length,file.bytes);assert.equal(hash(bytes),file.sha256)
}
const root=join(dirname(buildFile),`package-check-${Date.now()}`)
const extracted=join(root,'extracted');await mkdir(extracted,{recursive:true})
const report={build,extracted,startedAt:new Date().toISOString(),environment:{platform:process.platform,architecture:arch(),osVersion:release()},checks:[]}
const staticEnv={...process.env}
for(const key of Object.keys(staticEnv))if(key.toLowerCase()==='path')delete staticEnv[key]
staticEnv.PATH=join(process.env.SystemRoot,'System32')
report.cliPath=staticEnv.PATH
report.nativeHelper={path:nativeHelper,sha256:hash(await readFile(nativeHelper)),scope:'Previously compiled helper reused to verify standalone CLI packaging; not native compilation without Rust.'}
const executable=join(extracted,'bbar-plugin.exe')
async function cli(args) {
  const output=await run(executable,args,{env:staticEnv})
  report.checks.push({args,status:'passed',output})
}
try {
  await run(process.env.BBAR_SEVEN_ZIP||'7z.exe',['x',installer.path,`-o${extracted}`,'-y'],{logPath:join(root,'extract.log')})
  const packagedCli=await readFile(executable)
  assert.equal(hash(packagedCli),build.files.find(file=>basename(file.path)==='bbar-plugin.exe').sha256)
  const application=await readFile(join(extracted,'bbar.exe'))
  const raw=await readFile(build.files.find(file=>basename(file.path)==='bbar.exe').path)
  assert.equal(application.length,raw.length)
  const differences=[]
  for(let index=0;index<raw.length;index++)if(raw[index]!==application[index])differences.push(index)
  if(differences.length) {
    assert.equal(differences.length,3)
    assert.deepEqual(differences,[differences[0],differences[0]+1,differences[0]+2])
    assert.equal(raw.subarray(differences[0],differences[0]+3).toString(),'UNK')
    assert.equal(application.subarray(differences[0],differences[0]+3).toString(),'NSS')
  }
  report.packagedApplication={bytes:application.length,sha256:hash(application),differences,difference: differences.length?'Tauri bundle type marker UNK -> NSS; all other bytes identical':'All bytes identical'}
  await cli(['--help'])
  for(const kind of ['text','files','http','native']) {
    const directory=join(root,kind)
    await cli(['create',directory,'--template',kind,'--id',`dev.release.${kind}`,'--name',`Release ${kind}`])
    const plugin=kind==='native'?join(directory,'plugin'):directory
    if(kind==='native') {
      await mkdir(join(plugin,'native'),{recursive:true})
      await copyFile(nativeHelper,join(plugin,'native','helper.exe'))
    }
    const packagePath=join(root,`${kind}.bbar`)
    await cli(['check',plugin]);await cli(['pack',plugin,'--out',packagePath]);await cli(['check',packagePath])
  }
  report.passed=true
  console.log('PASS 包内应用和CLI哈希核对，独立CLI在仅System32 PATH下完成四模板17步')
} catch(error) {
  report.passed=false;report.error=error.stack;console.error(error);process.exitCode=1
} finally {
  report.finishedAt=new Date().toISOString()
  await writeFile(join(root,'report.json'),JSON.stringify(report,null,2)+'\n')
  console.log(`报告：${join(root,'report.json')}`)
}
