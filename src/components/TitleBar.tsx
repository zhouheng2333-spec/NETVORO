import { useCallback, useEffect, useState } from 'react'
import { api } from '../lib/ipc'
import { t } from '../lib/i18n'

const ICON_MIN = (
  <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
    <path d="M2 5h6" stroke="currentColor" strokeWidth="1.1" strokeLinecap="round" />
  </svg>
)

const ICON_MAX = (
  <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
    <rect x="2.2" y="2.2" width="5.6" height="5.6" rx="1" stroke="currentColor" strokeWidth="1.1" fill="none" />
  </svg>
)

const ICON_RESTORE = (
  <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
    <rect x="2" y="3.4" width="4.6" height="4.6" rx="1" stroke="currentColor" strokeWidth="1.1" fill="none" />
    <path
      d="M4 3.2V2.6A1 1 0 0 1 5 1.6h2.4a1 1 0 0 1 1 1V5a1 1 0 0 1-1 1h-.6"
      stroke="currentColor"
      strokeWidth="1.1"
      fill="none"
      strokeLinecap="round"
    />
  </svg>
)

const ICON_CLOSE = (
  <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
    <path d="M2.4 2.4l5.2 5.2M7.6 2.4L2.4 7.6" stroke="currentColor" strokeWidth="1.1" strokeLinecap="round" />
  </svg>
)

const BRAND = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" aria-hidden="true">
    <path
      d="M3 12.6h3.4l2-5.1 3 10.2 2.4-6.4 1.6 3.4H21"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </svg>
)

export default function TitleBar() {
  const [maximized, setMaximized] = useState(false)

  useEffect(() => {
    let alive = true
    const sync = () => {
      void api
        .winIsMaximized()
        .then((v) => {
          if (!alive) return
          setMaximized(v)
          document.documentElement.dataset.maximized = v ? 'true' : 'false'
        })
        .catch(() => undefined)
    }
    sync()
    window.addEventListener('resize', sync)
    return () => {
      alive = false
      window.removeEventListener('resize', sync)
    }
  }, [])

  const toggleMaximize = useCallback(() => {
    void api
      .winToggleMaximize()
      .then((v) => {
        setMaximized(v)
        document.documentElement.dataset.maximized = v ? 'true' : 'false'
      })
      .catch(() => undefined)
  }, [])

  return (
    <div className="titlebar" data-tauri-drag-region onDoubleClick={toggleMaximize}>
      <div className="titlebar__brand" data-tauri-drag-region>
        <span className="titlebar__logo">{BRAND}</span>
        <span className="titlebar__name" data-tauri-drag-region>
          NETVORO
        </span>
      </div>

      <div className="titlebar__spacer" data-tauri-drag-region />

      <div className="titlebar__controls">
        <button
          className="titlebar__btn"
          title={t('最小化')}
          aria-label={t('最小化')}
          onClick={() => void api.winMinimize().catch(() => undefined)}
        >
          {ICON_MIN}
        </button>
        <button
          className="titlebar__btn"
          title={maximized ? t('还原') : t('最大化')}
          aria-label={maximized ? t('还原') : t('最大化')}
          onClick={toggleMaximize}
        >
          {maximized ? ICON_RESTORE : ICON_MAX}
        </button>
        <button
          className="titlebar__btn titlebar__btn--close"
          title={t('关闭')}
          aria-label={t('关闭')}
          onClick={() => void api.winClose().catch(() => undefined)}
        >
          {ICON_CLOSE}
        </button>
      </div>
    </div>
  )
}
