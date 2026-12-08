import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import { run } from './run.mjs'

const root = fileURLToPath(new URL('../../', import.meta.url))

export async function checkSubmodules() {
  const dependencies = {}
  for (const path of ['bbar-plugin-dev']) {
    const entry = (await run('git', ['ls-files', '--stage', '--', path], { cwd: root })).trim()
    const [mode, expected] = entry.split(/\s+/)
    assert.equal(mode, '160000', `${path} 必须登记为 Git 子模块`)
    const directory = fileURLToPath(new URL(`../../${path}/`, import.meta.url))
    const revision = (await run('git', ['rev-parse', 'HEAD'], { cwd: directory })).trim()
    assert.equal(revision, expected, `${path} 提交与主仓库不一致；运行 git submodule update --init --recursive，或验证升级后 git add ${path}`)
    const dirty = (await run('git', ['status', '--porcelain'], { cwd: directory })).trim()
    assert.equal(dirty, '', `${path} 有未提交文件，请先在子模块提交，再更新主仓库引用`)
    dependencies[path] = { revision }
  }
  const manifest = JSON.parse(await readFile(new URL('../../bbar-plugin-dev/package.json', import.meta.url), 'utf8'))
  dependencies['bbar-plugin-dev'].version = manifest.version
  return dependencies
}
