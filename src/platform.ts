import { computed, shallowRef } from 'vue'
import type { HostPlatform } from './types'

export const hostPlatform = shallowRef<HostPlatform>()
export const isMac = computed(() => hostPlatform.value?.os === 'macos')
export function acceptPlatform(platform: HostPlatform) { hostPlatform.value = platform }
export function supports(feature: string) { return hostPlatform.value?.features.includes(feature) ?? false }
