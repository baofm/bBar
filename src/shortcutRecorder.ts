import { invoke } from './management'
import { listen } from './management'

const selector = 'input[data-shortcut-recorder]:not(:disabled)'

export async function initializeShortcutRecorder(onError: (reason: unknown) => void) {
  let active = false
  let disposed = false
  const sync = () => {
    if (disposed) return
    const next = document.hasFocus() && !!document.activeElement?.matches(selector)
    if (active === next) return
    active = next
    void invoke('set_shortcut_recording', { active }).catch(onError)
  }
  const unlisten = await listen<KeyboardEventInit>('shortcut-recorded', event => {
    const input = document.activeElement
    if (document.hasFocus() && input?.matches(selector)) {
      input.dispatchEvent(new KeyboardEvent('keydown', { ...event.payload, bubbles: true, cancelable: true }))
    }
  })
  // Observe the new active element after a focus transition.
  const focusChanged = () => queueMicrotask(sync)
  const observer = new MutationObserver(sync)
  observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['disabled'] })
  document.addEventListener('focusin', focusChanged)
  document.addEventListener('focusout', focusChanged)
  window.addEventListener('focus', focusChanged)
  window.addEventListener('blur', focusChanged)
  sync()
  return () => {
    disposed = true
    observer.disconnect()
    document.removeEventListener('focusin', focusChanged)
    document.removeEventListener('focusout', focusChanged)
    window.removeEventListener('focus', focusChanged)
    window.removeEventListener('blur', focusChanged)
    unlisten()
    if (active) void invoke('set_shortcut_recording', { active: false }).catch(onError)
  }
}
