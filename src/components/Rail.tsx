import type { ReactElement } from 'react'
import { isAndroid } from '../lib/platform'
import { t, useLanguage } from '../lib/i18n'

export type NavKey =
  | 'overview'
  | 'diagnose'
  | 'conn'
  | 'dns'
  | 'lan'
  | 'nat'
  | 'speed'
  | 'linktest'
  | 'heatmap'
  | 'toolbox'
  | 'settings'

interface NavItem {
  key: NavKey
  label: string
  icon: ReactElement
}

const stroke = {
  fill: 'none',
  stroke: 'currentColor',
  strokeWidth: 1.6,
  strokeLinecap: 'round' as const,
  strokeLinejoin: 'round' as const,
}

const ALL_ITEMS: NavItem[] = [
  {
    key: 'overview',
    label: '总览',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <rect x="3" y="3" width="7.5" height="7.5" rx="2" />
        <rect x="13.5" y="3" width="7.5" height="7.5" rx="2" />
        <rect x="3" y="13.5" width="7.5" height="7.5" rx="2" />
        <rect x="13.5" y="13.5" width="7.5" height="7.5" rx="2" />
      </svg>
    ),
  },
  {
    key: 'diagnose',
    label: '断网诊断',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <path d="M2.5 12h4l2-5 3.5 10 2.5-6 1.8 3h5.2" />
      </svg>
    ),
  },
  {
    key: 'conn',
    label: '连通性',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <circle cx="12" cy="12" r="2.6" />
        <circle cx="4.8" cy="6.2" r="1.9" />
        <circle cx="19.2" cy="6.2" r="1.9" />
        <circle cx="12" cy="19.6" r="1.9" />
        <path d="M10.1 10.4 6.3 7.6M13.9 10.4l3.8-2.8M12 14.6v3.1" />
      </svg>
    ),
  },
  {
    key: 'dns',
    label: 'DNS 优选',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <rect x="3" y="4" width="18" height="7" rx="2" />
        <rect x="3" y="13" width="18" height="7" rx="2" />
        <path d="M7 7.5h.01M7 16.5h.01" />
      </svg>
    ),
  },
  {
    key: 'lan',
    label: '局域网扫描',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <circle cx="12" cy="6" r="2.4" />
        <circle cx="5.5" cy="17.5" r="2.4" />
        <circle cx="18.5" cy="17.5" r="2.4" />
        <path d="M12 8.4v4.2M12 12.6 6.7 15.7M12 12.6l5.3 3.1" />
      </svg>
    ),
  },
  {
    key: 'nat',
    label: 'NAT 检测',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <circle cx="12" cy="12" r="9" />
        <path d="M3.2 9.4h17.6M3.2 14.6h17.6M12 3c2.6 2.7 3.9 5.7 3.9 9s-1.3 6.3-3.9 9c-2.6-2.7-3.9-5.7-3.9-9S9.4 5.7 12 3z" />
      </svg>
    ),
  },
  {
    key: 'speed',
    label: '网络测速',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <path d="M4 17a8 8 0 1 1 16 0" />
        <path d="M12 14.5 16 9" />
        <circle cx="12" cy="17" r="1.4" />
      </svg>
    ),
  },
  {
    key: 'linktest',
    label: '链路实测',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <path d="M4 8h13M14 4l4 4-4 4M20 16H7M10 12l-4 4 4 4" />
      </svg>
    ),
  },
  {
    key: 'heatmap',
    label: 'Wi-Fi 热力图',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <rect x="3" y="4" width="18" height="16" rx="2" />
        <path d="M3 10h7V4M10 10h11M14 20v-6h7" />
        <circle cx="17.2" cy="7" r="1.1" />
      </svg>
    ),
  },
  {
    key: 'toolbox',
    label: '工具箱',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <path d="M14.7 6.3a3.5 3.5 0 0 1 4 4l-8.5 8.5-4-1-1-4 8.6-8.5z" />
        <path d="M13 8l3 3M4 20l3-1" />
      </svg>
    ),
  },
  {
    key: 'settings',
    label: '设置',
    icon: (
      <svg width="19" height="19" viewBox="0 0 24 24" {...stroke}>
        <path d="M4 7h9M17 7h3M4 12h3M11 12h9M4 17h11M19 17h1" />
        <circle cx="15" cy="7" r="2" />
        <circle cx="9" cy="12" r="2" />
        <circle cx="17" cy="17" r="2" />
      </svg>
    ),
  },
]

/// 导航顺序：手机端只保留移动网络下真实可用的功能，测速排首位
const ORDER: Record<'mobile' | 'desktop', NavKey[]> = {
  mobile: ['speed', 'conn', 'nat', 'linktest', 'heatmap', 'settings'],
  desktop: [
    'overview',
    'diagnose',
    'conn',
    'dns',
    'lan',
    'nat',
    'speed',
    'linktest',
    'heatmap',
    'toolbox',
    'settings',
  ],
}

export default function Rail({
  active,
  onSelect,
}: {
  active: NavKey
  onSelect: (key: NavKey) => void
}) {
  useLanguage()
  const items = ORDER[isAndroid ? 'mobile' : 'desktop']
    .map((key) => ALL_ITEMS.find((item) => item.key === key))
    .filter((item): item is NavItem => Boolean(item))

  return (
    <aside className="rail" aria-label={t('主导航')}>
      <div className="rail__logo" title="NETVORO">
        <span className="rail__halo" />
        <span className="rail__mark">
          <svg width="17" height="17" viewBox="0 0 24 24" fill="none">
            <path
              d="M3 12h4l2-5 3.5 10 2.5-6 2 3h4"
              stroke="#04121a"
              strokeWidth="2.1"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </span>
      </div>

      <nav className="rail__nav">
        {items.map((item) => (
          <button
            key={item.key}
            className={`nav-btn${active === item.key ? ' is-active' : ''}`}
            onClick={() => onSelect(item.key)}
            aria-label={t(item.label)}
            aria-current={active === item.key ? 'page' : undefined}
          >
            {item.icon}
            <span className="nav-btn__tip">{t(item.label)}</span>
          </button>
        ))}
      </nav>

      <div className="rail__foot">
        <span className="rail__dot" />
        <span>v0.1</span>
      </div>
    </aside>
  )
}
