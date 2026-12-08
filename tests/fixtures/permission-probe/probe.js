(async () => {
  const results = [];
  const invoke = window.__TAURI_INTERNALS__.invoke;
  const check = async (name, run) => {
    try {
      await run();
      results.push({ name, passed: true });
    } catch (error) {
      results.push({ name, passed: false, error: String(error) });
    }
  };
  const expectDenied = async (operation, expected) => {
    try { await operation(); }
    catch (error) {
      if (expected && !expected.test(String(error))) throw error;
      return;
    }
    throw new Error('越权操作意外成功');
  };
  await check('已授权的插件存储可读写', async () => {
    await bbar.storage.set('probe', { isolated: true });
    const value = await bbar.storage.get('probe');
    if (value?.isolated !== true) throw new Error('存储结果不一致');
  });
  await check('伪造 pluginId 仍被限定到自身存储', async () => {
    await invoke('plugin_request', {
      method: 'storage.set',
      payload: { pluginId: 'test.bbar.foreign-plugin', key: 'identity-probe', value: 'own-namespace' },
    });
    if (await bbar.storage.get('identity-probe') !== 'own-namespace') {
      throw new Error('写入未使用实际 WebView 身份');
    }
  });
  await check('主界面 API 被拒绝', () => expectDenied(() => invoke('get_snapshot')));
  await check('未授权的剪贴板写入被拒绝', () =>
    expectDenied(() => bbar.clipboard.writeText('permission-probe')));
  await check('未授权的剪贴板读取被拒绝', () =>
    expectDenied(() => bbar.clipboard.readText(), /未获准|权限/));
  await check('未授权的文本导入被拒绝且不打开对话框', () =>
    expectDenied(() => bbar.files.readText(), /未获准|权限/));
  await check('未授权的文本导出被拒绝且不打开对话框', () =>
    expectDenied(() => bbar.files.saveText('permission-probe'), /未获准|权限/));
  await check('未授权的 HTTP 请求在连接前被拒绝', () =>
    expectDenied(() => bbar.http.request('http://127.0.0.1:53329/ok'), /未获准|权限/));
  await check('未授权的原生程序调用被拒绝', () =>
    expectDenied(() => bbar.native.request('status'), /未获准|权限/));
  await check('开启开发调试的管理接口被拒绝', () =>
    expectDenied(() => invoke('set_plugin_debugging', { id: 'test.bbar.foreign-plugin', enabled: true }), /not allowed|ACL|主界面/));
  await check('停止其他插件原生程序的管理接口被拒绝', () =>
    expectDenied(() => invoke('stop_plugin_native', { id: 'test.bbar.foreign-plugin' }), /not allowed|ACL|主界面/));
  await check('未知 SDK 方法被拒绝', () =>
    expectDenied(() => invoke('plugin_request', { method: 'fs.read', payload: {} })));
  await check('跨插件资源请求被 CSP 拒绝', () =>
    expectDenied(() => fetch('http://bbar-plugin.another-session/index.html')));
  const passed = results.filter(result => result.passed).length;
  document.getElementById('results').textContent = `${passed}/${results.length} 通过\n\n` +
    results.map(result => `${result.passed ? 'PASS' : 'FAIL'}  ${result.name}${result.error ? `：${result.error}` : ''}`).join('\n');
  await bbar.log.info(JSON.stringify({ test: 'permission-probe', results }));
})();
