import { mkdir, copyFile } from 'node:fs/promises'
import { resolve, dirname } from 'node:path'
import { fileURLToPath } from 'node:url'
import { run } from './lib/run.mjs'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const profile = process.env.TAURI_ENV_DEBUG === 'true' ? 'debug' : 'release'
await run('cargo', ['build', '--locked', '--manifest-path', 'bbar-plugin-dev/Cargo.toml', '--bin', 'bbar-plugin', ...(profile === 'release' ? ['--release'] : [])], { cwd: root })
const binary = `bbar-plugin${process.platform === 'win32' ? '.exe' : ''}`
const destination = resolve(root, 'src-tauri/binaries', binary)
await mkdir(dirname(destination), { recursive: true })
await copyFile(resolve(root, `bbar-plugin-dev/target/${profile}`, binary), destination)
console.log(`已准备独立插件 CLI（${profile}）供安装包使用。`)
