import assert from 'node:assert/strict'
import { readFile, writeFile, mkdir } from 'node:fs/promises'
import { resolve, join } from 'node:path'
import { parseArgs } from 'node:util'
import { run } from './lib/run.mjs'
import { hostTests } from './lib/test-files.mjs'

const {values} = parseArgs({options:{only:{type:'string'},'skip-native-build':{type:'boolean',default:false}}})
assert.ok(!values.only || ['host','templates'].includes(values.only), '--only 支持 host 或 templates')
const output = resolve(`artifacts/verification/run-${Date.now()}`)
await mkdir(output,{recursive:true})
const report = {reportVersion:1, startedAt:new Date().toISOString(), platform:process.platform, arch:process.arch, node:process.version, checks:[], manualChecks:'docs/插件基座验收指南.md'}
async function step(name, action) {
  console.log(`检查 ${name}…`)
  const start = Date.now()
  try {
    const detail = await action()
    report.checks.push({name,status:'passed',durationMs:Date.now()-start,...detail})
    console.log(`PASS ${name}`)
  } catch (error) {
    report.checks.push({name,status:'failed',durationMs:Date.now()-start,message:error.message})
    throw error
  }
}
const command = (name, executable, args, options = {}) => step(name, async () => {
  const log = join(output,`${name}.log`)
  await run(executable,args,{...options,logPath:log})
  return {log}
})
try {
  report.commit = (await run('git',['rev-parse','HEAD'])).trim()
  report.dirty = Boolean((await run('git',['status','--porcelain'])).trim())
  report.rust = (await run('rustc',['--version'])).trim()
  const manifest = JSON.parse(await readFile('package.json','utf8'))
  report.version = manifest.version
  await command('plugin-dev-version',process.execPath,['scripts/check-plugin-dev.mjs'])
  if (values.only !== 'templates') {
    await step('contract-copies', async () => {
      assert.equal(JSON.parse(await readFile('src-tauri/tauri.conf.json','utf8')).version,manifest.version)
      assert.ok((await readFile('src-tauri/Cargo.toml','utf8')).includes(`version = "${manifest.version}"`))
      return {detail:'桌面前端、Tauri 配置与 Cargo 宿主版本一致'}
    })
    await command('frontend-types',process.execPath,['node_modules/vue-tsc/bin/vue-tsc.js','--noEmit'])
    await command('settings-bundle',process.execPath,['node_modules/vite/bin/vite.js','build','--config','builtin-plugins/settings/vite.config.ts'])
    await command('host-tests',process.execPath,['--test',...await hostTests()])
    await command('frontend-lint',process.execPath,['node_modules/oxlint/bin/oxlint','--max-warnings','0','src','builtin-plugins/settings','scripts','tests'])
    await command('rust-format','cargo',['fmt','--manifest-path','src-tauri/Cargo.toml','--check'])
    await command('rust-clippy','cargo',['clippy','--locked','--manifest-path','src-tauri/Cargo.toml','--lib','--','-D','warnings'])
    await command('rust', 'cargo',['test','--locked','--manifest-path','src-tauri/Cargo.toml','--lib'])
  }
  if (values.only !== 'host') await command('plugin-dev',process.execPath,['bbar-plugin-dev/scripts/verify.mjs',...(values.only?['--only',values.only]:[]),...(values['skip-native-build']?['--skip-native-build']:[])])
  if (values.only !== 'host' && values['skip-native-build']) report.checks.push({name:'native-template-build',status:'skipped',message:'显式跳过原生模板构建，完整模板验收未完成'})
  report.passed = true
} catch (error) {
  report.passed = false
  console.error(error.message)
  process.exitCode = 1
} finally {
  report.finishedAt = new Date().toISOString()
  report.complete = report.passed && !report.checks.some(check => check.status === 'skipped')
  await writeFile(join(output,'report.json'),JSON.stringify(report,null,2) + '\n')
  console.log(`自动检查报告：${join(output,'report.json')}；真实桌面/发布矩阵需独立验收。`)
}
