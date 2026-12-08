import { createHash } from 'node:crypto'
import { readFile, writeFile, mkdir } from 'node:fs/promises'
import { basename, dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'
import { publicKey, signer, signingEnvironment, verifySignedArtifact } from './lib/update-signing.mjs'
import { updateTarget } from './lib/update-targets.mjs'

export async function signAppUpdate(installer, version, directory = dirname(installer), platform = 'win32', arch = 'x64') {
  const { filename, target } = updateTarget(platform, arch, version)
  if (basename(installer) !== filename) throw new Error(`更新安装包文件名必须为 ${filename}`)
  const key = await publicKey()
  await signer(['sign', '--app-version', version, installer], await signingEnvironment())
  const signaturePath = `${installer}.sig`, signature = (await readFile(signaturePath, 'utf8')).trim()
  const bytes = await readFile(installer)
  verifySignedArtifact(bytes, signature, key, version, filename)
  const artifact = {
    version, target, filename, signatureFile: `${filename}.sig`,
    bytes: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex'),
    publicKeySha256: createHash('sha256').update(key).digest('hex'),
  }
  await mkdir(directory, { recursive: true })
  const manifest = resolve(directory, 'updater-artifact.json')
  await writeFile(manifest, `${JSON.stringify(artifact, null, 2)}\n`)
  return { ...artifact, signaturePath, manifest }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({ options: { installer: { type: 'string' }, version: { type: 'string' }, out: { type: 'string' } } })
  if (!values.installer) throw new Error('需要 --installer 指定 NSIS 安装包')
  const version = values.version || JSON.parse(await readFile('package.json', 'utf8')).version
  const artifact = await signAppUpdate(resolve(values.installer), version, values.out)
  console.log(`已签名并验证 ${artifact.filename}；发布时同时上传安装包及对应 .sig。`)
}
