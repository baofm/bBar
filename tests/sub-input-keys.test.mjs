import { after, test } from 'node:test'
import assert from 'node:assert/strict'
import { isSubInputKey, subInputKey } from '../src/subInputKeys.ts'

const navigationKeys = ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Enter', 'ContextMenu', 'F5', 'Shift+F10']
const extraKeys = ['Tab', 'Shift+Tab', 'Shift+ArrowUp', 'Shift+ArrowDown', 'Shift+PageUp', 'Shift+PageDown', 'ArrowRight', 'Ctrl+C']
const allKeys = [...navigationKeys, ...extraKeys]

const originalInput = globalThis.HTMLInputElement
globalThis.HTMLInputElement = class {
  constructor(value, start, end = start) {
    this.value = value
    this.selectionStart = start
    this.selectionEnd = end
  }
}
after(() => {
  if (originalInput) globalThis.HTMLInputElement = originalInput
  else delete globalThis.HTMLInputElement
})

function event(key, options = {}) {
  return { key, altKey: false, metaKey: false, ctrlKey: false, shiftKey: false, isComposing: false, keyCode: 0, target: new HTMLInputElement('测试-0', 4), ...options }
}

function shortcut(value) {
  const parts = value.split('+')
  return event(parts.at(-1), { ctrlKey: parts.includes('Ctrl'), shiftKey: parts.includes('Shift') })
}

test('未配置的普通插件保留旧导航键，不接管 Tab、文字扩选、复制和右方向键', () => {
  for (const key of navigationKeys) assert.equal(isSubInputKey(shortcut(key)), true, key)
  for (const key of extraKeys) assert.equal(isSubInputKey(shortcut(key)), false, key)
})

test('仅接管显式声明的按键，空列表恢复全部原生行为', () => {
  for (const key of allKeys) {
    assert.equal(isSubInputKey(shortcut(key), [key]), true, key)
    assert.equal(isSubInputKey(shortcut(key), []), false, key)
  }
  assert.equal(isSubInputKey(event('Tab', { shiftKey: true }), ['Tab']), false)
  assert.equal(isSubInputKey(event('Tab'), ['Shift+Tab']), false)
  assert.equal(isSubInputKey(event('ArrowUp'), ['Tab']), false)
  // 接管本地搜索按键后，切换到普通插件不能沿用该列表。
  assert.equal(isSubInputKey(event('Tab'), allKeys), true)
  assert.equal(isSubInputKey(event('Tab')), false)
})

test('声明右方向键后仍仅在无选区的末尾转发，空输入沿用末尾导航', () => {
  const keys = ['ArrowRight']
  for (const caret of [0, 1, 3]) assert.equal(isSubInputKey(event('ArrowRight', { target: new HTMLInputElement('测试-0', caret) }), keys), false)
  assert.equal(isSubInputKey(event('ArrowRight'), keys), true)
  assert.equal(isSubInputKey(event('ArrowRight', { target: new HTMLInputElement('', 0) }), keys), true)
  for (const [start, end] of [[0, 4], [1, 3], [3, 4]]) assert.equal(isSubInputKey(event('ArrowRight', { target: new HTMLInputElement('测试-0', start, end) }), keys), false)
  assert.equal(isSubInputKey(event('ArrowRight', { target: {} }), keys), false)
})

test('左右编辑、Home/End、全选和修饰方向键保持输入框默认行为', () => {
  for (const key of ['ArrowLeft', 'Home', 'End', 'Backspace', 'Delete', 'a']) assert.equal(isSubInputKey(event(key), allKeys), false)
  for (const key of ['ArrowLeft', 'ArrowRight', 'Home', 'End', 'a']) {
    for (const modifiers of [{ shiftKey: true }, { ctrlKey: true }, { ctrlKey: true, shiftKey: true }, { altKey: true }, { metaKey: true }]) assert.equal(isSubInputKey(event(key, modifiers), allKeys), false)
  }
})

test('已声明的按键在输入法组合、229 或 Alt/Meta 修饰下仍不转发', () => {
  for (const key of allKeys) {
    for (const options of [{ isComposing: true }, { keyCode: 229 }, { altKey: true }, { metaKey: true }]) {
      assert.equal(isSubInputKey({ ...shortcut(key), ...options }, allKeys), false, key)
    }
  }
})

test('选中文字时 Ctrl+C 仍复制文本，Ctrl+Shift+C 不误当成复制结果', () => {
  for (const key of ['Enter', 'ContextMenu', 'F5']) assert.equal(isSubInputKey(event(key)), true)
  assert.equal(isSubInputKey(event('F10', { shiftKey: true })), true)
  assert.equal(isSubInputKey(event('F10')), false)
  assert.equal(isSubInputKey(event('C', { ctrlKey: true }), ['Ctrl+C']), true)
  assert.equal(isSubInputKey(event('c', { ctrlKey: true }), ['Ctrl+C']), true)
  assert.equal(isSubInputKey(event('c', { ctrlKey: true, target: new HTMLInputElement('测试-0', 0, 4) }), ['Ctrl+C']), false)
  assert.equal(isSubInputKey(event('c', { ctrlKey: true, shiftKey: true }), ['Ctrl+C']), false)
  assert.equal(isSubInputKey(event('c', { ctrlKey: true, target: {} }), ['Ctrl+C']), false)
  assert.deepEqual(subInputKey(event('ArrowDown', { shiftKey: true })), { key: 'ArrowDown', ctrlKey: false, shiftKey: true, altKey: false, metaKey: false })
})
