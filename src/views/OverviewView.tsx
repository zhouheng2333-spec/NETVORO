import { useEffect, useState } from 'react'
import type { NavKey } from '../components/Rail'
import type { AdapterInfo, LinkStatus } from '../lib/ipc'
import { t, tb } from '../lib/i18n'

interface Props {
  link: LinkStatus | null
  onNavigate: (key: NavKey) => void
}

interface RecentEvent {
  text: string
  at: number
}

const ICON_ETHERNET = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <rect x="3" y="9" width="18" height="6" rx="2" stroke="currentColor" strokeWidth="1.7" />
    <path d="M7 15v3M12 15v3M17 15v3" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
  </svg>
)

const ICON_WIFI = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <path
      d="M4 9a12 12 0 0 1 16 0M7 12.5a8 8 0 0 1 10 0M10 16a4 4 0 0 1 4 0"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
    />
    <circle cx="12" cy="19" r="1.2" fill="currentColor" />
  </svg>
)

const ICON_EMPTY = (
  <svg width="24" height="24" viewBox="0 0 24 24" fill="none">
    <path
      d="M3 9.5h18M6.5 9.5v5.8c0 .9.7 1.7 1.7 1.7h7.6c1 0 1.7-.8 1.7-1.7V9.5"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
    />
    <path d="M9.5 6.2 6.5 9.5M14.5 6.2l3 3.3" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
  </svg>
)

function fmtSpeed(bps: number): string {
  if (!bps) return '—'
  const mbps = bps / 1_000_000
  if (mbps >= 1000) return `${(mbps / 1000).toFixed(mbps >= 10_000 ? 0 : 1)} Gbps`
  return `${mbps.toFixed(0)} Mbps`
}

function fmtTime(ms: number): string {
  if (!ms) return '—'
  return new Date(ms).toLocaleTimeString('zh-CN', { hour12: false })
}

function maskFromPrefix(prefix: number): string {
  if (prefix <= 0) return '0.0.0.0'
  const bits = prefix >= 32 ? 0xffffffff : (0xffffffff << (32 - prefix)) >>> 0
  return [24, 16, 8, 0].map((shift) => (bits >>> shift) & 255).join('.')
}

function signalTone(signal: number): 'good' | 'mid' | 'warn' | 'bad' {
  if (signal >= 70) return 'good'
  if (signal >= 45) return 'mid'
  if (signal >= 25) return 'warn'
  return 'bad'
}

interface Hint {
  tone: 'warn' | 'bad' | 'info'
  text: string
}

function primaryV4(adapter: AdapterInfo) {
  return adapter.ipv4.find((e) => !e.is_apipa) ?? adapter.ipv4[0] ?? null
}

/// 链路三态：未连接 / 已连接但配置异常 / 正常
function hintFor(adapter: AdapterInfo): Hint | null {
  const primary = primaryV4(adapter)
  if (!adapter.up) {
    return {
      tone: 'bad',
      text:
        adapter.kind === 'wifi'
          ? t('Wi-Fi 未连接，请确认无线已开启并连接可用网络')
          : t('网线未插入或网卡被禁用，等待链路恢复'),
    }
  }
  if (!primary) {
    return { tone: 'warn', text: t('链路已连接，但未获取到 IPv4 地址') }
  }
  if (primary.is_apipa) {
    return { tone: 'warn', text: t('仅获得 169.254 自动地址，未从 DHCP 获取 IP，可到诊断页续租') }
  }
  if (adapter.gateways.length === 0) {
    return { tone: 'warn', text: t('未发现默认网关，可能只能访问同网段设备') }
  }
  if (adapter.kind === 'wifi' && !adapter.wifi) {
    return { tone: 'info', text: t('未读取到无线关联信息（WLAN 服务可能未运行）') }
  }
  return null
}

function SignalMeter({ signal }: { signal: number }) {
  const tone = signalTone(signal)
  const filled = Math.max(1, Math.ceil(signal / 25))
  return (
    <div className={`signal-meter signal-meter--${tone}`} title={t('信号质量 {0}%', signal)}>
      {[0, 1, 2, 3].map((i) => (
        <span
          key={i}
          className={`signal-meter__bar${i < filled ? ' is-on' : ''}`}
          style={{ height: `${6 + i * 3}px` }}
        />
      ))}
      <span className="signal-meter__value">{signal}%</span>
    </div>
  )
}

function LinkCard({
  adapter,
  active,
  live,
}: {
  adapter: AdapterInfo
  active: boolean
  live: boolean
}) {
  const primary = primaryV4(adapter)
  const wifi = adapter.wifi
  const hint = hintFor(adapter)
  const down = !adapter.up

  return (
    <article
      className={`panel link-card${down ? ' is-down' : ''}${active ? ' is-active' : ''}`}
    >
      <div className="panel__head">
        <div className="panel__title">
          {adapter.kind === 'wifi' ? ICON_WIFI : ICON_ETHERNET}
          {adapter.kind === 'wifi' ? 'WI-FI' : t('有线')} · {tb(adapter.name)}
        </div>
        <div className="link-card__badges">
          {active && !down && <span className="badge badge--live">{t('承载流量')}</span>}
          <span className={`badge${down ? ' badge--muted' : primary?.is_apipa ? ' badge--warn' : ' badge--ok'}`}>
            {down ? t('未连接') : primary?.is_apipa ? t('无有效 IP') : t('已连接')}
          </span>
        </div>
      </div>

      <div className="panel__body link-card__body">
        <div className="link-card__hero">
          <div className="link-card__headline">
            <div className="link-card__ssid">
              {adapter.kind === 'wifi' ? (
                <>
                  {wifi?.ssid || (down ? t('未连接无线网络') : t('等待关联'))}
                  {wifi?.phy && <span className="tag">{wifi.phy}</span>}
                </>
              ) : (
                <>
                  {fmtSpeed(adapter.link_speed_bps)}
                  <span className="tag">{adapter.dhcp ? 'DHCP' : t('静态')}</span>
                </>
              )}
            </div>
            {adapter.kind === 'wifi' ? (
              wifi ? (
                <SignalMeter signal={wifi.signal} />
              ) : (
                <div className="link-card__muted">{t('无关联信息')}</div>
              )
            ) : (
              <div className="link-card__muted">{t('协商速率')}</div>
            )}
          </div>
          {live && !down && <span className="pulse-dot" title={t('每秒采样中')} />}
        </div>

        <div className="link-card__grid">
          <div className="meta-item">
            <div className="meta-item__label">{t('IPv4 地址')}</div>
            <div
              className={`meta-item__value${primary?.is_apipa ? ' metric--warn' : ''}`}
              title={primary?.address}
            >
              {primary ? `${primary.address}/${primary.prefix_len}` : '—'}
            </div>
          </div>
          <div className="meta-item">
            <div className="meta-item__label">{t('子网掩码')}</div>
            <div className="meta-item__value">
              {primary ? maskFromPrefix(primary.prefix_len) : '—'}
            </div>
          </div>
          <div className="meta-item">
            <div className="meta-item__label">{t('默认网关')}</div>
            <div className="meta-item__value" title={adapter.gateways.join(' / ')}>
              {adapter.gateways.join(' / ') || '—'}
            </div>
          </div>
          <div className="meta-item">
            <div className="meta-item__label">
              DNS{' '}
              <span className="meta-item__tag">{adapter.dns_static ? t('手动') : 'DHCP'}</span>
            </div>
            <div className="meta-item__value" title={adapter.dns.join(' / ')}>
              {adapter.dns.join(' / ') || (adapter.dns_static ? t('已手动配置') : t('自动获取'))}
            </div>
          </div>
        </div>

        {adapter.kind === 'wifi' && wifi && (
          <div className="link-card__rates">
            <span>{t('接收 {0}', fmtSpeed(wifi.rx_bps))}</span>
            <span className="link-card__sep" />
            <span>{t('发送 {0}', fmtSpeed(wifi.tx_bps))}</span>
            <span className="link-card__sep" />
            <span className="mono">{wifi.bssid}</span>
          </div>
        )}

        {hint && <div className={`link-hint link-hint--${hint.tone}`}>{tb(hint.text)}</div>}
      </div>
    </article>
  )
}

export default function OverviewView({ link, onNavigate }: Props) {
  const [recent, setRecent] = useState<RecentEvent[]>([])

  useEffect(() => {
    if (!link?.events.length) return
    const stamp = link.ts_ms
    const items = link.events.map((e) => ({ text: e.text, at: stamp }))
    setRecent((prev) => [...items, ...prev].slice(0, 6))
  }, [link?.seq])

  const adapters = (link?.adapters ?? []).filter(
    (a) => a.kind === 'ethernet' || a.kind === 'wifi',
  )
  const activeId = link?.active_id ?? null

  if (!link) {
    return (
      <div className="overview-view">
        <section className="link-cards">
          <div className="panel">
            <div className="panel__head">
              <div className="panel__title">{t('链路')}</div>
            </div>
            <div className="panel__body">
              <div className="skeleton" style={{ margin: 0, height: 118 }} />
            </div>
          </div>
          <div className="panel">
            <div className="panel__head">
              <div className="panel__title">{t('链路')}</div>
            </div>
            <div className="panel__body">
              <div className="skeleton" style={{ margin: 0, height: 118 }} />
            </div>
          </div>
        </section>
        <section className="panel">
          <div className="panel__body" style={{ paddingTop: 16 }}>
            <div className="skeleton" style={{ margin: 0, height: 40 }} />
          </div>
        </section>
      </div>
    )
  }

  return (
    <div className="overview-view">
      <div className="overview-meta">
        <span className="overview-meta__live">
          <span className={`pulse-dot${link.state === 'online' ? '' : ' pulse-dot--warn'}`} />
          {link.state === 'online' ? t('网络在线') : link.state === 'offline' ? t('链路未通') : t('无网络链路')}
        </span>
        <span className="overview-meta__text">
          {t('第 {0} 次采样 · {1} · 1Hz', link.seq, fmtTime(link.ts_ms))}
        </span>
      </div>

      {adapters.length === 0 ? (
        <section className="panel">
          <div className="empty">
            <div className="empty__icon">{ICON_EMPTY}</div>
            <div className="empty__title">{t('未检测到可用的以太网或 Wi-Fi 链路')}</div>
            <div className="empty__hint">
              {t('请插入网线，或在系统设置中开启 Wi-Fi 并连接网络。本页每秒自动采样，链路恢复后无需手动刷新。')}
            </div>
            <button className="btn btn--ghost" onClick={() => onNavigate('diagnose')}>
              {t('运行断网诊断')}
            </button>
          </div>
        </section>
      ) : (
        <section className={`link-cards${adapters.length === 1 ? ' link-cards--single' : ''}`}>
          {adapters.map((adapter) => (
            <LinkCard
              key={adapter.id}
              adapter={adapter}
              active={adapter.id === activeId}
              live={!document.hidden}
            />
          ))}
        </section>
      )}

      <section className="panel overview-lower">
        <div className="panel__head">
          <div className="panel__title">{t('链路变化')}</div>
          <span className="overview-lower__count">{recent.length ? t('最近 {0} 条', recent.length) : t('暂无变化')}</span>
        </div>
        <div className="panel__body">
          {recent.length === 0 ? (
            <div className="overview-lower__empty">
              {t('链路保持稳定。插拔网线、切换 Wi-Fi 或 IP 变更时会在这里留下记录。')}
            </div>
          ) : (
            <ul className="event-list">
              {recent.map((item, index) => (
                <li className="event-row" key={`${item.at}-${index}`}>
                  <span className="event-row__time">{fmtTime(item.at)}</span>
                  <span className="event-row__text">{tb(item.text)}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
      </section>
    </div>
  )
}
