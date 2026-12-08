import { spawn } from 'node:child_process'
import { access, readFile } from 'node:fs/promises'
import { join, resolve } from 'node:path'
import { homedir } from 'node:os'
import { createHash, createPublicKey, verify } from 'node:crypto'

export const updatePublicKeyPath = resolve('src-tauri/update-public-key.txt')
export const localUpdateKeyPath = () => process.env.BBAR_UPDATER_KEY_PATH
  || join(process.platform === 'win32' ? (process.env.LOCALAPPDATA || join(homedir(), 'AppData', 'Local')) : join(homedir(), 'Library', 'Application Support'), 'bBar-signing', 'updater.key')

export async function signingEnvironment() {
  if (process.env.TAURI_SIGNING_PRIVATE_KEY || process.env.TAURI_SIGNING_PRIVATE_KEY_PATH) return process.env
  const privateKey = localUpdateKeyPath()
  try { await access(privateKey) }
  catch { throw new Error('缺少应用更新签名私钥。请配置 TAURI_SIGNING_PRIVATE_KEY，或按应用更新文档准备本机签名密钥。') }
  return { ...process.env, TAURI_SIGNING_PRIVATE_KEY_PATH: privateKey, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? '' }
}

export async function signer(args, env = process.env) {
  await new Promise((resolve, reject) => {
    const processChild = spawn(process.execPath, ['node_modules/@tauri-apps/cli/tauri.js', 'signer', ...args], {
      env, windowsHide: true, stdio: ['ignore', 'ignore', 'ignore'],
    })
    processChild.once('error', () => reject(new Error('无法启动 Tauri 签名工具')))
    processChild.once('exit', code => code === 0 ? resolve() : reject(new Error(`Tauri 签名失败（退出码 ${code}），请检查私钥与密码配置。`)))
  })
}

export async function publicKey() {
  return (await readFile(updatePublicKeyPath, 'utf8')).trim()
}

export function verifySignedArtifact(bytes, encodedSignature, encodedPublicKey, version, filename) {
  const publicLines = Buffer.from(encodedPublicKey.trim(), 'base64').toString('utf8').trim().split(/\r?\n/)
  const signatureLines = Buffer.from(encodedSignature.trim(), 'base64').toString('utf8').trim().split(/\r?\n/)
  if (publicLines.length !== 2 || signatureLines.length !== 4 || !signatureLines[2].startsWith('trusted comment: ')) throw new Error('更新签名格式无效')
  const keyRecord = Buffer.from(publicLines[1], 'base64'), signatureRecord = Buffer.from(signatureLines[1], 'base64')
  const globalSignature = Buffer.from(signatureLines[3], 'base64')
  if (keyRecord.length !== 42 || keyRecord.subarray(0, 2).toString() !== 'Ed' || signatureRecord.length !== 74 || globalSignature.length !== 64 || !keyRecord.subarray(2, 10).equals(signatureRecord.subarray(2, 10))) throw new Error('更新签名使用的密钥与宿主公钥不一致')
  const algorithm = signatureRecord.subarray(0, 2).toString()
  if (!['Ed', 'ED'].includes(algorithm)) throw new Error('不支持的更新签名算法')
  const key = createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), keyRecord.subarray(10)]), format: 'der', type: 'spki' })
  const signature = signatureRecord.subarray(10), trustedComment = signatureLines[2].slice('trusted comment: '.length)
  const payload = algorithm === 'ED' ? createHash('blake2b512').update(bytes).digest() : bytes
  if (!verify(null, payload, key, signature) || !verify(null, Buffer.concat([signature, Buffer.from(trustedComment)]), key, globalSignature)) throw new Error('更新签名验证失败')
  const fields = trustedComment.split('\t')
  if (!fields.includes(`version:${version}`) || !fields.includes(`file:${filename}`)) throw new Error('签名未绑定正确的应用版本及安装包文件名')
}
