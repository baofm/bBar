const element = id => document.getElementById(id);
const invoke = (command, args) => window.__TAURI_INTERNALS__.invoke(command, args);
const origin = 'http://127.0.0.1:53329';
const ungrantedOrigin = 'http://127.0.0.1:53330';
const textSample = 'bBar foundation text sample\n中文 UTF-8 往返验收\n';
const clipboardSample = 'bBar foundation clipboard sample';
const filters = [{ name: 'UTF-8 文本', extensions: ['txt', 'md', 'json'] }];
const groups = { negative: [], http: [], manual: [] };
let negativeBusy = false;
let httpBusy = false;
let fileBusy = false;

function errorText(error) { return error instanceof Error ? error.message : String(error); }
function assert(condition, message) { if (!condition) throw new Error(message); }
function byteLength(text) { return new TextEncoder().encode(text).length; }
async function logResult(result) {
  try { await bbar.log[result.state === 'fail' ? 'error' : 'info'](JSON.stringify({ test: 'foundation-probe', ...result })); }
  catch { element('log-status').textContent = '部分验收日志未能写入，请确认插件会话仍有效。'; }
}
function render(group) {
  const rows = groups[group].map(result => {
    const row = document.createElement('li');
    row.className = `result ${result.state}`;
    const state = document.createElement('span');
    state.className = 'result-state';
    state.textContent = { pass: 'PASS', fail: 'FAIL', cancelled: '取消' }[result.state];
    const copy = document.createElement('div');
    const name = document.createElement('div');
    name.className = 'result-name';
    name.textContent = result.name;
    const detail = document.createElement('div');
    detail.className = 'result-detail';
    detail.textContent = result.detail;
    copy.append(name, detail);
    row.append(state, copy);
    return row;
  });
  element(`${group}-results`).replaceChildren(...rows);
  if (group !== 'manual') {
    const results = groups[group];
    const failed = results.filter(result => result.state === 'fail').length;
    element(`${group}-summary`).textContent = `${results.length - failed}/${results.length} 通过${failed ? `，${failed} 项待检查` : ''}`;
  }
}
async function check(group, name, operation, redactError = false) {
  let result;
  try {
    const detail = await operation();
    result = { name, state: detail === null ? 'cancelled' : 'pass', detail: detail === null ? '宿主正常返回 null，未执行文件读写。' : typeof detail === 'string' ? detail : JSON.stringify(detail) };
  } catch (error) {
    result = { name, state: 'fail', detail: redactError ? '宿主拒绝或操作失败，请使用固定测试数据重试；未记录原始错误或用户内容。' : errorText(error).slice(0, 500) };
  }
  groups[group].push(result);
  if (group === 'manual' && groups[group].length > 20) groups[group].shift();
  render(group);
  await logResult(result);
}
async function expectRejected(operation, expected) {
  try { await operation(); }
  catch (error) {
    const message = errorText(error);
    assert(expected.test(message), `虽然调用失败，但原因不符合预期：${message}`);
    return '宿主按预期拒绝';
  }
  throw new Error('调用意外成功');
}
async function runNegative() {
  if (negativeBusy) return;
  negativeBusy = true;
  element('run-negative').disabled = true;
  groups.negative = [];
  render('negative');
  try {
    await check('negative', '未声明的 HTTP origin 被拒绝', () => expectRejected(
      () => bbar.http.request(`${ungrantedOrigin}/ok`), /权限|未获准|未授权|未声明|origin|来源/i));
    await check('negative', 'file: 协议被拒绝', () => expectRejected(
      () => bbar.http.request('file:///C:/bbar-foundation-fixture.txt'), /协议|https?|scheme/i));
    await check('negative', '未知 SDK 方法被拒绝', () => expectRejected(
      () => invoke('plugin_request', { method: 'foundation.unknown', payload: {} }), /未知|不支持|unknown|unsupported/i));
    await check('negative', '伪造 pluginId 不能切换存储身份', async () => {
      const key = 'foundation-identity-probe';
      const marker = `own-session-${Date.now()}`;
      await bbar.storage.remove(key);
      try {
        try {
          await invoke('plugin_request', { method: 'storage.set', pluginId: 'test.bbar.forged-probe', payload: { pluginId: 'test.bbar.forged-probe', key, value: marker } });
        } catch (error) {
          assert(/权限|身份|未知|不允许|unknown|invalid/i.test(errorText(error)), '伪造身份调用失败原因不明确');
          return '伪造身份字段被宿主拒绝';
        }
        assert(await bbar.storage.get(key) === marker, '写入未被限定到实际插件自身');
        return '伪造字段未改变实际 WebView 的存储身份';
      } finally { await bbar.storage.remove(key); }
    });
    await check('negative', '伪造 pluginId 不能获得 HTTP 来源授权', () => expectRejected(
      () => invoke('plugin_request', { method: 'http.request', payload: { pluginId: 'test.bbar.forged-probe', url: `${ungrantedOrigin}/ok`, options: {} } }), /权限|未获准|未授权|未声明|origin|来源|unknown field/i));
    await check('negative', '宿主快照 API 被拒绝', () => expectRejected(
      () => invoke('get_snapshot'), /主界面|宿主|权限|允许|禁止|denied|not allowed|ACL/i));
    await check('negative', '宿主插件详情 API 被拒绝', () => expectRejected(
      () => invoke('get_plugin_details', { id: 'test.bbar.foundation-probe' }), /主界面|宿主|权限|允许|禁止|denied|not allowed|ACL/i));
    await check('negative', '未声明的原生程序能力被拒绝', () => expectRejected(
      () => bbar.native.request('status'), /权限|未获准|未授权|允许|denied/i));
    await check('negative', '未声明的直接打开文件能力被拒绝', () => expectRejected(
      () => bbar.files.open('C:/bbar-foundation-fixture-does-not-exist.txt'), /权限|未获准|未授权|允许|denied/i));
    await check('negative', 'HTTP 未知 options 字段被拒绝', () => expectRejected(
      () => bbar.http.request(`${origin}/ok`, { unexpected: true }), /字段|unknown|unexpected|option/i));
    await check('negative', '不支持的 HTTP 方法被拒绝', () => expectRejected(
      () => bbar.http.request(`${origin}/ok`, { method: 'TRACE' }), /方法|method|不支持|unknown variant/i));
    await check('negative', '超出范围的 HTTP 超时值被拒绝', () => expectRejected(
      () => bbar.http.request(`${origin}/ok`, { timeoutMs: 999 }), /超时|timeout|1000|60000/i));
  } finally {
    negativeBusy = false;
    element('run-negative').disabled = false;
  }
}
async function runHttp() {
  if (httpBusy) return;
  httpBusy = true;
  element('run-http').disabled = true;
  groups.http = [];
  render('http');
  try {
    await check('http', 'GET /ok 返回固定测试 JSON', async () => {
      const response = await bbar.http.request(`${origin}/ok`);
      assert(response.status === 200, `预期状态 200，实际 ${response.status}`);
      const body = JSON.parse(response.body);
      assert(body.ok === true && body.source === 'foundation-probe', '固定响应内容不一致');
      assert(typeof response.headers === 'object', '响应 headers 类型不符');
      return { status: response.status, fixedResponseMatches: true };
    });
    await check('http', 'POST /ok 发送固定文本', async () => {
      const body = 'foundation-probe-fixed-post';
      const response = await bbar.http.request(`${origin}/ok`, { method: 'POST', headers: { 'content-type': 'text/plain; charset=utf-8', 'x-bbar-probe': 'foundation' }, body });
      assert(response.status === 200, `预期状态 200，实际 ${response.status}`);
      assert(response.body.includes(body), '响应未包含固定 POST 测试文本');
      return { status: response.status, fixedBodyEchoed: true };
    });
    await check('http', '/status 的 418 作为正常响应返回', async () => {
      const response = await bbar.http.request(`${origin}/status`);
      assert(response.status === 418, `预期状态 418，实际 ${response.status}`);
      return { status: response.status, responseReceived: true };
    });
    await check('http', '/slow 在 1 秒超时后拒绝', () => expectRejected(
      () => bbar.http.request(`${origin}/slow`, { timeoutMs: 1000 }), /超时|timed?\s*out|timeout/i));
    await check('http', '带长度声明的大响应被拒绝', () => expectRejected(
      () => bbar.http.request(`${origin}/large`), /512|响应.*(大|限)|body.*(large|limit)|size/i));
    await check('http', '无长度声明的流式大响应被拒绝', () => expectRejected(
      () => bbar.http.request(`${origin}/stream-large`), /512|响应.*(大|限)|body.*(large|limit)|size/i));
    await check('http', '/redirect 保留 302，不跳往未授权来源', async () => {
      const response = await bbar.http.request(`${origin}/redirect`);
      assert(response.status === 302, `预期保留 302，实际 ${response.status}`);
      const location = Object.entries(response.headers).find(([name]) => name.toLowerCase() === 'location')?.[1];
      assert(location?.startsWith(`${ungrantedOrigin}/`), 'Location 未指向未授权的测试端口');
      return { status: response.status, redirectFollowed: false };
    });
  } finally {
    httpBusy = false;
    element('run-http').disabled = false;
  }
}
async function fileCheck(name, operation) {
  if (fileBusy) return;
  fileBusy = true;
  element('import-text').disabled = true;
  element('export-text').disabled = true;
  try { await check('manual', name, operation, true); }
  finally {
    fileBusy = false;
    element('import-text').disabled = false;
    element('export-text').disabled = false;
  }
}
element('run-negative').addEventListener('click', runNegative);
element('run-http').addEventListener('click', runHttp);
element('debug-breakpoint').addEventListener('click', () => {
  debugger;
  element('debug-result').textContent = '断点已继续，请确认宿主仍在运行此插件，再结束调试。';
  void logResult({ name: '本地调试断点', state: 'pass', detail: '断点处理程序已继续；暂停时长与故障监测结果需实机确认。' });
});
element('import-text').addEventListener('click', () => fileCheck('导入 UTF-8 测试文本', async () => {
  const file = await bbar.files.readText({ filters });
  if (file === null) return null;
  assert(typeof file.name === 'string' && typeof file.text === 'string', 'TextFile 结构不符');
  return { bytes: byteLength(file.text), containsBom: file.text.startsWith('\uFEFF'), fixedSampleMatches: file.text.replace(/^\uFEFF/, '') === textSample };
}));
element('export-text').addEventListener('click', () => fileCheck('导出固定 UTF-8 测试文本', async () => {
  const result = await bbar.files.saveText(textSample, { filters, suggestedName: 'bbar-foundation-probe.txt' });
  if (result === null) return null;
  assert(typeof result.name === 'string', '保存结果结构不符');
  return { saved: true, fixedSampleBytes: byteLength(textSample) };
}));
element('read-clipboard').addEventListener('click', async () => {
  element('read-clipboard').disabled = true;
  try {
    await check('manual', '读取剪贴板文本', async () => {
      const text = await bbar.clipboard.readText();
      assert(typeof text === 'string', '剪贴板结果不是文本');
      return { bytes: byteLength(text), fixedSampleMatches: text === clipboardSample };
    }, true);
  } finally { element('read-clipboard').disabled = false; }
});
element('long-request').addEventListener('click', async () => {
  element('long-request').disabled = true;
  element('long-request-hint').textContent = '已发起 /slow，请在 5 秒内返回首页；测试服务应观察到连接取消。';
  await logResult({ name: '退出取消长请求', state: 'pending', detail: '即将发起固定 /slow；请在服务侧确认页面关闭后取消。' });
  await check('manual', '长请求（留在页面时应约 5 秒返回）', async () => {
    const response = await bbar.http.request(`${origin}/slow`, { timeoutMs: 60000 });
    return { status: response.status, pageStillOpen: true };
  });
  element('long-request').disabled = false;
  element('long-request-hint').textContent = '请求已结束。再次发起后立即返回首页，可重新验证退出取消。';
});
runNegative();
