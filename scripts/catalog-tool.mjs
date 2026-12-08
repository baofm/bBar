import { createHash, generateKeyPairSync, createPrivateKey, createPublicKey, sign } from 'node:crypto';
import { readFile, writeFile, mkdir, stat } from 'node:fs/promises';
import { createReadStream } from 'node:fs';
import { createServer } from 'node:http';
import { resolve, dirname, join, extname, sep } from 'node:path';
import { parseArgs } from 'node:util';

const { positionals, values } = parseArgs({ allowPositionals: true, options: {
  out: { type: 'string' }, key: { type: 'string' }, input: { type: 'string' }, root: { type: 'string' }, port: { type: 'string', default: '8787' },
} });
const command = positionals[0];
if (command === 'keygen') {
  if (!values.out) throw new Error('keygen --out <private-directory>');
  const root = resolve(values.out); await mkdir(root, { recursive: true });
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  await writeFile(join(root, 'private.pem'), privateKey.export({ type: 'pkcs8', format: 'pem' }), { flag: 'wx', mode: 0o600 });
  await writeFile(join(root, 'public.txt'), publicKey.export({ type: 'spki', format: 'der' }).subarray(-32).toString('base64') + '\n', { flag: 'wx' });
  console.log('密钥已写入指定目录；private.pem 只供签名，public.txt 用于添加目录源。');
} else if (command === 'sign') {
  if (!values.input || !values.key || !values.out) throw new Error('sign --input <entries.json> --key <private.pem> --out <catalog.json>');
  const input = resolve(values.input);
  const source = JSON.parse(await readFile(input, 'utf8'));
  if (!Array.isArray(source)) throw new Error('输入应为插件数组');
  const key = createPrivateKey(await readFile(values.key));
  if (key.asymmetricKeyType !== 'ed25519') throw new Error('需要 Ed25519 私钥');
  const entries = [];
  const identities = new Set();
  for (const item of source) {
    const identity = item.id + ':' + item.version;
    if (identities.has(identity)) throw new Error('重复 ID/版本：' + identity);
    identities.add(identity);
    const url = new URL(item.url);
    if (!(url.protocol === 'https:' || url.protocol === 'http:' && ['127.0.0.1','localhost','[::1]'].includes(url.hostname)) || url.username || url.password) throw new Error('远程包需要 HTTPS');
    const bytes = await readFile(resolve(dirname(input), item.path));
    const sha256 = createHash('sha256').update(bytes).digest('hex');
    const entry = { id: item.id, name: item.name, version: item.version, description: item.description ?? '', publisher: item.publisher, url: url.href, sha256, signature: sign(null, Buffer.from(sha256), key).toString('base64'), engines: item.engines };
    for (const name of ['id','name','version','publisher','engines']) if (typeof entry[name] !== 'string' || !entry[name]) throw new Error('缺少 ' + name);
    entries.push(entry);
  }
  // Property order is the canonical schema-1 catalog representation shared with Rust.
  const catalog = { entries, signature: sign(null, Buffer.from(JSON.stringify(entries)), key).toString('base64') };
  await writeFile(values.out, JSON.stringify(catalog, null, 2) + '\n');
  console.log(JSON.stringify({ catalog: resolve(values.out), entries: entries.length, publicKey: createPublicKey(key).export({ type: 'spki', format: 'der' }).subarray(-32).toString('base64') }));
} else if (command === 'serve') {
  if (!values.root) throw new Error('serve --root <public-directory> [--port 8787]');
  const root = resolve(values.root);
  const server = createServer(async (request, response) => {
    try {
      if (request.method !== 'GET' && request.method !== 'HEAD') { response.writeHead(405); response.end(); return; }
      const name = decodeURIComponent(new URL(request.url, 'http://localhost').pathname);
      const file = resolve(root, '.' + name);
      if (!file.startsWith(root + sep) || !['.json','.bbar','.zip'].includes(extname(file))) { response.writeHead(403); response.end(); return; }
      const info = await stat(file);
      if (!info.isFile()) { response.writeHead(404); response.end(); return; }
      response.writeHead(200, { 'Content-Length': info.size, 'Content-Type': extname(file) === '.json' ? 'application/json' : 'application/octet-stream', 'Cache-Control': 'no-store' });
      if (request.method === 'HEAD') response.end(); else createReadStream(file).pipe(response);
    } catch { response.writeHead(404); response.end(); }
  });
  server.listen(Number(values.port), '127.0.0.1', () => console.log('本地目录服务：http://127.0.0.1:' + server.address().port + '/catalog.json'));
} else {
  throw new Error('用法：catalog-tool.mjs keygen|sign|serve；密钥目录与公开目录应分别指定。');
}
