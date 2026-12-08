import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'

// Every desktop suite must verify both the isolated identifier and the exact binary.
export async function reviewBuild(directory = 'debug-review') {
  const root = resolve(directory)
  const build = JSON.parse(await readFile(join(root, 'build.json'), 'utf8'))
  assert.equal(build.profile, 'debug')
  assert.match(build.identifier, /^dev\.bbar\.review\d+$/)
  const executable = join(root, 'bbar-test.exe')
  assert.equal(createHash('sha256').update(await readFile(executable)).digest('hex'), build.sha256)
  return { build, executable }
}
