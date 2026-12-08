import { checkSubmodules } from './lib/submodules.mjs'

for (const [name, dependency] of Object.entries(await checkSubmodules())) {
  console.log(`${name} / ${dependency.revision.slice(0, 12)} 已核对。`)
}
