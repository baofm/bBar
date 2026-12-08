import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { verifySignedArtifact } from '../scripts/lib/update-signing.mjs'

const root = new URL('./fixtures/app-update/', import.meta.url)
const bytes = await readFile(new URL('package.bin', root))
const signature = await readFile(new URL('package.sig', root), 'utf8')
const key = await readFile(new URL('public-key.txt', root), 'utf8')
const version = '0.1.0-alpha.999', filename = `bBar_${version}_x64-setup.exe`

test('Tauri-generated signature verifies using the release public key', () => {
  verifySignedArtifact(bytes, signature, key, version, filename)
})
test('modified package and mismatched version or platform are refused', () => {
  assert.throws(() => verifySignedArtifact(Buffer.concat([bytes, Buffer.from('changed')]), signature, key, version, filename))
  assert.throws(() => verifySignedArtifact(bytes, signature, key, '9.9.9', filename))
  assert.throws(() => verifySignedArtifact(bytes, signature, key, version, filename.replace('x64', 'arm64')))
})
test('changing the trusted version comment cannot relabel an old signed package', () => {
  const relabelled = Buffer.from(Buffer.from(signature, 'base64').toString('utf8').replace(`version:${version}`, 'version:9.9.9')).toString('base64')
  assert.throws(() => verifySignedArtifact(bytes, relabelled, key, '9.9.9', filename))
})
test('a different signing public key is refused', () => {
  const lines = Buffer.from(key, 'base64').toString('utf8').trim().split(/\r?\n/)
  const record = Buffer.from(lines[1], 'base64'); record[record.length - 1] ^= 1
  lines[1] = record.toString('base64')
  const wrongKey = Buffer.from(lines.join('\n')).toString('base64')
  assert.throws(() => verifySignedArtifact(bytes, signature, wrongKey, version, filename))
})
