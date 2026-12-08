const probe = window.windowProbe = { identity: Array.from(crypto.getRandomValues(new Uint32Array(4))).join('-'), entered: 0, left: 0, shown: 0, hidden: 0, inputs: [], selections: [], handles: [] };
const render = () => { document.querySelector('#events').textContent = JSON.stringify(probe, null, 2); };
document.querySelector('#identity').textContent = probe.identity;
bbar.onEnter(context => { probe.entered++; probe.initial = context; render(); });
bbar.onLeave(() => { probe.left++; });
bbar.onShow(() => { probe.shown++; render(); });
bbar.onHide(() => { probe.hidden++; render(); });
bbar.onSubInputChange(value => { probe.inputs.push(value); render(); });
bbar.onInput(context => { probe.selections.push(context); probe.handles.push(...(context.type === 'image' ? [context.payload] : context.payload)); render(); });
