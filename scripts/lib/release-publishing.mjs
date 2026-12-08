import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { basename, join } from 'node:path'
import { verifySignedArtifact } from './update-signing.mjs'

export const versionFiles = ['package.json', 'src-tauri/tauri.conf.json', 'src-tauri/Cargo.toml', 'src-tauri/Cargo.lock', 'README.md']
export const sha256 = bytes => createHash('sha256').update(bytes).digest('hex')

export function parseVersion(version) {
  const match = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/.exec(version)
  assert.ok(match, '版本应为 x.y.z 或 x.y.z-alpha.1，不包含 v 前缀或构建元数据')
  const numbers = match.slice(1, 4).map(Number)
  assert.ok(numbers.every(Number.isSafeInteger), '版本数字过大')
  const prerelease = match[4]?.split('.') ?? []
  assert.ok(prerelease.every(part => !/^0\d+$/.test(part)), '预发布版本中的数字不能有前导零')
  return { numbers, prerelease }
}

export function compareVersions(left, right) {
  const a = parseVersion(left), b = parseVersion(right)
  for (let i = 0; i < 3; i++) if (a.numbers[i] !== b.numbers[i]) return Math.sign(a.numbers[i] - b.numbers[i])
  if (!a.prerelease.length || !b.prerelease.length) return Math.sign(b.prerelease.length - a.prerelease.length)
  for (let i = 0; i < Math.max(a.prerelease.length, b.prerelease.length); i++) {
    const x = a.prerelease[i], y = b.prerelease[i]
    if (x === y) continue
    if (x === undefined) return -1
    if (y === undefined) return 1
    const nx = /^\d+$/.test(x), ny = /^\d+$/.test(y)
    if (nx && ny) return BigInt(x) < BigInt(y) ? -1 : 1
    if (nx !== ny) return nx ? -1 : 1
    return x < y ? -1 : 1
  }
  return 0
}

// Match only the host package, preserving dependency versions and existing formatting.
export function updateVersionFiles(contents, version) {
  parseVersion(version)
  const previous = JSON.parse(contents['package.json']).version
  const updated = {}
  for (const path of versionFiles) {
    if (path === 'README.md') {
      updated[path] = updateReadmeVersion(contents[path], version)
      continue
    }
    let source = contents[path], count = 0
    const replaceVersion = (block, pattern) => block.replace(pattern, (match, before, current, after) => {
      assert.equal(current, previous, `${path} 与 package.json 版本不一致`)
      count++
      return `${before}${version}${after}`
    })
    if (path.endsWith('.json')) {
      assert.equal(JSON.parse(source).version, previous, `${path} 顶层版本不一致`)
      source = replaceVersion(source, /^(  "version"\s*:\s*")([^"]+)(")/m)
    } else if (path.endsWith('.toml')) {
      source = source.replace(/^\[package\]\r?\n[\s\S]*?(?=^\[|(?![\s\S]))/m,
        block => replaceVersion(block, /^(version\s*=\s*")([^"]+)(")/m))
    } else {
      source = source.replace(/^\[\[package\]\]\r?\nname = "bbar"\r?\n[\s\S]*?(?=^\[\[package\]\]|(?![\s\S]))/gm,
        block => replaceVersion(block, /^(version\s*=\s*")([^"]+)(")/m))
    }
    assert.equal(count, 1, `${path} 必须且只能有一个宿主版本字段`)
    updated[path] = source
  }
  return { previous, updated }
}

// The README badge links to releases/latest, which only stable releases become, so prereleases leave it as is.
// It may lag behind package.json after prereleases; its current version is replaced, not compared.
export function updateReadmeVersion(source, version) {
  if (parseVersion(version).prerelease.length) return source
  const replaceOnce = (text, pattern, replacement, label) => {
    let count = 0
    const result = text.replace(pattern, () => { count++; return replacement })
    assert.equal(count, 1, `README.md 必须且只能有一个${label}`)
    return result
  }
  // Shields static badges escape "-" in the message as "--".
  source = replaceOnce(source, /(?<=img\.shields\.io\/badge\/版本-v)(?:--|[^-)\s])+(?=-)/g, version, '版本徽章')
  return replaceOnce(source, /\[[0-9A-Za-z.-]+ 中文发行说明\]\(docs\/releases\/[0-9A-Za-z.-]+\.md\)/g,
    `[${version} 中文发行说明](docs/releases/${version}.md)`, '发行说明链接')
}

export function githubRepository(remote) {
  const match = /^(?:git@github\.com:|ssh:\/\/git@github\.com\/|https:\/\/github\.com\/)([\w.-]+\/[\w.-]+?)(?:\.git)?$/.exec(remote.trim())
  assert.ok(match, 'origin 必须是 GitHub SSH 或 HTTPS 仓库地址')
  return match[1]
}

export async function verifyReleaseArtifacts(directory, { version, commit, submodules, publicKey }) {
  const build = JSON.parse(await readFile(join(directory, 'build.json'), 'utf8'))
  assert.equal(build.version, version, '构建产物版本不匹配')
  assert.equal(build.commit, commit, '构建产物不是当前提交')
  assert.deepEqual(build.submodules, submodules, '构建使用的子模块提交不匹配')
  assert.ok(build.update, '正式发布必须有更新签名')
  const filename = `bBar_${version}_x64-setup.exe`
  const assets = []
  for (const name of [filename, `${filename}.sig`, 'updater-artifact.json']) {
    const path = join(directory, name), bytes = await readFile(path)
    const asset = { name, path, size: bytes.length, sha256: sha256(bytes) }
    if (name !== 'updater-artifact.json') {
      const record = build.files.find(file => basename(file.path) === name)
      assert.ok(record, `build.json 缺少 ${name}`)
      assert.equal(record.bytes, asset.size, `${name} 大小与构建记录不符`)
      assert.equal(record.sha256, asset.sha256, `${name} 哈希与构建记录不符`)
    }
    assets.push(asset)
  }
  const manifest = JSON.parse(await readFile(assets[2].path, 'utf8'))
  const expected = {
    version, target: 'windows-x86_64', filename, signatureFile: `${filename}.sig`,
    bytes: assets[0].size, sha256: assets[0].sha256, publicKeySha256: sha256(publicKey),
  }
  assert.deepEqual(manifest, expected, '更新清单与已签名安装包不匹配')
  for (const [key, value] of Object.entries(expected)) assert.equal(build.update[key], value, `构建更新记录 ${key} 不匹配`)
  verifySignedArtifact(await readFile(assets[0].path), await readFile(assets[1].path, 'utf8'), publicKey, version, filename)
  return assets
}

export const releaseMarker = commit => `<!-- bbar-release:${commit} -->`

// AGENTS.md requires reviewed Chinese notes; GitHub's generated changelog is never a fallback.
export async function readReleaseNotes(path) {
  let notes
  try { notes = await readFile(path, 'utf8') }
  catch (error) {
    if (error.code !== 'ENOENT') throw error
    throw new Error(`缺少发行说明 ${path}。请先编写中文发行说明，或用 --notes 指定文件。`)
  }
  assert.ok(/\p{Script=Han}/u.test(notes), `发行说明 ${path} 未包含中文说明，请写明本次实际改动后再发布。`)
  return notes
}

export function assertDraft(release, commit) {
  if (!release) return
  assert.ok(release.draft, `同名 Release 已发布，不会覆盖：${release.html_url}`)
  assert.ok(release.body?.includes(releaseMarker(commit)), '已有草稿不属于当前提交的发布流程，不会修改')
  assert.equal(release.target_commitish, commit, '草稿目标提交不匹配')
}

export async function readRelease(gh, repo, tag) {
  // The REST /releases/tags endpoint omits drafts. gh resolves draft IDs via GraphQL.
  let release
  try { release = JSON.parse(await gh(['release', 'view', tag, '--repo', repo, '--json', 'databaseId'])) }
  catch (error) {
    if (/^release not found\s*$/m.test(error.message)) return undefined
    throw error
  }
  return JSON.parse(await gh(['api', `repos/${repo}/releases/${release.databaseId}`]))
}

export function verifyUploadedAssets(release, assets) {
  assert.equal(release.assets.length, assets.length, '远端资产数量不匹配，暂不发布')
  for (const asset of assets) {
    const remote = release.assets.find(item => item.name === asset.name)
    assert.ok(remote, `远端缺少 ${asset.name}`)
    assert.equal(remote.state, 'uploaded', `${asset.name} 尚未上传完整`)
    assert.equal(remote.size, asset.size, `${asset.name} 远端大小不匹配`)
    assert.equal(remote.digest, `sha256:${asset.sha256}`, `${asset.name} 远端 SHA-256 不匹配`)
  }
}

export async function publishGitHubRelease({ repo, version, commit, assets, notesFile }, gh) {
  const tag = `v${version}`
  let release = await readRelease(gh, repo, tag)
  assertDraft(release, commit)
  if (!release) {
    await gh(['release', 'create', tag, '--repo', repo, '--draft', '--verify-tag', '--target', commit,
      '--title', `bBar ${version}`, '--notes-file', notesFile, ...(version.includes('-') ? ['--prerelease'] : [])])
    release = await readRelease(gh, repo, tag)
    assert.ok(release, '创建草稿后未能读取 Release')
    assertDraft(release, commit)
  }
  // --clobber is limited to a draft created by this flow for this exact commit.
  await gh(['release', 'upload', tag, ...assets.map(asset => asset.path), '--repo', repo, '--clobber'])
  release = await readRelease(gh, repo, tag)
  assert.ok(release, '上传后未能读取 Release')
  assertDraft(release, commit)
  verifyUploadedAssets(release, assets)
  await gh(['release', 'edit', tag, '--repo', repo, '--draft=false', `--prerelease=${version.includes('-')}`,
    ...(version.includes('-') ? [] : ['--latest'])])
  release = await readRelease(gh, repo, tag)
  assert.ok(release && !release.draft, '尚未确认 Release 发布成功，请查看 GitHub 后再重试')
  verifyUploadedAssets(release, assets)
  return release
}
