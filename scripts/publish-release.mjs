import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdir, readFile, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'
import { run } from './lib/run.mjs'
import { checkSubmodules } from './lib/submodules.mjs'
import { publicKey, signingEnvironment } from './lib/update-signing.mjs'
import {
  versionFiles, updateVersionFiles, compareVersions, parseVersion, githubRepository,
  verifyReleaseArtifacts, readRelease, assertDraft, releaseMarker, publishGitHubRelease, readReleaseNotes,
} from './lib/release-publishing.mjs'

process.chdir(fileURLToPath(new URL('../', import.meta.url)))
const git = async args => (await run('git', args)).trim()
const json = async path => JSON.parse(await readFile(path, 'utf8'))
const writeJson = (path, value) => writeFile(path, `${JSON.stringify(value, null, 2)}\n`)

async function cleanWorktree() {
  assert.equal(await git(['status', '--porcelain', '--untracked-files=no']), '',
    '存在受跟踪文件的未提交改动，请先提交。脚本不会代为提交业务代码；未跟踪文件不纳入版本提交。')
}

async function localTagCommit(tag) {
  return await git(['tag', '--list', tag]) ? git(['rev-parse', `refs/tags/${tag}^{commit}`]) : undefined
}

async function remoteTagCommit(tag) {
  const refs = await git(['ls-remote', '--tags', 'origin', `refs/tags/${tag}`, `refs/tags/${tag}^{}`])
  const lines = refs.split(/\r?\n/).filter(Boolean)
  return (lines.find(line => line.endsWith('^{}')) ?? lines[0])?.split(/\s/)[0]
}

async function githubCli() {
  const candidates = [
    process.env.ProgramFiles && join(process.env.ProgramFiles, 'GitHub CLI', 'gh.exe'),
    process.env.LOCALAPPDATA && join(process.env.LOCALAPPDATA, 'Programs', 'GitHub CLI', 'bin', 'gh.exe'),
    process.env.LOCALAPPDATA && join(process.env.LOCALAPPDATA, 'Microsoft', 'WinGet', 'Links', 'gh.exe'),
  ].filter(Boolean)
  const executable = candidates.find(existsSync) || 'gh'
  try { await run(executable, ['--version']) }
  catch { throw new Error('未找到 GitHub CLI。请先运行 winget install --id GitHub.cli --exact --source winget，然后重新运行发布命令。') }
  const gh = args => run(executable, args, { captureStdout: true, env: { ...process.env, GH_PROMPT_DISABLED: '1', GH_HOST: 'github.com' } })
  try { await gh(['auth', 'status', '--hostname', 'github.com']) }
  catch {
    const loginArgs = ['auth', 'login', '--hostname', 'github.com', '--git-protocol', 'ssh', '--web', '--skip-ssh-key']
    const hint = 'GitHub CLI 尚未授权或授权已失效。首次运行 gh auth login --hostname github.com --git-protocol ssh --web --skip-ssh-key 完成浏览器授权，然后重跑同一发布命令。也可通过 GH_TOKEN/GITHUB_TOKEN 提供授权。Git SSH 权限不能创建 Release。'
    if (!process.stdin.isTTY || !process.stdout.isTTY || process.env.GH_TOKEN || process.env.GITHUB_TOKEN) throw new Error(hint)
    console.log('首次发布需要一次 GitHub 浏览器授权，正在启动登录；授权后自动继续。')
    await new Promise((resolve, reject) => {
      const child = spawn(executable, loginArgs, { stdio: 'inherit', windowsHide: true })
      child.once('error', reject)
      child.once('exit', code => code === 0 ? resolve() : reject(new Error(hint)))
    })
    await gh(['auth', 'status', '--hostname', 'github.com'])
  }
  return gh
}

async function main() {
  const { values } = parseArgs({ options: {
    version: { type: 'string' }, notes: { type: 'string' },
    'prepare-only': { type: 'boolean', default: false }, 'dry-run': { type: 'boolean', default: false },
    help: { type: 'boolean', default: false },
  } })
  if (values.help) {
    console.log('pnpm release --version <x.y.z[-alpha.1]> [--prepare-only | --dry-run] [--notes <文件>]')
    return
  }
  assert.ok(values.version, '需要 --version，例如 pnpm release --version 0.1.0')
  assert.ok(process.platform === 'win32' && process.arch === 'x64', '此发布流程面向 Windows x64')
  const version = values.version
  parseVersion(version)
  await cleanWorktree()
  const submodules = await checkSubmodules()
  const repo = githubRepository(await git(['remote', 'get-url', '--push', 'origin']))
  const branch = await git(['symbolic-ref', '--quiet', '--short', 'HEAD'])
  const originalCommit = await git(['rev-parse', 'HEAD'])
  const contents = Object.fromEntries(await Promise.all(versionFiles.map(async path => [path, await readFile(path, 'utf8')])))
  const { previous, updated } = updateVersionFiles(contents, version)
  assert.ok(compareVersions(version, previous) >= 0, `不能将 ${previous} 降级为 ${version}`)
  const tag = `v${version}`, localTag = await localTagCommit(tag)
  if (localTag) assert.ok(previous === version && localTag === originalCommit, `${tag} 已指向其他版本或提交，不会覆盖标签`)
  // Check notes before any edits or builds; --prepare-only does not publish, so it does not need them yet.
  const notesPath = values.notes || join('docs', 'releases', `${version}.md`)
  const releaseNotes = values['prepare-only'] ? undefined : await readReleaseNotes(resolve(notesPath))
  const output = resolve('artifacts', `release-${version}`)
  const receiptPath = join(output, 'prepared.json')
  console.log(`发布目标：${repo} / ${tag}（${branch}）`)
  console.log(`版本：${previous} → ${version}；产物：${output}`)
  if (values['dry-run']) {
    console.log(`预览：同步四处宿主版本${parseVersion(version).prerelease.length ? '（预发布版不改 README）' : '及 README 版本号'} → 自动检查 → 版本提交 → 编译 NSIS 安装包 → 签名验签。`)
    if (!values['prepare-only']) console.log('随后：推送当前分支和版本标签 → 创建草稿 → 上传并校验三项资产 → 发布 Release。')
    console.log('本次未修改文件或 Git，也未访问 Releases API。')
    return
  }

  let gh
  if (!values['prepare-only']) {
    gh = await githubCli()
    assert.equal((await gh(['api', `repos/${repo}`, '--jq', '.permissions.push'])).trim(), 'true', 'GitHub 授权需要主仓库 Contents 读写权限')
    const remoteTag = await remoteTagCommit(tag)
    if (remoteTag) assert.ok(previous === version && remoteTag === originalCommit, '远端同名标签已存在且不匹配，不会覆盖')
    const release = await readRelease(gh, repo, tag)
    if (release) {
      assert.ok(previous === version, '远端已有同名 Release，请选择尚未发布的版本')
      assertDraft(release, originalCommit)
    }
  }

  await mkdir(output, { recursive: true })
  const key = await publicKey()
  const expected = { version, commit: originalCommit, submodules, publicKey: key }
  const receipt = existsSync(receiptPath) ? await json(receiptPath) : undefined
  let assets, commit = originalCommit
  if (previous === version && receipt?.commit === commit && receipt.version === version && receipt.checksPassed) {
    assets = await verifyReleaseArtifacts(output, expected)
    console.log('复用同一提交已经检查并验签的安装包。')
  } else {
    await signingEnvironment()
    try {
      if (previous !== version) for (const path of versionFiles) await writeFile(path, updated[path])
      console.log(`运行宿主检查（类型、发布流程、签名、Rust）；日志：${join(output, 'verification.log')}`)
      await run(process.execPath, ['scripts/verify.mjs', '--only', 'host'], { logPath: join(output, 'verification.log') })
    } catch (error) {
      // Restore only version edits still identical to this invocation's writes.
      if (previous !== version) for (const path of versionFiles) {
        if (await readFile(path, 'utf8') === updated[path]) await writeFile(path, contents[path])
      }
      throw error
    }
    assert.equal(await git(['rev-parse', 'HEAD']), originalCommit, '检查期间 HEAD 发生变化，请重试')
    if (previous !== version) {
      for (const path of versionFiles) assert.equal(await readFile(path, 'utf8'), updated[path], `${path} 在检查期间发生变化`)
      await git(['add', '--', ...versionFiles])
      await git(['commit', '-m', `chore: release ${tag}`, '--only', '--', ...versionFiles])
      commit = await git(['rev-parse', 'HEAD'])
    }
    await cleanWorktree()
    console.log(`检查通过，开始编译和签名；日志：${join(output, 'desktop-build.log')}`)
    await run(process.execPath, ['scripts/build-release.mjs', '--out', output], { logPath: join(output, 'build-command.log') })
    assets = await verifyReleaseArtifacts(output, { ...expected, commit })
    await writeJson(receiptPath, { version, commit, submodules, checksPassed: true, preparedAt: new Date().toISOString() })
  }

  await cleanWorktree()
  assert.equal(await git(['rev-parse', 'HEAD']), commit, '构建期间 HEAD 发生变化，请重新准备')
  assert.deepEqual(await checkSubmodules(), submodules, '构建期间子模块发生变化')
  console.log(`本地准备完成：${assets[0].path}`)
  if (values['prepare-only']) {
    console.log(`发布时运行：pnpm release --version ${version}${values.notes ? ' --notes <同一说明文件>' : ''}；发布前需准备中文发行说明 ${notesPath}`)
    return
  }

  const existingTag = await localTagCommit(tag)
  if (existingTag) assert.equal(existingTag, commit, '本地标签已指向其他提交')
  else await git(['tag', '-a', tag, '-m', `bBar ${version}`, commit])
  console.log('原子推送当前分支及版本标签…')
  await git(['push', '--atomic', 'origin', `HEAD:refs/heads/${branch}`, `refs/tags/${tag}:refs/tags/${tag}`])
  assert.equal(await remoteTagCommit(tag), commit, '推送后远端标签不匹配')

  const notesFile = join(output, 'release-notes.md')
  await writeFile(notesFile, `${releaseMarker(commit)}\n\n${releaseNotes}\n`)
  console.log('创建或恢复发布草稿，上传安装包、签名和更新清单，核对远端 SHA-256 后发布…')
  const release = await publishGitHubRelease({ repo, version, commit, assets, notesFile }, gh)
  await writeJson(join(output, 'published.json'), { version, commit, releaseId: release.id, url: release.html_url, publishedAt: release.published_at })
  console.log(`已发布：${release.html_url}`)
}

main().catch(error => { console.error(`发布未完成：${error.message}`); process.exitCode = 1 })
