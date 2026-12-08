const input = document.querySelector('#input')
document.querySelector('#example').onclick = () => {
  input.value = 'ui-probe draft / 中文草稿'
  input.focus()
}
bbar.onReady(async () => {
  await bbar.configureSubInput({ visible: false })
  if (await bbar.getWindowType() === 'main') await bbar.setHeight(640)
})
function enter(context) {
  if (context.type === 'text' || context.type === 'regex') input.value = context.payload
  input.focus({ preventScroll: true })
}
bbar.onEnter(enter)
bbar.onInput(enter)
