import { mkdir, copyFile, readFile, writeFile } from 'node:fs/promises'
import { createHash } from 'node:crypto'
import { resolve, join } from 'node:path'
import assert from 'node:assert/strict'
import { parseArgs } from 'node:util'
import { run } from './lib/run.mjs'
import { checkSubmodules } from './lib/submodules.mjs'
import { signAppUpdate } from './sign-app-update.mjs'
import { signingEnvironment } from './lib/update-signing.mjs'

if (process.platform !== 'win32' || process.arch !== 'x64') throw new Error('此发布流程面向 Windows x64')
const { values } = parseArgs({ options: { out: { type: 'string' }, unsigned: { type: 'boolean', default: false } } })
const root = resolve(values.out || 'artifacts/release-tools')
await mkdir(root, {recursive:true})
try {
  if (!values.unsigned) await signingEnvironment()
  const commit = (await run('git',['rev-parse','HEAD'])).trim()
  const dirty = Boolean((await run('git',['status','--porcelain'])).trim())
  const submodules = await checkSubmodules()
  const pluginDev = submodules['bbar-plugin-dev']
  console.log('构建前端、桌面程序、独立插件 CLI 及 NSIS 安装包…')
  await run(process.execPath, ['scripts/prepare-plugin-cli.mjs'], {logPath:join(root,'cli-build.log')})
  const bundleConfig = join(root, 'bundle.conf.json')
  await writeFile(bundleConfig, JSON.stringify({bundle:{resources:{'binaries/bbar-plugin.exe':'bbar-plugin.exe'}}},null,2)+'\n')
  await run(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'build', '--bundles', 'nsis', '--config', bundleConfig], {logPath:join(root,'desktop-build.log')})
  const {version} = JSON.parse(await readFile('package.json','utf8'))
  // The independently built CLI is bundled once as a resource.
  const installer = await readFile('src-tauri/target/release/nsis/x64/installer.nsi','utf8')
  assert.equal(installer.match(/^\s*File\b[^\r\n]*\/oname=bbar-plugin\.exe/gm)?.length,1,'安装包必须只写入一份 bbar-plugin.exe')
  const resourceFiles = installer.split(/\r?\n/).filter(line => /^\s*File\b/.test(line))
  assert.ok(resourceFiles.every(line => !/bundled-plugins|(?:[\\/=])bbar\.json\b|\.bbar(?:["\s]|$)/i.test(line)), '安装包不能附带插件目录、插件清单或插件包')
  const files = []
  for (const [source,target] of [
    ['src-tauri/target/release/bbar.exe',join(root,'bbar.exe')],
    ['bbar-plugin-dev/target/release/bbar-plugin.exe',join(root,'bbar-plugin.exe')],
    [`src-tauri/target/release/bundle/nsis/bBar_${version}_x64-setup.exe`,values.out ? join(root,`bBar_${version}_x64-setup.exe`) : resolve(`artifacts/bBar_${version}_x64-setup.exe`)],
  ]) {
    await copyFile(source,target)
    const bytes=await readFile(target)
    files.push({path:target,bytes:bytes.length,sha256:createHash('sha256').update(bytes).digest('hex')})
  }
  const installerPath = files.find(file => file.path.endsWith('_x64-setup.exe')).path
  const update = values.unsigned ? null : await signAppUpdate(installerPath, version, root)
  if (update) {
    const signature = await readFile(update.signaturePath)
    files.push({path:update.signaturePath,bytes:signature.length,sha256:createHash('sha256').update(signature).digest('hex')})
  }
  await writeFile(join(root,'build.json'),JSON.stringify({version,commit,dirty,pluginDev,submodules,builtAt:new Date().toISOString(),identifier:'dev.bbar.desktop',update,files},null,2)+'\n')
  console.log(`已构建 ${version}；CLI 随安装包位于 bbar-plugin.exe。${update ? '应用更新签名已生成并验证。' : '本次为未签名本地构建，不能通过应用更新安装。'}`)
} catch (error) {
  console.error(error.message)
  process.exitCode = 1
}
