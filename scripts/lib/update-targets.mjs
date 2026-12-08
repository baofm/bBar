import assert from 'node:assert/strict'
import { parseVersion } from './release-publishing.mjs'

export function updateTarget(platform, arch, version) {
  parseVersion(version)
  if (platform === 'win32' && arch === 'x64') return { target: 'windows-x86_64', filename: `bBar_${version}_x64-setup.exe` }
  assert.ok(platform === 'darwin' && ['x64', 'arm64'].includes(arch), '不支持的更新平台或架构')
  const rustArch = arch === 'x64' ? 'x86_64' : 'aarch64'
  return { target: `darwin-${rustArch}`, rustTarget: `${rustArch}-apple-darwin`, filename: `bBar_${version}_${arch}.app.tar.gz`, dmg: `bBar_${version}_${arch}.dmg` }
}
