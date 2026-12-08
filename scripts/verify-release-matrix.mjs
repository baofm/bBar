// Read-only gate for a combined Release. Never upload or publish a partial matrix.
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { parseArgs } from 'node:util'
import { run } from './lib/run.mjs'
import { checkSubmodules } from './lib/submodules.mjs'
import { verifyReleaseArtifacts, readReleaseNotes } from './lib/release-publishing.mjs'
import { publicKey } from './lib/update-signing.mjs'
import { verifyMacReleaseArtifacts } from './lib/macos-release.mjs'

const { values } = parseArgs({ options: { windows: { type: 'string' }, intel: { type: 'string' }, arm: { type: 'string' }, notes: { type: 'string' } } })
assert.ok(values.windows && values.intel && values.arm, '需要 --windows、--intel、--arm 指定三个构建产物目录')
const { version } = JSON.parse(await readFile('package.json', 'utf8'))
await readReleaseNotes(values.notes || `docs/releases/${version}.md`)
const commit = (await run('git', ['rev-parse', 'HEAD'])).trim()
assert.equal((await run('git', ['status', '--porcelain'])).trim(), '', '请先提交并验证所有改动')
const submodules = await checkSubmodules(), key = await publicKey()
const assets = await verifyReleaseArtifacts(values.windows, { version, commit, submodules, publicKey: key })
for (const [arch, directory] of [['x64', values.intel], ['arm64', values.arm]]) {
  assets.push(...await verifyMacReleaseArtifacts(directory, { arch, version, commit, submodules, publicKey: key }))
}
assert.equal(new Set(assets.map(asset => asset.name)).size, assets.length)
console.log(JSON.stringify({ version, commit, assets }, null, 2))
