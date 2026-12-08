import { mkdir, writeFile } from 'node:fs/promises'
import { resolve, join } from 'node:path'
import { run } from './lib/run.mjs'
const root = resolve('artifacts/browser-sharing')
await mkdir(root, { recursive: true })
const output = await run('cargo', ['test', '--manifest-path', 'src-tauri/Cargo.toml', '--lib', '--features', 'acceptance-tests', '--locked', '--no-run', '--message-format=json'], { captureStdout: true, logPath: join(root, 'unit-build.log') })
const artifact = output.split('\n').filter(Boolean).map(line => { try { return JSON.parse(line) } catch { return {} } }).find(item => item.reason === 'compiler-artifact' && item.target?.name === 'bbar_lib' && item.profile?.test && item.executable)
if (!artifact) throw Error('Missing Rust unit-test executable')
if (process.platform === 'win32') {
  // cargo's lib test harness does not inherit Tauri's application manifest.
  // TaskDialogIndirect requires Common Controls v6 before any tests can start.
  const manifest = join(root, 'unit-tests.manifest')
  await writeFile(manifest, '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0"><dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency></assembly>')
  const mt = process.env.BBAR_MT_EXE ?? 'C:/Program Files (x86)/Windows Kits/10/bin/10.0.26100.0/x64/mt.exe'
  await run(mt, ['-nologo', '-manifest', manifest, `-outputresource:${artifact.executable};#1`])
}
console.log(await run(artifact.executable, ['--test-threads=4'], { logPath: join(root, 'unit-tests.log') }))
