const userAgent = typeof navigator === 'undefined' ? '' : navigator.userAgent

export const isAndroid = /Android/i.test(userAgent)
export const isDesktop = !isAndroid
export const platformClass = isAndroid ? 'platform-android' : 'platform-desktop'
