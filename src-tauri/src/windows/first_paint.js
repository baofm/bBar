(() => {
  const present = () => window.__TAURI_INTERNALS__
    .invoke('plugin_request', { method: 'runtime.firstPaint', payload: {} })
    .catch(() => {})
  const observer = new PerformanceObserver(entries => {
    if (!entries.getEntriesByName('first-contentful-paint').length) return
    observer.disconnect()
    present()
  })
  observer.observe({ type: 'paint', buffered: true })
})()
