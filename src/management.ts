import { invoke as tauriInvoke } from '@tauri-apps/api/core'
import { listen as tauriListen, type Event, type UnlistenFn } from '@tauri-apps/api/event'
export { isTauri } from '@tauri-apps/api/core'
export type { UnlistenFn } from '@tauri-apps/api/event'

declare global { interface Window { __BBAR_SYSTEM_SETTINGS__?: boolean } }

// The flag selects the transport only. The Rust bridge authenticates the actual
// calling WebView for every request; setting this flag never grants authority.
export function invoke<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  return window.__BBAR_SYSTEM_SETTINGS__
    ? tauriInvoke<T>('management_request', { command, args })
    : tauriInvoke<T>(command, args)
}

export async function listen<T>(event: string, handler: (event: Event<T>) => void): Promise<UnlistenFn> {
  if (!window.__BBAR_SYSTEM_SETTINGS__) return tauriListen<T>(event, handler)
  const receive = (message: globalThis.Event) => {
    const detail = (message as CustomEvent<{ event: string; payload: T }>).detail
    if (detail.event === event) handler({ event, id: 0, payload: detail.payload })
  }
  window.addEventListener('bbar-management', receive)
  return () => window.removeEventListener('bbar-management', receive)
}
