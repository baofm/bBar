import { spawn } from 'node:child_process'
import { existsSync, mkdirSync } from 'node:fs'
import { join } from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../', import.meta.url))
const dataDir = join(root, 'artifacts/dev-host/data')
const database = join(dataDir, 'bbar.db')
mkdirSync(dataDir, { recursive: true })
if (!existsSync(database)) {
  const db = new DatabaseSync(database)
  db.exec('CREATE TABLE settings (id INTEGER PRIMARY KEY CHECK(id=1), value TEXT NOT NULL)')
  db.prepare('INSERT INTO settings (id, value) VALUES (1, ?)').run(JSON.stringify({
    shortcut: 'Ctrl+Alt+Shift+F10',
    launchAtLogin: false,
    hideOnBlur: false,
    superPanel: { masterEnabled: false },
  }))
  db.close()
}

console.log(`启动 bBar 开发版，数据目录：${dataDir}`)
console.log('首次默认唤起快捷键：Ctrl+Alt+Shift+F10；前端修改自动热更新，Ctrl+C 停止。')
const child = spawn(process.execPath, [
  join(root, 'node_modules/@tauri-apps/cli/tauri.js'),
  'dev', '--config', join(root, 'src-tauri/tauri.dev.conf.json'),
  ...process.argv.slice(2),
], {
  cwd: root,
  env: { ...process.env, BBAR_DATA_DIR: dataDir },
  stdio: 'inherit',
  windowsHide: true,
})
child.on('error', error => { console.error(error); process.exitCode = 1 })
child.on('exit', code => { process.exitCode = code ?? 1 })
