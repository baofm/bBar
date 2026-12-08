import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { join, basename } from 'node:path'
import { sha256 } from './release-publishing.mjs'
import { verifySignedArtifact } from './update-signing.mjs'
import { updateTarget } from './update-targets.mjs'

export async function verifyMacReleaseArtifacts(directory, { arch, version, commit, submodules, publicKey: key }) {
  const assets = []
  const target = updateTarget('darwin', arch, version)
  const build = JSON.parse(await readFile(join(directory, 'build.json'), 'utf8'))
  assert.equal(build.version, version)
  assert.equal(build.commit, commit)
  assert.deepEqual(build.submodules, submodules)
  assert.equal(build.dirty, false)
  assert.equal(build.profile, 'release')
  assert.equal(build.identifier, 'dev.bbar.desktop')
  assert.equal(build.notarized, true, 'macOS 产物必须完成签名公证验证')
  assert.equal(build.target, target.target)
  const archive = await readFile(join(directory, target.filename))
  const signature = await readFile(join(directory, `${target.filename}.sig`), 'utf8')
  verifySignedArtifact(archive, signature, key, version, target.filename)
  const manifest = JSON.parse(await readFile(join(directory, 'updater-artifact.json'), 'utf8'))
  assert.deepEqual(manifest, { version, target: target.target, filename: target.filename, signatureFile: `${target.filename}.sig`, bytes: archive.length, sha256: sha256(archive), publicKeySha256: sha256(key) })
  for (const [name, value] of Object.entries(manifest)) assert.equal(build.update?.[name], value)
  for (const name of [target.filename, `${target.filename}.sig`, target.dmg]) {
    const path = join(directory, name), bytes = await readFile(path)
    const record = build.files.find(file => basename(file.path) === name)
    assert.equal(record?.bytes, bytes.length)
    assert.equal(record?.sha256, sha256(bytes))
    assets.push({ name, path, size: bytes.length, sha256: sha256(bytes) })
  }
  return assets
}
