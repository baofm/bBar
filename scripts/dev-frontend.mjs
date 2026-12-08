import { spawn } from 'node:child_process'
import { build } from 'vite'
import { resolve } from 'node:path'

// Finish the first bundle before Tauri starts compiling embedded resources.
const configFile = resolve('builtin-plugins/settings/vite.config.ts')
await build({ configFile })
const watcher = await build({ configFile, build: { watch: {} } })
const frontend = spawn(process.execPath, ['node_modules/vite/bin/vite.js', '--host', '127.0.0.1'], { stdio: 'inherit', windowsHide: true })
let stopping = false
async function stop(code = 0) {
  if (stopping) return
  stopping = true
  frontend.kill()
  await watcher.close()
  process.exit(code)
}
process.on('SIGINT', () => void stop())
process.on('SIGTERM', () => void stop())
frontend.on('error', error => { console.error(error); void stop(1) })
frontend.on('exit', code => void stop(code ?? 0))
