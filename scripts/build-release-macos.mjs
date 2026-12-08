import assert from 'node:assert/strict'
import { mkdir, copyFile, readFile, writeFile, chmod, readdir } from 'node:fs/promises'
import { createHash } from 'node:crypto'
import { resolve, join, basename } from 'node:path'
import { parseArgs } from 'node:util'
import { run } from './lib/run.mjs'
import { checkSubmodules } from './lib/submodules.mjs'
import { updateTarget } from './lib/update-targets.mjs'
import { signAppUpdate } from './sign-app-update.mjs'
import { signingEnvironment } from './lib/update-signing.mjs'

assert.equal(process.platform, 'darwin', '请在 macOS 构建 app/dmg')
const { values } = parseArgs({ options: { out: { type: 'string' }, unsigned: { type: 'boolean', default: false }, debug: { type: 'boolean', default: false }, 'app-only': { type: 'boolean', default: false } } })
assert.ok(!values.debug || values.unsigned, 'Debug 构建必须显式指定 --unsigned，仅供隔离验收')
const { version } = JSON.parse(await readFile('package.json', 'utf8'))
const target = updateTarget(process.platform, process.arch, version)
const output = resolve(values.out || `artifacts/release-macos-${process.arch}`)
await mkdir(output, { recursive: true })
const submodules = await checkSubmodules()
const commit = (await run('git', ['rev-parse', 'HEAD'])).trim()
const dirty = Boolean((await run('git', ['status', '--porcelain'])).trim())
const profile = values.debug ? 'debug' : 'release'
const identifier = values.debug ? 'dev.bbar.review.macos' : 'dev.bbar.desktop'
let env = { ...process.env, TAURI_ENV_DEBUG: String(values.debug) }
if (!values.unsigned) {
  assert.ok(env.APPLE_SIGNING_IDENTITY && env.APPLE_SIGNING_IDENTITY !== '-', '正式包需要 APPLE_SIGNING_IDENTITY')
  assert.ok((env.APPLE_API_KEY && env.APPLE_API_ISSUER && env.APPLE_API_KEY_PATH) || (env.APPLE_ID && env.APPLE_PASSWORD && env.APPLE_TEAM_ID), '正式包需要 Apple 公证凭据')
  env = { ...await signingEnvironment(), TAURI_ENV_DEBUG: String(values.debug) }
} else {
  // Explicit local/ad-hoc mode must not accidentally submit to Apple.
  for (const name of ['APPLE_ID', 'APPLE_PASSWORD', 'APPLE_TEAM_ID', 'APPLE_API_KEY', 'APPLE_API_ISSUER', 'APPLE_API_KEY_PATH', 'APPLE_SIGNING_IDENTITY']) delete env[name]
}
await run(process.execPath, ['scripts/prepare-plugin-cli.mjs'], { env, logPath: join(output, 'cli-build.log') })
const cli = resolve('src-tauri/binaries/bbar-plugin')
await chmod(cli, 0o755)
await run('codesign', ['--force', ...(values.unsigned ? [] : ['--options', 'runtime', '--timestamp']), '--sign', values.unsigned ? '-' : env.APPLE_SIGNING_IDENTITY, cli], { env })
const config = join(output, 'bundle.conf.json')
await writeFile(config, JSON.stringify({ identifier, bundle: { resources: { 'binaries/bbar-plugin': 'bbar-plugin' }, macOS: { signingIdentity: values.unsigned ? '-' : env.APPLE_SIGNING_IDENTITY } } }, null, 2))
await run(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'build', ...(values.debug ? ['--debug'] : []), '--bundles', values['app-only'] ? 'app' : 'app,dmg', '--config', config], { env, logPath: join(output, 'desktop-build.log') })
const app = resolve(`src-tauri/target/${profile}/bundle/macos/bBar.app`)
const info = JSON.parse(await run('plutil', ['-convert', 'json', '-o', '-', join(app, 'Contents/Info.plist')], { captureStdout: true }))
assert.equal(info.CFBundleIdentifier, identifier)
assert.equal(info.CFBundleShortVersionString, version)
const bundledCli = join(app, 'Contents/Resources/bbar-plugin')
assert.match(await run(bundledCli, ['--version']), /bbar-plugin/)
const machine = process.arch === 'x64' ? 'x86_64' : 'arm64'
for (const path of [bundledCli, join(app, 'Contents/MacOS/bbar')]) {
  assert.equal((await run('lipo', ['-archs', path])).trim(), machine, '宿主及 CLI 必须与当前架构一致')
}
await run('codesign', ['--verify', '--deep', '--strict', app])
if (!values.unsigned) {
  await run('xcrun', ['stapler', 'validate', app])
  await run('spctl', ['--assess', '--type', 'execute', app])
}
const archive = join(output, target.filename)
await run('/usr/bin/tar', ['-czf', archive, '-C', resolve(app, '..'), basename(app)], { env: { ...env, COPYFILE_DISABLE: '1' } })
const paths = [archive]
if (!values['app-only']) {
  const directory = `src-tauri/target/${profile}/bundle/dmg`
  const filename = (await readdir(directory)).find(name => name === target.dmg)
  assert.ok(filename, `缺少 ${target.dmg}`)
  const dmg = join(output, target.dmg)
  await copyFile(join(directory, filename), dmg)
  await run('hdiutil', ['verify', dmg])
  paths.push(dmg)
}
const update = values.unsigned ? null : await signAppUpdate(archive, version, output, 'darwin', process.arch)
if (update) paths.push(update.signaturePath)
const files = await Promise.all(paths.map(async path => { const bytes = await readFile(path); return { path, bytes: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') } }))
await writeFile(join(output, 'build.json'), JSON.stringify({ version, commit, dirty, submodules, target: target.target, identifier, profile, notarized: !values.unsigned, app, update, files, builtAt: new Date().toISOString() }, null, 2) + '\n')
console.log(`已构建 ${target.target}：${app}；${values.unsigned ? '本地 ad-hoc 验收包，未公证且未生成更新签名。' : '签名、公证及更新签名已验证。'}`)
