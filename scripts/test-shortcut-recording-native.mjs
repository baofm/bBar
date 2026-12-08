import assert from 'node:assert/strict'
import { copyFile, mkdir, readdir, writeFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { run } from './lib/run.mjs'

assert.equal(process.platform, 'win32', '快捷键原生测试需要 Windows 交互桌面')
const directory = resolve('artifacts/shortcut-recording/native')
await mkdir(directory, { recursive: true })

// Build only the Rust test runner. No application bundle or installer is produced.
console.log('准备快捷键测试程序（不构建应用安装包）…')
const compilation = await run('cargo', [
  'test', '--locked', '--manifest-path', 'src-tauri/Cargo.toml', '--lib',
  '--features', 'acceptance-tests', 'shortcut_recording::', '--no-run', '--message-format=json',
], { captureStdout: true, logPath: join(directory, 'compile.log') })
const artifact = compilation.trim().split('\n').map(line => JSON.parse(line)).find(
  entry => entry.reason === 'compiler-artifact' && entry.target.name === 'bbar_lib'
    && entry.profile.test && entry.executable,
)
assert.ok(artifact, 'Cargo 未生成快捷键测试程序')
const executable = join(directory, 'shortcut-recording-tests.exe')
await copyFile(artifact.executable, executable)

// Cargo's unit-test executable lacks the Common Controls v6 manifest required by Tauri.
const sdkRoot = join(process.env['ProgramFiles(x86)'], 'Windows Kits/10/bin')
const sdkVersions = (await readdir(sdkRoot)).filter(name => name.startsWith('10.'))
  .sort((a, b) => b.localeCompare(a, undefined, { numeric: true }))
assert.ok(sdkVersions.length, '未找到 Windows SDK manifest 工具')
const manifest = join(directory, 'test.manifest')
await writeFile(manifest, `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
</assembly>
`)
await run(join(sdkRoot, sdkVersions[0], 'x64/mt.exe'), [
  '-nologo', '-manifest', manifest, `-outputresource:${executable};#1`,
])
console.log('在独立 WebView2 窗口验证 Alt+空格录入、长按、松键及退出录入…')
console.log(await run(executable, ['shortcut_recording::', '--include-ignored', '--nocapture'], {
  logPath: join(directory, 'test.log'),
}))
