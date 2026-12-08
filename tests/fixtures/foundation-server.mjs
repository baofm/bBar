// Local-only HTTP fixture for tests/fixtures/foundation-probe. Stop with Ctrl+C.
import http from 'node:http';

const metrics = { slowStarted: 0, slowCancelled: 0, slowCompleted: 0, ungrantedRequests: 0 };
const server = http.createServer(async (request, response) => {
  const path = new URL(request.url, 'http://127.0.0.1').pathname;
  const json = (status, value) => {
    response.writeHead(status, { 'content-type': 'application/json; charset=utf-8' });
    response.end(JSON.stringify(value));
  };
  if (path === '/ok') {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    json(200, { ok: true, source: 'foundation-probe', body: Buffer.concat(chunks).toString('utf8') });
  } else if (path === '/status') json(418, { expected: true });
  else if (path === '/metrics') json(200, metrics);
  else if (path === '/redirect') {
    response.writeHead(302, { location: 'http://127.0.0.1:53330/should-not-arrive' });
    response.end();
  } else if (path === '/large' || path === '/stream-large') {
    const data = Buffer.alloc(512 * 1024 + 1, 'x');
    response.writeHead(200, { 'content-type': 'text/plain', ...(path === '/large' ? { 'content-length': data.length } : {}) });
    response.write(data);
    response.end();
  } else if (path === '/slow') {
    metrics.slowStarted++;
    const timer = setTimeout(() => {
      metrics.slowCompleted++;
      json(200, { completed: true });
    }, 5000);
    response.on('close', () => {
      clearTimeout(timer);
      if (!response.writableFinished) metrics.slowCancelled++;
    });
  } else json(404, { missing: true });
});
const ungranted = http.createServer((_, response) => {
  metrics.ungrantedRequests++;
  response.end('unexpected access');
});
for (const [instance, port] of [[server, 53329], [ungranted, 53330]]) {
  instance.on('error', error => { console.error(error.message); process.exitCode = 1; server.close(); ungranted.close(); });
  instance.listen(port, '127.0.0.1', () => console.log(`Foundation fixture listening on 127.0.0.1:${port}`));
}
process.on('SIGINT', () => { server.closeAllConnections(); ungranted.closeAllConnections(); server.close(); ungranted.close(); });
