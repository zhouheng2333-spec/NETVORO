import { useCallback, useEffect, useState } from 'react'
import Rail, { type NavKey } from './components/Rail'
import TitleBar from './components/TitleBar'
import OverviewView from './views/OverviewView'
import DiagnoseView from './views/DiagnoseView'
import ConnectivityView from './views/ConnectivityView'
import LanView from './views/LanView'
import NatView from './views/NatView'
import SpeedView from './views/SpeedView'
import DnsView from './views/DnsView'
import SettingsView from './views/SettingsView'
import LinkTestView from './views/LinkTestView'
import HeatmapView from './views/HeatmapView'
import ToolboxView from './views/ToolboxView'
import ComingSoon from './views/ComingSoon'
import { api, toAppError, type AppError, type DnsSnapshot, type LinkStatus } from './lib/ipc'
import { loadSettings } from './lib/settings'
import { isAndroid, isDesktop, platformClass } from './lib/platform'
import { t, tb, useLanguage } from './lib/i18n'

const VIEW_META: Record<NavKey, { eyebrow: string; title: string; sub: string }> = {
  overview: {
    eyebrow: 'NETVORO · 网络总览',
    title: '网络总览',
    sub: '链路、网关与出口状态的实时视图',
  },
  diagnose: {
    eyebrow: 'NETVORO · 智能诊断',
    title: '断网诊断',
    sub: '按链路 → IP → DHCP → 网关 → DNS → 上游分层定位根因',
  },
  conn: {
    eyebrow: 'NETVORO · 连通性',
    title: '网络连通性',
    sub: '分组检测国内外常用服务的可达性与往返延迟',
  },
  dns: {
    eyebrow: 'NETVORO · DNS',
    title: 'DNS 优选',
    sub: '并行测量国内公共 DNS 的延迟、抖动与丢包，一键写入系统',
  },
  lan: {
    eyebrow: 'NETVORO · 局域网',
    title: '局域网扫描',
    sub: '发现同网段设备、厂商与主机名',
  },
  nat: {
    eyebrow: 'NETVORO · NAT',
    title: 'NAT 检测',
    sub: '识别公网 IP、NAT 类型与运营商级 NAT',
  },
  speed: {
    eyebrow: 'NETVORO · 测速',
    title: '网络测速',
    sub: '按运营商与距离优选节点，测量真实上下行带宽',
  },
  linktest: {
    eyebrow: 'NETVORO · 链路实测',
    title: '链路实测',
    sub: '两台 NETVORO 设备互测，评估局域网上下行吞吐与延迟',
  },
  heatmap: {
    eyebrow: 'NETVORO · Wi-Fi 覆盖',
    title: 'Wi-Fi 热力图',
    sub: '导入户型图采点，生成信号强度与真实带宽的覆盖热力图',
  },
  toolbox: {
    eyebrow: 'NETVORO · 工具箱',
    title: '工具箱',
    sub: '长 Ping、路由跟踪、端口/ARP/路由/连接 等进阶排障工具',
  },
  settings: {
    eyebrow: 'NETVORO · 设置',
    title: '设置',
    sub: isAndroid ? '刷新频率与测速参数' : '刷新频率、候选 DNS 与测速参数',
  },
}

/** 手机端只保留在移动网络上真实可用的功能，顺序即导航顺序 */
const MOBILE_VIEWS: NavKey[] = ['speed', 'conn', 'nat', 'linktest', 'heatmap', 'settings']

function AppShell() {
  useLanguage()
  const [nav, setNav] = useState<NavKey>(() => (isAndroid ? 'speed' : 'overview'))
  const [snapshot, setSnapshot] = useState<DnsSnapshot | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<AppError | null>(null)
  const [idle, setIdle] = useState(false)
  const [link, setLink] = useState<LinkStatus | null>(null)
  const [flash, setFlash] = useState<{ text: string; at: number } | null>(null)
  const [compact, setCompact] = useState(() => window.matchMedia('(max-width: 760px)').matches)

  const load = useCallback(async () => {
    setLoading(true)
    try {
      const data = await api.snapshot()
      setSnapshot(data)
      setError(null)
    } catch (e) {
      setError(toAppError(e))
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    void load()
  }, [load])

  // 启动即把本地设置同步给后端，避免首次采样/测速沿用默认值
  useEffect(() => {
    const initial = loadSettings()
    api
      .applySettings({
        refreshMs: initial.refreshMs,
        speedDownMs: initial.speedDownMs,
        speedUpMs: initial.speedUpMs,
        dnsCandidates: initial.dnsCandidates,
      })
      .catch(() => undefined)
  }, [])

  useEffect(() => {
    const media = window.matchMedia('(max-width: 760px)')
    const onChange = (event: MediaQueryListEvent) => setCompact(event.matches)
    media.addEventListener('change', onChange)
    return () => media.removeEventListener('change', onChange)
  }, [])

  useEffect(() => {
    const onVisibility = () => setIdle(document.hidden)
    document.addEventListener('visibilitychange', onVisibility)
    return () => document.removeEventListener('visibilitychange', onVisibility)
  }, [])

  useEffect(() => {
    let dispose: (() => void) | undefined
    api.linkStatus().then(setLink).catch(() => undefined)
    api
      .onLinkStatus((status) => {
        setLink(status)
        const last = status.events[status.events.length - 1]
        if (last) setFlash({ text: last.text, at: Date.now() })
      })
      .then((unlisten) => {
        dispose = unlisten
      })
      .catch(() => undefined)
    return () => dispose?.()
  }, [])

  useEffect(() => {
    if (!flash) return
    const timer = window.setTimeout(() => setFlash(null), 5000)
    return () => window.clearTimeout(timer)
  }, [flash])

  const navigate = useCallback((key: NavKey) => {
    setNav(isAndroid && !MOBILE_VIEWS.includes(key) ? 'speed' : key)
  }, [])
  const activeNav: NavKey = isAndroid && !MOBILE_VIEWS.includes(nav) ? 'speed' : nav
  const metaRaw = VIEW_META[activeNav]
  const meta = { eyebrow: t(metaRaw.eyebrow), title: t(metaRaw.title), sub: t(metaRaw.sub) }
  const activeAdapter = snapshot?.adapters.find((a) => a.id === snapshot.active_id) ?? null
  const liveAdapter =
    link?.adapters.find((a) => a.id === link.active_id) ?? activeAdapter

  return (
    <div
      className={`app-shell ${platformClass}`}
      data-platform={isAndroid ? 'android' : 'desktop'}
      data-layout={isAndroid || compact ? 'bottom' : 'rail'}
      data-idle={idle}
    >
      <div className="bg-layer" />
      {isDesktop && <TitleBar />}
      <Rail active={activeNav} onSelect={navigate} />

      <main className="main">
        <header className="topbar">
          <div>
            <div className="topbar__eyebrow">{meta.eyebrow}</div>
            <h1 className="topbar__title">{meta.title}</h1>
            <div className="topbar__sub">{meta.sub}</div>
          </div>
          <div className="topbar__meta">
            {isDesktop && snapshot && (
              <span className={`chip${snapshot.is_admin ? ' chip--ok' : ' chip--warn'}`}>
                <span className="chip__dot" />
                {snapshot.is_admin ? t('管理员权限') : t('普通权限')}
              </span>
            )}
            {link && (
              <span className={`chip${link.state === 'online' ? ' chip--ok' : ' chip--warn'}`}>
                <span className="chip__dot" />
                {link.state === 'online'
                  ? t('链路正常')
                  : link.state === 'offline'
                    ? t('链路未通')
                    : t('无网络链路')}
              </span>
            )}
            {flash && (
              <span className="chip chip--warn chip--flash" title={tb(flash.text)}>
                <span className="chip__dot" />
                <span className="chip__text">{tb(flash.text)}</span>
              </span>
            )}
            {liveAdapter && (
              <span className="chip" title={liveAdapter.description}>
                <svg width="12" height="12" viewBox="0 0 24 24" fill="none">
                  <path
                    d="M4 9a12 12 0 0 1 16 0M7 12.5a8 8 0 0 1 10 0M10 16a4 4 0 0 1 4 0"
                    stroke="currentColor"
                    strokeWidth="1.8"
                    strokeLinecap="round"
                  />
                  <circle cx="12" cy="19" r="1.2" fill="currentColor" />
                </svg>
                <span className="chip__text">
                  {liveAdapter.wifi
                    ? `${tb(liveAdapter.name)} · ${liveAdapter.wifi.ssid || t('隐藏网络')} ${liveAdapter.wifi.signal}%`
                    : tb(liveAdapter.name)}
                </span>
              </span>
            )}
            <span className="chip">v{snapshot?.version ?? '0.1.0'}</span>
          </div>
        </header>

        <div className="content">
          {activeNav === 'overview' ? (
            <OverviewView link={link} onNavigate={navigate} />
          ) : activeNav === 'diagnose' ? (
            <DiagnoseView
              adapterId={liveAdapter?.id ?? null}
              adapterName={liveAdapter?.name ?? null}
              onNavigate={navigate}
            />
          ) : activeNav === 'conn' ? (
            <ConnectivityView />
          ) : activeNav === 'lan' && !isAndroid ? (
            <LanView adapter={liveAdapter} onNavigate={navigate} />
          ) : activeNav === 'nat' ? (
            <NatView
              adapterId={liveAdapter?.id ?? null}
              adapterName={liveAdapter?.name ?? null}
              onNavigate={navigate}
            />
          ) : activeNav === 'speed' ? (
            <SpeedView />
          ) : activeNav === 'linktest' ? (
            <LinkTestView />
          ) : activeNav === 'heatmap' ? (
            <HeatmapView />
          ) : activeNav === 'toolbox' && !isAndroid ? (
            <ToolboxView />
          ) : activeNav === 'dns' && !isAndroid ? (
            <DnsView snapshot={snapshot} loading={loading} error={error} onRefresh={load} />
          ) : activeNav === 'settings' ? (
            <SettingsView />
          ) : (
            <ComingSoon title={meta.title} points={[]} />
          )}
        </div>
      </main>
    </div>
  )
}

export default function App() {
  return <AppShell />
}
