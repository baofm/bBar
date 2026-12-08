const buildLabel = 'revision-one';
const state = document.querySelector('#state');
const result = document.querySelector('#result');
let entered;
async function render() {
  state.textContent = JSON.stringify({ build: buildLabel, code: entered.code, payload: entered.payload, saved: await bbar.storage.get('saved'), inputEvents: await bbar.storage.get('input-events') || 0 }, null, 2);
}
bbar.onEnter(async context => { entered = context; await render(); console.info('probe entered', buildLabel, context.code); });
bbar.onSubInputChange(async value => {
  await bbar.storage.set('input-events', (await bbar.storage.get('input-events') || 0) + 1);
  result.textContent = `子输入：${value}`;
});
document.querySelector('#circular').onclick = () => {
  const circular = Object.create(null); circular.self = circular;
  console.log(circular);
  result.textContent = '特殊对象日志未中断代码';
};
document.querySelector('#save').onclick = async () => { await bbar.storage.set('saved', 'persisted-through-reload'); await render(); };
document.querySelector('#logs').onclick = () => { console.info('probe info', { build: buildLabel }); console.warn('probe warning'); console.error('probe error'); };
document.querySelector('#error').onclick = () => { throw new Error('probe uncaught error'); };
document.querySelector('#reject').onclick = () => { Promise.reject(new Error('probe unhandled rejection')); };
document.querySelector('#input').onclick = async () => { await bbar.setSubInput('SDK 设置的输入'); result.textContent = '顶部输入已设置'; };
document.querySelector('#permission').onclick = async () => {
  const commands = ['get_plugin_details', 'get_plugin_logs', 'clear_plugin_logs', 'inspect_development_plugin', 'reload_plugin'];
  let denied = 0;
  for (const command of commands) {
    try { await window.__TAURI_INTERNALS__.invoke(command, { id: 'test.development-probe' }); }
    catch { denied++; }
  }
  result.textContent = `管理接口隔离：${denied}/${commands.length} 被拒绝`;
  await bbar.log.info(result.textContent);
};
