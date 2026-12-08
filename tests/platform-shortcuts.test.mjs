import { test } from 'node:test'
import assert from 'node:assert/strict'
import { shortcutFromEvent, matchesShortcut, formatShortcut } from '../src/shortcutKeys.ts'

test('Command and Option chords use the physical letter despite keyboard-layout characters', () => {
  const event = { key: '∂', code: 'KeyD', metaKey: true, altKey: true, ctrlKey: false, shiftKey: false, repeat: false }
  assert.equal(shortcutFromEvent(event), 'Alt+Super+D')
  assert.equal(matchesShortcut(event, 'Alt+Command+D'), true)
  assert.equal(matchesShortcut(event, 'Alt+Ctrl+D'), false)
  assert.equal(formatShortcut('Alt+Super+D', true), '⌥ ⌘ D')
  assert.equal(formatShortcut('Ctrl+Alt+D', false), 'Ctrl+Alt+D')
})
test('copy, selection, and repeat keys are not confused with the detach chord', () => {
  const event = { key: 'c', code: 'KeyC', metaKey: true, altKey: false, ctrlKey: false, shiftKey: false, repeat: false }
  assert.equal(matchesShortcut(event, 'Super+D'), false)
  assert.equal(shortcutFromEvent({ ...event, key: 'Meta', code: 'MetaLeft' }), null)
  assert.equal(shortcutFromEvent({ ...event, repeat: true }), null)
})
