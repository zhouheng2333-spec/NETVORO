export type Theme = 'dark' | 'light'

let currentTheme: Theme = 'dark'

export function getTheme(): Theme {
  return currentTheme
}

/** 应用主题：写入 <html data-theme>，纯 CSS 驱动，无需重渲染 React 树 */
export function applyTheme(theme: Theme): void {
  const next: Theme = theme === 'light' ? 'light' : 'dark'
  currentTheme = next
  try {
    document.documentElement.dataset.theme = next
  } catch {
    /* non-DOM environment */
  }
}
