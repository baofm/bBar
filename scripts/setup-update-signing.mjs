import { access, mkdir, readFile, writeFile } from 'node:fs/promises'
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path'
import { execFileSync } from 'node:child_process'
import { localUpdateKeyPath, signer, updatePublicKeyPath } from './lib/update-signing.mjs'

if (process.platform !== 'win32') throw new Error('本机签名密钥初始化面向 Windows；CI 请直接配置签名 Secret。')
const root = resolve('.'), privateKey = resolve(localUpdateKeyPath())
const inside = relative(root, privateKey)
if (inside !== '..' && !inside.startsWith(`..${sep}`) && !isAbsolute(inside)) throw new Error('更新签名私钥必须保存在仓库目录之外。')
const exists = async path => { try { await access(path); return true } catch (error) { if (error.code === 'ENOENT') return false; throw error } }
if (!await exists(privateKey)) {
  if (await exists(updatePublicKeyPath)) throw new Error('仓库已配置更新公钥。请恢复对应的原始私钥，不要为已有用户重新生成密钥。')
  await mkdir(dirname(privateKey), { recursive: true })
  const identity = execFileSync('whoami.exe', ['/user', '/fo', 'csv', '/nh'], { windowsHide: true, encoding: 'utf8' })
  const sid = identity.match(/S-1-5-(?:\d+-)*\d+/)?.[0]
  if (!sid) throw new Error('无法确定当前 Windows 用户 SID')
  execFileSync('icacls.exe', [dirname(privateKey), '/inheritance:r', '/grant:r', `*${sid}:(OI)(CI)F`], { windowsHide: true, stdio: 'ignore' })
  await signer(['generate', '--ci', '--write-keys', privateKey, '--password', ''])
}
const key = (await readFile(`${privateKey}.pub`, 'utf8')).trim()
if (await exists(updatePublicKeyPath) && (await readFile(updatePublicKeyPath, 'utf8')).trim() !== key) {
  throw new Error('本机私钥对应的公钥与仓库不同，已保留原有配置。')
}
await writeFile(updatePublicKeyPath, `${key}\n`)
console.log(`更新公钥已保存到 ${updatePublicKeyPath}。私钥仅保存在仓库外的本机签名目录。请按文档离线备份私钥。`)
