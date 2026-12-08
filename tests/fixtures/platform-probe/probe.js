const element = id => document.getElementById(id);
const groups = { core: [], file: [], http: [], native: [] };
const handles = new Map();
const tasks = new Map();
const lifecycle = [];
const nativeEvents = [];
let httpController;
let nativeController;
let eventUnsubscribe;
let enterCancelledCalls = 0;
let showCancelledCalls = 0;
let nativeIntegrationRunning = false;
let httpIntegrationRunning = false;

function assert(condition, message) { if (!condition) throw new Error(message); }
async function log(name, data) {
  try { await bbar.log.info(JSON.stringify({ test: 'platform-probe', name, data })); }
  catch { element('log-status').textContent = '会话结束或日志写入失败，请从宿主查看已保存记录。'; }
}
function renderResults(group) {
  element(`${group}-results`).replaceChildren(...groups[group].map(result => {
    const row = document.createElement('li');
    row.className = `result ${result.passed ? 'pass' : 'fail'}`;
    const state = document.createElement('strong');
    state.textContent = result.passed ? 'PASS' : 'FAIL';
    const text = document.createElement('span');
    text.textContent = `${result.name}：${result.detail}`;
    row.append(state, text);
    return row;
  }));
}
async function check(group, name, operation) {
  let result;
  try {
    const detail = await operation();
    result = { name, passed: true, detail: typeof detail === 'string' ? detail : JSON.stringify(detail ?? null) };
  } catch (error) {
    result = { name, passed: false, detail: `${error.code || 'NO_CODE'} · ${error.message || String(error)}` };
  }
  groups[group].push(result);
  if (groups[group].length > 25) groups[group].shift();
  renderResults(group);
  await log(name, result);
  return result;
}
async function expectCode(operation, code) {
  try { await operation(); }
  catch (error) {
    assert(error instanceof bbar.BBarError, '错误不是 BBarError');
    assert(error.code === code, `预期 ${code}，实际 ${error.code}`);
    return `${code} · ${error.message}`;
  }
  throw new Error('操作意外成功');
}
async function runCore() {
  element('core').disabled = true;
  groups.core = [];
  await check('core', '宿主能力发现', async () => {
    const result = await bbar.getCapabilities();
    element('capabilities').textContent = JSON.stringify(result, null, 2);
    assert(result.limits.binaryChunkBytes === 262144 && result.limits.binarySaveBytes === 8388608, '二进制限额不符');
    return { hostVersion: result.hostVersion, apiVersion: result.apiVersion, features: result.features };
  });
  await check('core', '未授权的文本文件能力', () => expectCode(() => bbar.files.readText(), 'PERMISSION_DENIED'));
  await check('core', '未授权文件句柄', () => expectCode(() => bbar.files.readBytes('platform-probe-missing'), 'PERMISSION_DENIED'));
  await check('core', '原始二进制超过保存上限', () => expectCode(() => bbar.files.saveBytes(new Uint8Array(8388609)), 'LIMIT_EXCEEDED'));
  await check('core', '取消未触发的初始生命周期订阅', async () => {
    await Promise.resolve();
    assert(enterCancelledCalls === 0 && showCancelledCalls === 0, '取消订阅后仍收到初始事件');
    return '已取消的 onEnter / onShow 均未调用';
  });
  element('summary').textContent = `${groups.core.filter(result => result.passed).length}/${groups.core.length} 核心检查通过`;
  element('core').disabled = false;
}
function renderFiles() {
  element('files').replaceChildren(...[...handles.values()].map(file => {
    const row = document.createElement('div');
    row.className = 'file-row';
    const copy = document.createElement('div');
    const name = document.createElement('strong');
    name.textContent = file.name;
    const meta = document.createElement('small');
    meta.textContent = `${file.mime} · ${file.size} B · ${file.id}`;
    copy.append(name, meta);
    const read = document.createElement('button');
    read.type = 'button';
    read.textContent = '读取一块并验证 EOF';
    read.addEventListener('click', () => buttonAction(read, () => check('file', '读取二进制与 EOF', async () => {
      const bytes = await bbar.files.readBytes(file.id, { offset: 0, length: 262144 });
      const eof = await bbar.files.readBytes(file.id, { offset: file.size, length: 1 });
      assert(bytes instanceof Uint8Array && eof.length === 0, '二进制返回类型或 EOF 不符');
      await expectCode(() => bbar.files.readBytes(file.id, { offset: file.size + 1, length: 1 }), 'INVALID_ARGUMENT');
      return { bytes: bytes.byteLength, eofBytes: eof.byteLength, beyondEofRejected: true };
    })));
    row.append(copy, read);
    return row;
  }));
}
function rememberFiles(files) { for (const file of files) handles.set(file.id, file); renderFiles(); }
async function buttonAction(button, operation) {
  button.disabled = true;
  try { await operation(); }
  finally { button.disabled = false; }
}
function markLifecycle(name) {
  lifecycle.push(`${new Date().toLocaleTimeString()} ${name}`);
  if (lifecycle.length > 30) lifecycle.shift();
  element('lifecycle').textContent = lifecycle.join('\n');
  void log('lifecycle', { event: name });
}
function renderTasks() {
  element('tasks').replaceChildren(...[...tasks.values()].map(task => {
    const row = document.createElement('div');
    row.className = 'task-row';
    const copy = document.createElement('div');
    const name = document.createElement('strong');
    name.textContent = `${task.method} · ${task.state}`;
    const meta = document.createElement('small');
    meta.textContent = `${task.id} · ${task.message || task.error || ''}`;
    const progress = document.createElement('progress');
    progress.max = 1;
    if (task.progress !== null) progress.value = task.progress;
    copy.append(name, meta, progress);
    row.append(copy);
    if (task.state === 'running' || task.state === 'cancelling') {
      const cancel = document.createElement('button');
      cancel.type = 'button';
      cancel.textContent = '取消任务';
      cancel.disabled = nativeIntegrationRunning || task.state === 'cancelling';
      cancel.addEventListener('click', () => buttonAction(cancel, () => check('native', '取消后台任务', async () => { await bbar.native.tasks.cancel(task.id); return { id: task.id, cancelRequested: true }; })));
      row.append(cancel);
    }
    return row;
  }));
}
function rememberTask(task) {
  const previous = tasks.get(task.id);
  if (!previous || task.revision > previous.revision) tasks.set(task.id, task);
}
function subscribeNative() {
  eventUnsubscribe = bbar.native.onEvent(event => {
    nativeEvents.push({ event: event.event, payload: event.payload });
    if (nativeEvents.length > 8) nativeEvents.shift();
    element('native-events').textContent = JSON.stringify(nativeEvents, null, 2);
    if (event.event === 'task') { rememberTask(event.payload); renderTasks(); }
    void log('native event', event);
  });
}
const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
async function deadline(operation, label, ms = 2500) {
  let timer;
  try {
    return await Promise.race([operation, new Promise((_, reject) => {
      timer = setTimeout(() => reject(new bbar.BBarError('TIMEOUT', `${label}超过 ${ms} ms`)), ms);
    })]);
  } finally { clearTimeout(timer); }
}
async function waitFor(condition, label, ms = 2500) {
  const end = performance.now() + ms;
  while (performance.now() < end) {
    const value = await condition();
    if (value) return value;
    await pause(25);
  }
  throw new bbar.BBarError('TIMEOUT', `等待${label}超时`);
}
function disableControls(ids) {
  const previous = ids.map(id => [element(id), element(id).disabled]);
  for (const [button] of previous) button.disabled = true;
  return () => { for (const [button, disabled] of previous) button.disabled = disabled; };
}
function integrationSummary(results, started) {
  return `${results.filter(result => result.passed).length}/${results.length} 集成检查通过 · ${((performance.now() - started) / 1000).toFixed(1)} 秒`;
}
async function runNativeIntegration() {
  if (nativeIntegrationRunning) return;
  if (nativeController) { element('native-integration-status').textContent = '请先完成或取消手动延迟请求。'; return; }
  nativeIntegrationRunning = true;
  const restore = disableControls(['native-integration', 'echo', 'native-delay', 'native-cancel', 'task-start', 'task-list', 'native-error', 'native-crash', 'native-stop', 'event-toggle']);
  renderTasks();
  const started = performance.now();
  const results = [];
  const taskEvents = new Map();
  const ownedTasks = [];
  const customEvents = [];
  const unsubscribe = bbar.native.onEvent(event => {
    if (event.event === 'task') {
      const history = taskEvents.get(event.payload.id) || [];
      history.push(event.payload);
      taskEvents.set(event.payload.id, history);
    } else if (event.event === 'probe') customEvents.push(event.payload);
  });
  const step = async (name, operation) => {
    element('native-integration-status').textContent = `运行中：${name}`;
    results.push(await check('native', name, operation));
  };
  const request = (method, payload = {}) => deadline(bbar.native.request(method, payload), `原生 ${method}`);
  const startTask = async steps => {
    const task = await deadline(bbar.native.tasks.start('count', { steps, intervalMs: 100 }), '启动任务');
    ownedTasks.push(task.id);
    rememberTask(task);
    renderTasks();
    return task;
  };
  const waitTask = (id, state) => waitFor(() => taskEvents.get(id)?.find(task => task.state === state), `任务 ${state}`);
  try {
    await step('集成：自定义原生事件', async () => {
      const marker = `platform-integration-${Date.now()}`;
      await request('emit', { marker });
      await waitFor(() => customEvents.find(event => event.marker === marker), 'probe 事件');
      return { event: 'probe', matched: true };
    });
    await step('集成：并发原生请求只取消一个', async () => {
      const cancelled = new AbortController();
      const surviving = new AbortController();
      const pair = Promise.all([
        expectCode(() => bbar.native.request('delay', { ms: 1200, tag: 'cancelled' }, { signal: cancelled.signal }), 'CANCELLED'),
        bbar.native.request('delay', { ms: 500, tag: 'surviving' }, { signal: surviving.signal }),
      ]);
      const timer = setTimeout(() => cancelled.abort(), 150);
      try {
        const [, result] = await deadline(pair, '并发原生请求');
        assert(result.tag === 'surviving', '另一个请求未正常完成');
        const echo = await request('echo', { afterConcurrentCancel: true });
        assert(echo.afterConcurrentCancel === true, '取消后 echo 失败');
        return { cancelled: 'CANCELLED', surviving: result.tag, echo: true };
      } finally { clearTimeout(timer); cancelled.abort(); surviving.abort(); }
    });
    await step('集成：任务进度与完成结果', async () => {
      const task = await startTask(5);
      const completed = await waitTask(task.id, 'completed');
      const progress = taskEvents.get(task.id).filter(event => event.state === 'running' && event.progress > 0 && event.progress < 1);
      assert(progress.length > 0, '没有收到中间进度');
      assert(completed.progress === 1 && completed.result?.count === 5, '完成进度或 result.count 不符');
      rememberTask(completed); renderTasks();
      return { id: task.id, progressEvents: progress.length, state: completed.state, result: completed.result };
    });
    await step('集成：取消任务等待 cancelled', async () => {
      const task = await startTask(50);
      await waitFor(() => taskEvents.get(task.id)?.find(event => event.state === 'running' && event.progress > 0), '可取消任务进度');
      await deadline(bbar.native.tasks.cancel(task.id), '请求取消任务');
      const terminal = await waitTask(task.id, 'cancelled');
      rememberTask(terminal); renderTasks();
      return { id: task.id, state: terminal.state, revision: terminal.revision };
    });
    await step('集成：原生错误映射', () => expectCode(() => request('error'), 'NATIVE_ERROR'));
    await step('集成：崩溃使任务失败并恢复进程', async () => {
      const task = await startTask(50);
      await waitFor(() => taskEvents.get(task.id)?.find(event => event.state === 'running' && event.progress > 0), '崩溃前任务进度');
      await expectCode(() => request('crash'), 'NATIVE_ERROR');
      const failed = await waitTask(task.id, 'failed');
      assert(typeof failed.error === 'string' && failed.error.length > 0, '失败任务缺少原因');
      const echo = await request('echo', { afterCrash: true });
      assert(echo.afterCrash === true, '崩溃后无法重新启动');
      rememberTask(failed); renderTasks();
      return { id: task.id, state: failed.state, error: failed.error, restarted: true };
    });
    await step('集成：任务 revision 严格递增', async () => {
      assert(ownedTasks.length === 3, '三类任务未全部启动');
      const revisions = ownedTasks.map(id => {
        const history = taskEvents.get(id) || [];
        assert(history.length >= 2, `任务 ${id} 事件不足`);
        let previous = 0;
        for (const event of history) {
          assert(Number.isSafeInteger(event.revision) && event.revision > previous, `任务 ${id} revision 未递增`);
          previous = event.revision;
        }
        return { id, events: history.length, first: history[0].revision, last: previous };
      });
      return { revisions };
    });
  } finally {
    await step('集成：停止原生进程并清理', async () => {
      await deadline(bbar.native.stop(), '停止原生进程', 3500);
      const list = await deadline(bbar.native.tasks.list(), '读取停止后的任务');
      assert(list.length === 0, '停止后仍有原生任务');
      tasks.clear(); renderTasks();
      return { stopped: true, remainingTasks: list.length };
    });
    unsubscribe();
    nativeIntegrationRunning = false;
    restore();
    renderTasks();
    element('native-integration-status').textContent = integrationSummary(results, started);
  }
}
async function httpMetrics() {
  const response = await bbar.http.request('http://127.0.0.1:53329/metrics', { timeoutMs: 2000 });
  assert(response.status === 200, '测试服务 /metrics 不可用');
  return JSON.parse(response.body);
}
async function runHttpIntegration() {
  if (httpIntegrationRunning) return;
  if (httpController) { element('http-integration-status').textContent = '请先完成或取消手动 HTTP 请求。'; return; }
  httpIntegrationRunning = true;
  const restore = disableControls(['http-integration', 'http-start', 'http-cancel', 'http-preabort']);
  const started = performance.now();
  const results = [];
  const step = async (name, operation) => {
    element('http-integration-status').textContent = `运行中：${name}`;
    results.push(await check('http', name, operation));
  };
  try {
    await step('集成：并发 HTTP 只取消一个', async () => {
      const before = await httpMetrics();
      const cancelled = new AbortController();
      const surviving = new AbortController();
      const pair = Promise.allSettled([
        expectCode(() => bbar.http.request('http://127.0.0.1:53329/slow', { signal: cancelled.signal, timeoutMs: 8000 }), 'CANCELLED'),
        bbar.http.request('http://127.0.0.1:53329/slow', { signal: surviving.signal, timeoutMs: 8000 }),
      ]);
      try {
        await waitFor(async () => (await httpMetrics()).slowStarted >= before.slowStarted + 2, '两个 HTTP 请求到达服务', 2000);
        cancelled.abort();
        const outcomes = await deadline(pair, '并发 HTTP 请求', 6500);
        for (const outcome of outcomes) if (outcome.status === 'rejected') throw outcome.reason;
        const response = outcomes[1].value;
        assert(response.status === 200 && JSON.parse(response.body).completed === true, '未取消的请求没有正常返回 200');
        const after = await httpMetrics();
        const counts = { started: after.slowStarted - before.slowStarted, cancelled: after.slowCancelled - before.slowCancelled, completed: after.slowCompleted - before.slowCompleted };
        assert(counts.started === 2 && counts.cancelled === 1 && counts.completed === 1, '服务端请求计数与取消隔离不符');
        return { cancelledCode: 'CANCELLED', survivingStatus: response.status, server: counts };
      } finally { cancelled.abort(); surviving.abort(); }
    });
    await step('集成：预取消不会到达 HTTP 服务', async () => {
      const before = await httpMetrics();
      const controller = new AbortController();
      controller.abort();
      await expectCode(() => bbar.http.request('http://127.0.0.1:53329/slow', { signal: controller.signal }), 'CANCELLED');
      await pause(75);
      const after = await httpMetrics();
      assert(after.slowStarted === before.slowStarted, '预取消仍向服务发送请求');
      return { code: 'CANCELLED', serverRequests: after.slowStarted - before.slowStarted };
    });
  } finally {
    httpIntegrationRunning = false;
    restore();
    element('http-integration-status').textContent = integrationSummary(results, started);
  }
}
bbar.onEnter(() => enterCancelledCalls++)();
bbar.onShow(() => showCancelledCalls++)();
bbar.onEnter(context => {
  element('input-context').textContent = JSON.stringify({ code: context.code, type: context.type, visible: context.visible, ...(context.type === 'text' ? { textLength: context.payload.length } : { files: context.type === 'files' ? context.payload : [context.payload] }) }, null, 2);
  if (context.type === 'files') rememberFiles(context.payload);
  if (context.type === 'image') rememberFiles([context.payload]);
  markLifecycle('onEnter');
});
bbar.onShow(() => markLifecycle('onShow'));
bbar.onHide(() => markLifecycle('onHide'));
bbar.onLeave(() => markLifecycle('onLeave'));
subscribeNative();
element('core').addEventListener('click', runCore);
element('native-integration').addEventListener('click', runNativeIntegration);
element('http-integration').addEventListener('click', runHttpIntegration);
element('pick').addEventListener('click', () => buttonAction(element('pick'), () => check('file', '选择二进制文件', async () => { const files = await bbar.files.pick({ multiple: true }); if (files) rememberFiles(files); return files === null ? '取消正常返回 null' : { selected: files.length }; })));
element('save').addEventListener('click', () => buttonAction(element('save'), () => check('file', '保存固定二进制样本', async () => { const data = Uint8Array.from({ length: 300000 }, (_, index) => index % 256); const saved = await bbar.files.saveBytes(data, { suggestedName: 'platform-probe.bin' }); return saved === null ? '取消正常返回 null' : { saved: true, bytes: data.length }; })));
element('save-boundary').addEventListener('click', () => buttonAction(element('save-boundary'), () => check('file', '保存 8 MiB 边界样本', async () => { const data = Uint8Array.from({ length: 8388608 }, (_, index) => index % 256); const saved = await bbar.files.saveBytes(data, { suggestedName: 'platform-boundary.bin' }); return saved === null ? '取消正常返回 null' : { saved: true, bytes: data.length }; })));
element('release-all').addEventListener('click', () => buttonAction(element('release-all'), () => check('file', '释放会话文件句柄', async () => {
  let count = 0;
  for (const id of [...handles.keys()]) { await bbar.files.release(id); handles.delete(id); count++; }
  renderFiles();
  return { released: count };
})));
element('http-start').addEventListener('click', async () => {
  element('http-start').disabled = true;
  element('http-cancel').disabled = false;
  httpController = new AbortController();
  const controller = httpController;
  await check('http', 'HTTP 长请求结果', async () => {
    try { const response = await bbar.http.request('http://127.0.0.1:53329/slow', { signal: controller.signal }); return { status: response.status }; }
    catch (error) { if (controller.signal.aborted) { assert(error.code === 'CANCELLED', '取消未返回 CANCELLED'); return 'CANCELLED · 单个 HTTP 请求已取消'; } throw error; }
  });
  httpController = undefined;
  element('http-start').disabled = false;
  element('http-cancel').disabled = true;
});
element('http-cancel').addEventListener('click', () => httpController?.abort());
element('http-preabort').addEventListener('click', () => check('http', '预先取消不会发送 HTTP 请求', async () => { const controller = new AbortController(); controller.abort(); return expectCode(() => bbar.http.request('http://127.0.0.1:53329/slow', { signal: controller.signal }), 'CANCELLED'); }));
element('hide').addEventListener('click', () => check('core', '隐藏窗口', () => bbar.hide()));
element('back').addEventListener('click', () => check('core', '返回首页', () => bbar.back()));
element('echo').addEventListener('click', () => check('native', '原生固定数据回显', async () => ({ result: await bbar.native.request('echo', { test: 'platform-probe' }) })));
element('native-delay').addEventListener('click', async () => {
  element('native-delay').disabled = true;
  element('native-cancel').disabled = false;
  nativeController = new AbortController();
  const controller = nativeController;
  await check('native', '原生单请求取消', async () => {
    try { return await bbar.native.request('delay', { ms: 5000 }, { signal: controller.signal }); }
    catch (error) {
      if (!controller.signal.aborted) throw error;
      assert(error.code === 'CANCELLED', '取消未返回 CANCELLED');
      await bbar.native.request('echo', { afterCancel: true });
      return 'CANCELLED · 后续 echo 成功，原生进程仍可使用';
    }
  });
  nativeController = undefined;
  element('native-delay').disabled = false;
  element('native-cancel').disabled = true;
});
element('native-cancel').addEventListener('click', () => nativeController?.abort());
element('task-start').addEventListener('click', () => check('native', '启动后台计数任务', async () => { const task = await bbar.native.tasks.start('count', { steps: 5 }); rememberTask(task); renderTasks(); return { id: task.id, state: task.state }; }));
element('task-list').addEventListener('click', () => check('native', '恢复后台任务列表', async () => { const list = await bbar.native.tasks.list(); for (const task of list) rememberTask(task); renderTasks(); return { tasks: list.length }; }));
element('native-error').addEventListener('click', () => check('native', '原生错误映射', () => expectCode(() => bbar.native.request('error'), 'NATIVE_ERROR')));
element('native-crash').addEventListener('click', () => check('native', '原生异常退出', () => expectCode(() => bbar.native.request('crash'), 'NATIVE_ERROR')));
element('native-stop').addEventListener('click', () => check('native', '停止整个原生进程', async () => { await bbar.native.stop(); tasks.clear(); renderTasks(); return '原生进程已停止'; }));
element('event-toggle').addEventListener('click', () => {
  if (eventUnsubscribe) { eventUnsubscribe(); eventUnsubscribe = undefined; element('event-toggle').textContent = '重新订阅事件'; }
  else { subscribeNative(); element('event-toggle').textContent = '停止订阅事件'; }
});
runCore();
