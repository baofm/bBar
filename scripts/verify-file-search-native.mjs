import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { mkdir, writeFile, readFile, copyFile, truncate } from 'node:fs/promises'
import { createInterface } from 'node:readline'
import { join, resolve } from 'node:path'
import { until } from './lib/webview-test.mjs'

assert.ok(process.argv[2], '用法：node scripts/verify-file-search-native.mjs <独立构建的 file-search.exe>')
const helperPath = resolve(process.argv[2])
const root = resolve(`artifacts/local-search/native-${Date.now()}`)
await mkdir(root, { recursive: true })
const helper = spawn(helperPath, [], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] })
const pending = new Map()
let sequence = 0, errors = ''
helper.stderr.on('data', data => { errors += data })
createInterface({ input: helper.stdout }).on('line', line => {
  assert.ok(Buffer.byteLength(line) <= 1024 * 1024, 'native frame limit')
  const message = JSON.parse(line)
  const request = pending.get(message.id)
  if (!request) return
  pending.delete(message.id)
  message.ok ? request.resolve(message.result) : request.reject(new Error(message.error))
})
helper.on('exit', code => {
  for (const request of pending.values()) request.reject(new Error(`helper exited ${code}: ${errors}`))
})
function call(method, payload = {}) {
  const id = ++sequence
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject })
    helper.stdin.write(JSON.stringify({ id, method, payload }) + '\n')
  })
}
const checks = []
const check = name => { checks.push(name); console.log('PASS ' + name) }
const timer = setTimeout(() => helper.kill(), 90_000)
try {
  assert.deepEqual(await call('__hello'), { protocolVersion: 1, features: [] })
  assert.equal((await call('status')).connected, true)
  const all = await call('search', { query: '', rule: '{query}', limit: 50, sort: 'modified-desc' })
  assert.ok(all.total > 0 && all.items.length === 50)
  check('协议握手、连接 Everything、空查询返回全盘分页结果')
  for (let index = 0; index < 63; index++) await writeFile(join(root, `中文 空格-${String(index).padStart(3,'0')}.txt`), 'x'.repeat(index + 1))
  const query = `path:"${root}"`
  await until(async () => (await call('search', { query, rule: 'ext:txt {query}', limit: 100 })).total === 63, 'Everything 索引新夹具')
  const first = await call('search', { query, rule: 'ext:txt {query}', offset: 0, limit: 50, sort: 'name-asc' })
  const second = await call('search', { query, rule: 'ext:txt {query}', offset: 50, limit: 50, sort: 'name-asc' })
  assert.equal(first.items.length, 50)
  assert.equal(second.items.length, 13)
  assert.equal(new Set([...first.items, ...second.items].map(item => item.path)).size, 63)
  assert.match(first.items[0].name, /000\.txt$/)
  assert.equal(first.items[0].size, 1)
  for (const key of ['name','path','size','modified']) for (const order of ['asc','desc']) {
    const rows = (await call('search', { query, rule: 'ext:txt {query}', limit: 100, sort: `${key}-${order}` })).items
    assert.equal(rows.length, 63)
    const compare = (a,b) => ['size','modified'].includes(key) ? a[key] - b[key] : a[key].localeCompare(b[key])
    for (let index=1;index<rows.length;index++) assert.ok(compare(rows[index-1],rows[index]) * (order === 'asc' ? 1 : -1) <= 0)
  }
  check('中文和空格路径、分类、八种排序、50＋13 条连续分页无重复')
  const textPath = join(root, '预览.json')
  await writeFile(textPath, '\uFEFF{"文本":"中文 <script>不执行</script>"}')
  assert.equal((await call('preview', { path: textPath })).text, '{"文本":"中文 <script>不执行</script>"}')
  const utf16 = join(root, 'utf16.txt')
  await writeFile(utf16, Buffer.concat([Buffer.from([255,254]),Buffer.from('中文 UTF-16','utf16le')]))
  assert.equal((await call('preview', { path: utf16 })).text, '中文 UTF-16')
  await writeFile(textPath, 'a'.repeat(100_000))
  const limited = await call('preview', { path: textPath })
  assert.equal(limited.truncated, true)
  assert.equal(limited.text.length, 64 * 1024)
  const binary = join(root, 'binary.txt')
  await writeFile(binary, Buffer.from([1,0,2]))
  assert.equal((await call('preview', { path: binary })).kind, 'metadata')
  const picture = join(root, '预览.png')
  await copyFile('docs/assets/soak-alpha32/resources.png', picture)
  const preview = await call('preview', { path: picture })
  assert.equal(preview.kind, 'image')
  assert.ok(preview.width > 0 && preview.height > 0 && preview.image.startsWith('data:image/png;base64,'))
  assert.ok(preview.image.length < 800_000)
  await truncate(picture, 32*1024*1024+1)
  assert.equal((await call('preview', { path: picture })).kind, 'metadata')
  assert.equal((await call('preview', { path: root })).directory, true)
  const icons = await call('icons', { paths: [textPath, root] })
  assert.ok(icons.icons.every(item => item.icon.startsWith('data:image/png;base64,')))
  await assert.rejects(call('preview', { path: 'relative.txt' }))
  await assert.rejects(call('recycle', { path: 'C:\\' }))
  check('图片、UTF-8/UTF-16、安全文本展示、截断、目录、系统图标和超限回退')
  const recycled = join(root, '仅测试回收站.txt')
  await writeFile(recycled, 'bBar generated recycle fixture')
  await call('recycle', { path: recycled })
  await assert.rejects(readFile(recycled), { code: 'ENOENT' })
  assert.equal((await call('search', { query: `"${recycled}"`, rule: '{query}' })).total, 0, '回收成功后立即排除尚未更新的索引结果')
  const result = spawnSync('powershell.exe', ['-NoProfile','-Command', '$bin=(New-Object -ComObject Shell.Application).NameSpace(10); $items=@($bin.Items() | Where-Object { $_.ExtendedProperty("System.Recycle.DeletedFrom") -eq $env:BBAR_RECYCLE_FIXTURE }); if($items.Count -lt 1){exit 1}; Write-Output $items.Count'], { windowsHide: true, encoding: 'utf8', env: { ...process.env, BBAR_RECYCLE_FIXTURE: root } })
  assert.equal(result.status, 0, '生成的测试文件必须在系统回收站中：' + result.stderr)
  check('仅生成的夹具移入回收站，并从系统回收站核对存在；根目录操作拒绝')
  await call('__shutdown')
  await writeFile(join(root,'report.json'),JSON.stringify({ helperPath, root, checks, status:'passed', finishedAt:new Date().toISOString() },null,2))
  console.log('Report: ' + join(root,'report.json'))
} finally {
  clearTimeout(timer)
  helper.kill()
}
