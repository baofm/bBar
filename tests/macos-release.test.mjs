import test from 'node:test'
import assert from 'node:assert/strict'
import { generateKeyPairSync, sign, randomBytes } from 'node:crypto'
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { verifyMacReleaseArtifacts } from '../scripts/lib/macos-release.mjs'
import { updateTarget } from '../scripts/lib/update-targets.mjs'
import { sha256 } from '../scripts/lib/release-publishing.mjs'

test('macOS release checks signatures, architecture, complete assets and production build provenance', async t => {
  const directory = await mkdtemp(join(tmpdir(), 'bbar-mac-release-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const expected = { arch: 'arm64', version: '0.2.4', commit: 'test', submodules: {} }
  const target = updateTarget('darwin', expected.arch, expected.version)
  const bytes = Buffer.from('isolated archive fixture'), dmg = Buffer.from('installer fixture')
  const keys = generateKeyPairSync('ed25519'), id = randomBytes(8)
  const pub = keys.publicKey.export({ type: 'spki', format: 'der' }).subarray(-32)
  expected.publicKey = Buffer.from(`untrusted comment: fixture\n${Buffer.concat([Buffer.from('Ed'), id, pub]).toString('base64')}\n`).toString('base64')
  const signed = sign(null, bytes, keys.privateKey)
  const comment = `version:${expected.version}\tfile:${target.filename}`
  const signature = Buffer.from(`untrusted comment: fixture\n${Buffer.concat([Buffer.from('Ed'), id, signed]).toString('base64')}\ntrusted comment: ${comment}\n${sign(null, Buffer.concat([signed, Buffer.from(comment)]), keys.privateKey).toString('base64')}\n`).toString('base64')
  const update = { version: expected.version, target: target.target, filename: target.filename, signatureFile: `${target.filename}.sig`, bytes: bytes.length, sha256: sha256(bytes), publicKeySha256: sha256(expected.publicKey) }
  const build = { ...expected, dirty: false, profile: 'release', identifier: 'dev.bbar.desktop', notarized: true, target: target.target, update, files: [] }
  for (const [name, content] of [[target.filename, bytes], [`${target.filename}.sig`, Buffer.from(signature)], [target.dmg, dmg]]) {
    const path = join(directory, name)
    await writeFile(path, content)
    build.files.push({ path, bytes: content.length, sha256: sha256(content) })
  }
  await writeFile(join(directory, 'updater-artifact.json'), JSON.stringify(update))
  const save = value => writeFile(join(directory, 'build.json'), JSON.stringify(value))
  await save(build)
  assert.equal((await verifyMacReleaseArtifacts(directory, expected)).length, 3)
  for (const mutation of [{ profile: 'debug' }, { notarized: false }, { dirty: true }, { commit: 'other' }, { submodules: { changed: true } }, { target: 'darwin-x86_64' }]) {
    await save({ ...build, ...mutation })
    await assert.rejects(verifyMacReleaseArtifacts(directory, expected))
  }
  await save(build)
  await assert.rejects(verifyMacReleaseArtifacts(directory, { ...expected, arch: 'x64' }))
  await writeFile(build.files[0].path, 'modified archive')
  await assert.rejects(verifyMacReleaseArtifacts(directory, expected), /签名验证失败/)
  await writeFile(build.files[0].path, bytes)
  await rm(join(directory, target.dmg))
  await assert.rejects(verifyMacReleaseArtifacts(directory, expected), /ENOENT/)
})
