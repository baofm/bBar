import test from 'node:test'
import assert from 'node:assert/strict'
import { updateTarget } from '../scripts/lib/update-targets.mjs'

test('Windows update naming is unchanged and macOS separates update archives from installers', () => {
  assert.deepEqual(updateTarget('win32', 'x64', '0.2.3'), { target: 'windows-x86_64', filename: 'bBar_0.2.3_x64-setup.exe' })
  for (const [arch, rustArch] of [['x64', 'x86_64'], ['arm64', 'aarch64']]) {
    assert.deepEqual(updateTarget('darwin', arch, '0.2.4-beta.1'), {
      target: `darwin-${rustArch}`, rustTarget: `${rustArch}-apple-darwin`, filename: `bBar_0.2.4-beta.1_${arch}.app.tar.gz`, dmg: `bBar_0.2.4-beta.1_${arch}.dmg`,
    })
  }
  assert.throws(() => updateTarget('darwin', 'ia32', '0.2.3'))
  assert.throws(() => updateTarget('darwin', 'x64', '../invalid'))
})
