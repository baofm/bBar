import { createApp } from 'vue'
import type {} from '../../bbar-plugin-dev/sdk'
import '../../src/styles.css'
import './manager.css'
import './sessions.css'
import SettingsApp from './SettingsApp.vue'

// Await the settings data and Vue render, not just mounting the loading shell.
window.bbar.onReady(async () => {
  const settings = createApp(SettingsApp).mount('#app') as InstanceType<typeof SettingsApp>
  await settings.initialize()
})
