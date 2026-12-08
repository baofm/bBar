export const defaultSubInputKeys = ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Enter', 'ContextMenu', 'F5', 'Shift+F10'] as const

export function isSubInputKey(event: KeyboardEvent, forwardKeys: readonly string[] = defaultSubInputKeys) {
  if (event.altKey || event.metaKey || event.isComposing || event.keyCode === 229) return false
  if (event.ctrlKey) {
    const input = event.target
    return !event.shiftKey && event.key.toLowerCase() === 'c' && forwardKeys.includes('Ctrl+C') && input instanceof HTMLInputElement && input.selectionStart === input.selectionEnd
  }
  if (event.shiftKey) return ['F10', 'Tab', 'ArrowUp', 'ArrowDown', 'PageUp', 'PageDown'].includes(event.key) && forwardKeys.includes(`Shift+${event.key}`)
  if (!forwardKeys.includes(event.key)) return false
  if (event.key === 'ArrowRight') {
    const input = event.target
    return input instanceof HTMLInputElement && input.selectionStart === input.selectionEnd && input.selectionEnd === input.value.length
  }
  return ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Enter', 'ContextMenu', 'F5', 'Tab'].includes(event.key)
}

export function subInputKey(event: KeyboardEvent) {
  return { key: event.key, ctrlKey: event.ctrlKey, shiftKey: event.shiftKey, altKey: event.altKey, metaKey: event.metaKey }
}
