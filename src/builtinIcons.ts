import functions from './assets/builtin-icons/functions.svg'
import shortcuts from './assets/builtin-icons/shortcuts.svg'
import apps from './assets/builtin-icons/apps.svg'
import updates from './assets/builtin-icons/updates.svg'
import plugins from './assets/builtin-icons/plugins.svg'
import settings from './assets/builtin-icons/settings.svg'
import refresh from './assets/builtin-icons/refresh.svg'
import backup from './assets/builtin-icons/backup.svg'
import screenshot from './assets/builtin-icons/screenshot.svg'
import screenshotPin from './assets/builtin-icons/screenshot-pin.svg'
import color from './assets/builtin-icons/color.svg'
import lock from './assets/builtin-icons/lock.svg'
import desktop from './assets/builtin-icons/desktop.svg'
import shutdown from './assets/builtin-icons/shutdown.svg'
import restart from './assets/builtin-icons/restart.svg'

export const builtinIcons: ReadonlyMap<string, string> = new Map([
  ['builtin:functions', functions],
  ['builtin:shortcuts', shortcuts],
  ['builtin:apps', apps],
  ['builtin:updates', updates],
  ['builtin:plugins', plugins],
  ['builtin:settings', settings],
  ['builtin:refresh', refresh],
  ['builtin:backup', backup],
  ['builtin:screenshot', screenshot],
  ['builtin:screenshot-pin', screenshotPin],
  ['builtin:color', color],
  ['builtin:lock', lock],
  ['builtin:desktop', desktop],
  ['builtin:shutdown', shutdown],
  ['builtin:restart', restart],
])
