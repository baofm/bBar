import { spawn } from 'node:child_process'
import { createWriteStream } from 'node:fs'

export function run(command, args, { cwd, env = process.env, logPath, captureStdout = false } = {}) {
  return new Promise((resolve, reject) => {
    const log = logPath ? createWriteStream(logPath) : undefined
    const child = spawn(command, args, { cwd, env, shell: false, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] })
    let tail = '', stdout = ''
    for (const stream of [child.stdout, child.stderr]) {
      stream.setEncoding('utf8')
      stream.on('data', chunk => {
        log?.write(chunk)
        tail = (tail + chunk).slice(-32768)
        if (captureStdout && stream === child.stdout) stdout += chunk
      })
    }
    child.on('error', error => { log?.end(); reject(error) })
    child.on('close', (code, signal) => {
      log?.end()
      if (code === 0) resolve(captureStdout ? stdout : tail)
      else reject(new Error(`${command} 退出 ${code ?? signal}\n${tail}`))
    })
  })
}
