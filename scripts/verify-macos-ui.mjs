import assert from 'node:assert/strict'
import { mkdir, writeFile, readFile } from 'node:fs/promises'
import { resolve, join } from 'node:path'
import { spawn } from 'node:child_process'
import { DatabaseSync } from 'node:sqlite'
import { run } from './lib/run.mjs'

assert.equal(process.platform, 'darwin')
const root = resolve(`artifacts/macos-validation/ui-${Date.now()}`)
await mkdir(root, { recursive: true })
const config = join(root, 'config.json')
await writeFile(config, JSON.stringify({ identifier: 'dev.bbar.review.macos.acceptance', productName: 'bBar Acceptance', bundle: { macOS: { signingIdentity: '-' } } }))
await run(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'build', '--debug', '--bundles', 'app', '--features', 'acceptance-tests', '--config', config], { logPath: join(root, 'build.log') })
await run('cargo', ['run', '--locked', '--manifest-path', 'bbar-plugin-dev/Cargo.toml', '--bin', 'bbar-plugin', '--', 'create', join(root, 'node-plugin'), '--template', 'node', '--id', 'dev.verify.macos.node', '--name', 'Mac 后台验收'])
const data = join(root, 'data')
await mkdir(data)
const db = new DatabaseSync(join(data, 'bbar.db'))
db.exec('CREATE TABLE settings (id INTEGER PRIMARY KEY CHECK(id=1), value TEXT NOT NULL)')
// Simulate a Windows backup. Unsupported preferences must not break Mac settings.
db.prepare('INSERT INTO settings (id,value) VALUES (1,?)').run(JSON.stringify({ shortcut: 'Ctrl+Alt+Shift+F10', launchAtLogin: false, hideOnBlur: false, floatingBall: false, doubleCtrl: true, superPanel: { masterEnabled: false, enabled: true } }))
db.close()
const report = join(data, 'report.json')
const child = spawn(resolve('src-tauri/target/debug/bundle/macos/bBar Acceptance.app/Contents/MacOS/bbar'), [], { env: { ...process.env, BBAR_DATA_DIR: data, BBAR_MACOS_ACCEPTANCE_REPORT: report }, stdio: ['ignore', 'pipe', 'pipe'] })
let logs = ''
child.stdout.on('data', chunk => { logs += chunk })
child.stderr.on('data', chunk => { logs += chunk })
const timer = setTimeout(() => child.kill('SIGKILL'), 60000)
const code = await new Promise((resolve, reject) => { child.once('error', reject); child.once('exit', resolve) }).finally(() => clearTimeout(timer))
await writeFile(join(root, 'host.log'), logs)
const result = JSON.parse(await readFile(report, 'utf8'))
assert.equal(result.passed, true, JSON.stringify(result))
assert.equal(code, 0, logs)
console.log(`PASS macOS host IPC、设置页、插件能力、WebView 分离/隐藏恢复状态保留：${report}`)
