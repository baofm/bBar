export function shortcutFromEvent(event: KeyboardEvent): string | null {
  if (event.repeat || ['Control', 'Alt', 'Shift', 'Meta'].includes(event.key) || (!event.ctrlKey && !event.altKey && !event.metaKey)) return null
  const modifiers = [event.ctrlKey && 'Ctrl', event.altKey && 'Alt', event.shiftKey && 'Shift', event.metaKey && 'Super'].filter(Boolean)
  const key = event.code === 'Space' ? 'Space' : event.code.startsWith('Key') ? event.code.slice(3) : event.code.startsWith('Digit') ? event.code.slice(5) : event.key
  return [...modifiers, key].join('+')
}

export function matchesShortcut(event: KeyboardEvent, shortcut: string): boolean {
  return shortcutFromEvent(event)?.toLowerCase() === shortcut.replace(/Control/gi, 'Ctrl').replace(/(Command|Cmd|Meta|Win)/gi, 'Super').toLowerCase()
}

export function formatShortcut(shortcut: string, mac = false): string {
  if (!mac) return shortcut
  const labels: Record<string, string> = { ctrl: '⌃', control: '⌃', alt: '⌥', option: '⌥', shift: '⇧', super: '⌘', meta: '⌘', cmd: '⌘', command: '⌘', space: 'Space' }
  return shortcut.split('+').map(key => labels[key.toLowerCase()] ?? key).join(' ')
}
