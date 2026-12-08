import { mkdir, copyFile, readFile, writeFile } from 'node:fs/promises'
import { createHash } from 'node:crypto'
import { resolve, join } from 'node:path'
import { run } from './lib/run.mjs'

const profile = process.argv[2] ?? 'debug'
if (!['debug', 'release'].includes(profile)) throw Error('Pass debug or release')
const root = resolve('artifacts/browser-sharing'), identifier = `dev.bbar.${profile === 'debug' ? 'review' : 'perf'}${Date.now()}`
await mkdir(root, { recursive: true })
await mkdir('debug-review', { recursive: true })
const config = join(root, `${profile}-tauri.conf.json`)
await writeFile(config, JSON.stringify({ identifier, productName: 'bBar 浏览器共享验收' }, null, 2))
await run(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'build', '--no-bundle', '--config', config, ...(profile === 'debug' ? ['--debug', '--features', 'acceptance-tests'] : [])], { logPath: join(root, `${profile}-build.log`) })
const executable = resolve('debug-review/debug-test.exe')
await copyFile(`src-tauri/target/${profile}/bbar.exe`, executable)
const metadata = { profile, identifier, executable, commit: (await run('git', ['rev-parse', 'HEAD'])).trim(), dirty: true, sha256: createHash('sha256').update(await readFile(executable)).digest('hex'), builtAt: new Date().toISOString() }
await writeFile(join(root, `${profile}-build.json`), JSON.stringify(metadata, null, 2))
console.log(JSON.stringify(metadata))
