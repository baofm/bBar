window.probe = { initialized: 0, entries: [], selections: [], searches: [], cancelled: 0, schedules: [] };
bbar.onReady(async () => { await new Promise(resolve => setTimeout(resolve, 80)); probe.initialized++; });
bbar.onEnter(context => { probe.entries.push(context); document.querySelector('#state').textContent = JSON.stringify(context, null, 2); });
bbar.onSearch(async ({ query, signal }) => {
  probe.searches.push(query);
  if (query.endsWith('slow')) await new Promise((resolve, reject) => { const timer = setTimeout(resolve, 1800); signal.addEventListener('abort', () => { clearTimeout(timer); probe.cancelled++; reject(new Error('cancelled')); }, { once: true }); });
  return [{ id: 'stable', title: query + ' result', subtitle: '动态结果', data: { query }, open: false }];
});
bbar.onSearchSelect(event => { probe.selections.push(event.result); });
bbar.onSchedule(async ({ id, signal }) => {
  probe.schedules.push(id);
  if (id === 'long') await new Promise((resolve, reject) => { const timer = setTimeout(resolve, 120000); signal.addEventListener('abort', () => { clearTimeout(timer); reject(new Error('cancelled')); }, { once: true }); });
  await bbar.storage.set('schedule:' + id, Date.now());
});
bbar.tools.onCall(async ({ name, arguments: args, signal, reportProgress }) => {
  if (name === 'wait') await new Promise((resolve, reject) => { const timer = setTimeout(resolve, 120000); signal.addEventListener('abort', () => { clearTimeout(timer); reject(new Error('cancelled')); }, { once: true }); });
  await reportProgress?.({ progress: 1, total: 1, message: '完成' });
  return { echoed: args.text ?? '', initialized: probe.initialized };
});
