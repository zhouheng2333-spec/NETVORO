import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './styles/app.css'
import App from './App'
import { loadSettings } from './lib/settings'
import { applyLanguage } from './lib/i18n'
import { applyTheme } from './lib/theme'

// 首帧渲染前应用语言与主题，避免闪烁；语言默认跟随系统
const bootSettings = loadSettings()
applyLanguage(bootSettings.language)
applyTheme(bootSettings.theme)

// WebView 自带的右键菜单和刷新/打印快捷键会重置单页应用状态，启动时统一拦截
function guardWebview(): void {
  const isDev = import.meta.env.DEV

  if (!isDev) {
    window.addEventListener('contextmenu', (event) => event.preventDefault())
  }

  window.addEventListener('keydown', (event) => {
    const key = event.key.toLowerCase()
    const ctrl = event.ctrlKey || event.metaKey
    const devtools =
      !isDev && (key === 'f12' || (ctrl && event.shiftKey && ['i', 'j', 'c'].includes(key)))
    const blocked =
      key === 'f5' ||
      (ctrl && ['r', 'p', 'f', 'u', 's', '+', '-', '=', '0'].includes(key)) ||
      devtools
    if (blocked) {
      event.preventDefault()
      event.stopPropagation()
    }
  })

  // 禁用 Ctrl+滚轮缩放和拖入文件导致的页面跳转
  window.addEventListener(
    'wheel',
    (event) => {
      if (event.ctrlKey) event.preventDefault()
    },
    { passive: false },
  )
  window.addEventListener('dragover', (event) => event.preventDefault())
  window.addEventListener('drop', (event) => event.preventDefault())
}

guardWebview()

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <App />
  </StrictMode>,
)

