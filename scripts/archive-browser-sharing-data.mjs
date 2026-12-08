import { readFile, rename, mkdir, cp, rm, realpath } from 'node:fs/promises'
import { resolve, join, dirname } from 'node:path'
const build = JSON.parse(await readFile(`artifacts/browser-sharing/${process.argv[2] ?? 'debug'}-build.json`, 'utf8'))
if (!/^dev\.bbar\.(review|perf)\d+$/.test(build.identifier)) throw Error('Only isolated review data may be archived')
const root = resolve(`artifacts/browser-sharing/archive-${build.identifier}-${Date.now()}`)
await mkdir(root)
for (const [base, label] of [[process.env.APPDATA, 'data'], [process.env.LOCALAPPDATA, 'local']]) {
  const path = resolve(base, build.identifier)
  if (dirname(path).toLowerCase() !== resolve(base).toLowerCase()) throw Error('Out-of-scope test profile')
  try {
    if ((await realpath(path)).toLowerCase() !== path.toLowerCase()) throw Error('Refusing redirected test profile')
    try { await rename(path, join(root, label)) } catch (e) {
      if (e.code !== 'EXDEV') throw e
      await cp(path, join(root, label), { recursive: true, errorOnExist: true, force: false })
      await rm(path, { recursive: true })
    }
  } catch (e) { if (e.code !== 'ENOENT') throw e }
}
console.log(root)
