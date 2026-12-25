(() => {
  addEventListener('keydown', event => {
    if (window.__BBAR_SYSTEM_SETTINGS__ && (event.defaultPrevented || document.activeElement?.matches('[data-shortcut-recorder]') || document.querySelector('dialog[open]'))) return;
    if (event.isComposing || event.repeat || window.__BBAR_WINDOW_TYPE__ !== 'main') return;
    const key = event.code === 'Space' ? 'Space' : event.code.startsWith('Key') ? event.code.slice(3) : event.code.startsWith('Digit') ? event.code.slice(5) : event.key;
    const chord = [event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift', event.metaKey && 'Super', key].filter(Boolean).join('+').toLowerCase();
    const shortcut = window.__BBAR_DETACH_SHORTCUT__.replace(/Control/gi, 'Ctrl').replace(/(Command|Cmd|Meta|Win)/gi, 'Super').toLowerCase();
    if (chord !== shortcut) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    window.__TAURI_INTERNALS__.invoke('plugin_request', { method: 'window.detach', payload: {} })
      .catch(error => console.warn('无法分离插件窗口', error));
  }, true);
})();
