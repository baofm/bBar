import { test } from 'node:test'
import assert from 'node:assert/strict'
import { mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { run } from '../scripts/lib/run.mjs'
import {
  parseVersion, compareVersions, updateVersionFiles, updateReadmeVersion, githubRepository, sha256,
  verifyReleaseArtifacts, releaseMarker, readRelease, publishGitHubRelease, readReleaseNotes,
} from '../scripts/lib/release-publishing.mjs'

test('GitHub JSON is captured in full without stderr or broken UTF-8, including long release notes', async () => {
  const output = await run(process.execPath, ['-e', "process.stderr.write('diagnostic warning'); process.stdout.write(JSON.stringify({body:'中文'.repeat(40000)}))"], { captureStdout: true })
  assert.deepEqual(JSON.parse(output), { body: '中文'.repeat(40000) })
})

test('versions follow SemVer ordering and cannot inject paths or CLI options', () => {
  for (const invalid of ['v0.1.0', '01.1.0', '../0.1.0', '--help', '0.1.0+build', '0.1.0-alpha.01']) {
    assert.throws(() => parseVersion(invalid))
  }
  const versions = ['0.1.0-alpha.2', '0.1.0-alpha.10', '0.1.0-beta', '0.1.0-rc.1', '0.1.0', '0.1.1', '1.0.0']
  for (let i = 1; i < versions.length; i++) {
    assert.equal(compareVersions(versions[i], versions[i - 1]), 1)
    assert.equal(compareVersions(versions[i - 1], versions[i]), -1)
  }
  assert.equal(compareVersions('0.1.0', '0.1.0'), 0)
})

const versionSources = {
  'package.json': '{\r\n  "version": "0.1.0-alpha.53",\r\n  "dependencies": {"sdk": "0.1.0-alpha.53"}\r\n}\r\n',
  'src-tauri/tauri.conf.json': '{\n  "version": "0.1.0-alpha.53"\n}\n',
  'src-tauri/Cargo.toml': '[package]\nname = "bbar"\nversion = "0.1.0-alpha.53"\n\n[dependencies]\nsdk = "0.1.0-alpha.53"\n',
  'src-tauri/Cargo.lock': 'version = 4\n\n[[package]]\nname = "aaa"\nversion = "0.1.0-alpha.53"\n\n[[package]]\nname = "bbar"\nversion = "0.1.0-alpha.53"\ndependencies = ["sdk"]\n\n[[package]]\nname = "sdk"\nversion = "0.1.0-alpha.53"\n',
  'README.md': readme('0.0.9'),
}

function readme(version) {
  return `[![最新版本](https://img.shields.io/badge/版本-v${version.replaceAll('-', '--')}-238636)](https://github.com/baofm/bBar/releases/latest)\n\n`
    + `- [${version} 中文发行说明](docs/releases/${version}.md)\n`
}

test('only the four host versions and README references change, preserving dependency versions and line endings', () => {
  const { previous, updated } = updateVersionFiles(versionSources, '0.1.0')
  assert.equal(previous, '0.1.0-alpha.53')
  assert.equal(updated['README.md'], readme('0.1.0'))
  for (const path of Object.keys(versionSources).filter(path => path !== 'README.md')) {
    const original = versionSources[path]
    const expected = path.endsWith('.lock')
      ? original.replace('name = "bbar"\nversion = "0.1.0-alpha.53"', 'name = "bbar"\nversion = "0.1.0"')
      : original.replace('"0.1.0-alpha.53"', '"0.1.0"')
    assert.equal(updated[path], expected)
  }
  assert.deepEqual(updateVersionFiles(updated, '0.1.0').updated, updated)
})

test('out-of-sync or absent host versions are refused before edits', () => {
  assert.throws(() => updateVersionFiles({ ...versionSources, 'src-tauri/tauri.conf.json': '{"version":"0.2.0"}' }, '0.1.0'), /版本不一致/)
  assert.throws(() => updateVersionFiles({ ...versionSources, 'src-tauri/Cargo.lock': 'version = 4\n' }, '0.1.0'), /宿主版本字段/)
})

test('README follows stable releases only and refuses missing or repeated version references', async () => {
  const sources = { ...versionSources, 'README.md': readme('0.1.0-alpha.52') }
  assert.equal(updateVersionFiles(sources, '0.1.0-alpha.54').updated['README.md'], sources['README.md'])
  assert.equal(updateVersionFiles(sources, '0.1.0').updated['README.md'], readme('0.1.0'))
  for (const [body, message] of [['# bBar\n', /版本徽章/], [readme('0.0.9').repeat(2), /版本徽章/], [readme('0.0.9').split('\n')[0], /发行说明链接/]]) {
    assert.throws(() => updateVersionFiles({ ...versionSources, 'README.md': body }, '0.1.0'), message)
  }
  const committed = await readFile(new URL('../README.md', import.meta.url), 'utf8')
  assert.match(updateReadmeVersion(committed, '9.9.9'), /版本-v9\.9\.9-[\s\S]*\[9\.9\.9 中文发行说明\]\(docs\/releases\/9\.9\.9\.md\)/)
})

test('GitHub repository comes from origin without accepting embedded credentials', () => {
  for (const remote of ['git@github.com:baofm/bBar.git', 'https://github.com/baofm/bBar.git', 'ssh://git@github.com/baofm/bBar']) {
    assert.equal(githubRepository(remote), 'baofm/bBar')
  }
  for (const remote of ['https://token@github.com/baofm/bBar', 'https://github.com.evil/baofm/bBar', 'C:\\repo']) assert.throws(() => githubRepository(remote))
})

async function artifactFixture(t) {
  const directory = await mkdtemp(join(tmpdir(), 'bbar-release-test-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const version = '0.1.0-alpha.999', filename = `bBar_${version}_x64-setup.exe`
  const bytes = await readFile(new URL('./fixtures/app-update/package.bin', import.meta.url))
  const signature = await readFile(new URL('./fixtures/app-update/package.sig', import.meta.url))
  const publicKey = (await readFile(new URL('./fixtures/app-update/public-key.txt', import.meta.url), 'utf8')).trim()
  const submodules = { 'bbar-plugin-dev': { revision: 'dev-commit', version: '0.1.0' } }
  const manifest = { version, target: 'windows-x86_64', filename, signatureFile: `${filename}.sig`, bytes: bytes.length, sha256: sha256(bytes), publicKeySha256: sha256(publicKey) }
  const build = { version, commit: 'host-commit', submodules, update: manifest, files: [
    { path: join(directory, filename), bytes: bytes.length, sha256: sha256(bytes) },
    { path: join(directory, `${filename}.sig`), bytes: signature.length, sha256: sha256(signature) },
  ] }
  await writeFile(build.files[0].path, bytes)
  await writeFile(build.files[1].path, signature)
  await writeFile(join(directory, 'updater-artifact.json'), JSON.stringify(manifest))
  await writeFile(join(directory, 'build.json'), JSON.stringify(build))
  return { directory, build, manifest, bytes, expected: { version, commit: build.commit, submodules, publicKey } }
}

test('prepared artifacts must match version, commit, submodules and the signed installer', async t => {
  const { directory, expected } = await artifactFixture(t)
  assert.equal((await verifyReleaseArtifacts(directory, expected)).length, 3)
  await assert.rejects(verifyReleaseArtifacts(directory, { ...expected, commit: 'other-commit' }), /当前提交/)
  await assert.rejects(verifyReleaseArtifacts(directory, { ...expected, version: '0.2.0' }), /版本不匹配/)
  await assert.rejects(verifyReleaseArtifacts(directory, { ...expected, submodules: {} }), /子模块/)
})

test('relabelled package with recomputed local hashes still fails cryptographic verification', async t => {
  const { directory, expected, build, manifest, bytes } = await artifactFixture(t)
  const modified = Buffer.from(bytes)
  modified[0] ^= 1
  const hash = sha256(modified)
  build.files[0].sha256 = hash
  manifest.sha256 = hash
  await writeFile(build.files[0].path, modified)
  await writeFile(join(directory, 'build.json'), JSON.stringify(build))
  await writeFile(join(directory, 'updater-artifact.json'), JSON.stringify(manifest))
  await assert.rejects(verifyReleaseArtifacts(directory, expected), /签名验证失败/)
})

test('a mismatched updater manifest cannot be uploaded', async t => {
  const { directory, expected, manifest } = await artifactFixture(t)
  await writeFile(join(directory, 'updater-artifact.json'), JSON.stringify({ ...manifest, filename: 'wrong.exe' }))
  await assert.rejects(verifyReleaseArtifacts(directory, expected), /清单/)
})

function fakeGitHub({ initial, failUpload = false, badDigest = false } = {}) {
  let release = initial && structuredClone(initial)
  const mutations = []
  const commit = 'host-commit', version = '0.1.0', repo = 'baofm/bBar'
  const assets = ['bBar_0.1.0_x64-setup.exe', 'bBar_0.1.0_x64-setup.exe.sig', 'updater-artifact.json']
    .map(name => ({ name, path: join('C:/release with spaces', name), size: 42, sha256: 'a'.repeat(64) }))
  const gh = async args => {
    if (args[0] === 'api') {
      assert.ok(args[1].endsWith('/releases/123'), 'drafts must be fetched by ID, not by tag')
      if (!release) throw new Error('gh: Not Found (HTTP 404)')
      return JSON.stringify(release)
    }
    const operation = args[1]
    if (operation === 'view') {
      if (!release) throw new Error('gh exited 1\nrelease not found\n')
      return JSON.stringify({ databaseId: 123 })
    }
    mutations.push(operation)
    if (operation === 'create') {
      assert.ok(args.includes('--draft'))
      assert.ok(args.includes('--verify-tag'))
      release = { draft: true, body: releaseMarker(commit), target_commitish: commit, html_url: 'https://github.com/baofm/bBar/releases/tag/v0.1.0', assets: [] }
    } else if (operation === 'upload') {
      assert.ok(release.draft)
      assert.ok(args.includes(assets[0].path), 'paths with spaces remain a single argument')
      release.assets = assets.map(asset => ({ ...asset, state: 'uploaded', digest: `sha256:${badDigest ? 'bad' : asset.sha256}` }))
      if (failUpload) {
        failUpload = false
        release.assets.pop()
        throw new Error('network interrupted after partial upload')
      }
    } else if (operation === 'edit') {
      assert.ok(args.includes('--draft=false'))
      assert.equal(release.assets.length, 3)
      release.draft = false
    } else throw new Error(`unexpected gh operation: ${args}`)
    return ''
  }
  return { gh, mutations, options: { repo, version, commit, assets, notesFile: 'notes.md' } }
}

test('Release remains a draft until all assets pass remote integrity verification', async () => {
  const { gh, options, mutations } = fakeGitHub()
  const release = await publishGitHubRelease(options, gh)
  assert.equal(release.draft, false)
  assert.deepEqual(mutations, ['create', 'upload', 'edit'])
})

test('partial upload can resume the owned draft without creating a duplicate Release', async () => {
  const { gh, options, mutations } = fakeGitHub({ failUpload: true })
  await assert.rejects(publishGitHubRelease(options, gh), /network interrupted/)
  assert.deepEqual(mutations, ['create', 'upload'])
  await publishGitHubRelease(options, gh)
  assert.deepEqual(mutations, ['create', 'upload', 'upload', 'edit'])
})

test('published Releases and unrelated drafts are never modified', async () => {
  for (const initial of [
    { draft: false, body: releaseMarker('host-commit'), html_url: 'published' },
    { draft: true, body: 'manually created draft' },
    { draft: true, body: releaseMarker('host-commit'), target_commitish: 'other-commit' },
  ]) {
    const { gh, options, mutations } = fakeGitHub({ initial })
    await assert.rejects(publishGitHubRelease(options, gh))
    assert.deepEqual(mutations, [])
  }
})

test('corrupted remote assets leave the Release in draft', async () => {
  const { gh, options, mutations } = fakeGitHub({ badDigest: true })
  await assert.rejects(publishGitHubRelease(options, gh), /SHA-256/)
  assert.deepEqual(mutations, ['create', 'upload'])
})

test('release notes must be an existing Chinese description instead of a generated changelog', async t => {
  const directory = await mkdtemp(join(tmpdir(), 'bbar-release-notes-'))
  t.after(() => rm(directory, { recursive: true, force: true }))
  await assert.rejects(readReleaseNotes(join(directory, 'missing.md')), /缺少发行说明/)
  const path = join(directory, 'notes.md')
  for (const body of ['', '\n', '**Full Changelog**: https://github.com/baofm/bBar/compare/v0.2.2...v0.2.3\n']) {
    await writeFile(path, body)
    await assert.rejects(readReleaseNotes(path), /未包含中文说明/)
  }
  const notes = '# bBar 0.2.3\n\n- 新增 Node.js 插件后台。\n'
  await writeFile(path, notes)
  assert.equal(await readReleaseNotes(path), notes)
})

test('every committed release note passes the publishing check', async () => {
  const directory = new URL('../docs/releases/', import.meta.url)
  for (const name of (await readdir(directory)).filter(name => name.endsWith('.md'))) {
    await readReleaseNotes(fileURLToPath(new URL(name, directory)))
  }
})

test('authentication or network errors cannot be mistaken for an absent Release', async () => {
  for (const message of ['HTTP 401', 'HTTP 403', 'HTTP 502', 'socket hang up']) {
    await assert.rejects(readRelease(async () => { throw new Error(message) }, 'baofm/bBar', 'v0.1.0'), { message })
  }
})
