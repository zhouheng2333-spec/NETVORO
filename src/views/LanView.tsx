import { useCallback, useEffect, useMemo, useState } from 'react'
import type { NavKey } from '../components/Rail'
import {
  api,
  lanApIsolationHint,
  lanScanTarget,
  lanTruncationHint,
  toAppError,
  type AdapterInfo,
  type AppError,
  type LanHost,
  type LanProgress,
  type LanReport,
} from '../lib/ipc'
import { t } from '../lib/i18n'

interface Props {
  adapter: AdapterInfo | null
  onNavigate: (key: NavKey) => void
}

const ICON_RADAR = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <circle cx="12" cy="12" r="8.4" stroke="currentColor" strokeWidth="1.6" />
    <circle cx="12" cy="12" r="4.4" stroke="currentColor" strokeWidth="1.4" opacity="0.6" />
    <path d="M12 12 18 6" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
    <circle cx="12" cy="12" r="1.4" fill="currentColor" />
  </svg>
)

const ICON_ALERT = (
  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" className="lan-isolation__icon">
    <path
      d="M12 3.6 21 19.6H3L12 3.6Z"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinejoin="round"
    />
    <path d="M12 9.4v4.4" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
    <circle cx="12" cy="16.8" r="0.95" fill="currentColor" />
  </svg>
)

function primaryV4(adapter: AdapterInfo) {
  return adapter.ipv4.find((e) => !e.is_apipa) ?? adapter.ipv4[0] ?? null
}

function networkLabel(adapter: AdapterInfo | null): string {
  if (!adapter) return t('未连接网络')
  const entry = primaryV4(adapter)
  if (!entry) return t('无 IPv4 地址')
  const octets = entry.address.split('.').map(Number)
  if (octets.length !== 4 || octets.some((n) => Number.isNaN(n))) return entry.address
  const ip = ((octets[0] << 24) | (octets[1] << 16) | (octets[2] << 8) | octets[3]) >>> 0
  const prefix = Math.min(32, Math.max(0, entry.prefix_len))
  const mask = prefix === 0 ? 0 : (0xffffffff << (32 - prefix)) >>> 0
  const net = ip & mask
  return `${[24, 16, 8, 0].map((s) => (net >>> s) & 255).join('.')}/${prefix}`
}

function blipPos(ip: string): { left: number; top: number } {
  const parts = ip.split('.').map(Number)
  const seed = (parts[2] ?? 0) * 131 + (parts[3] ?? 0) * 17
  const angle = (seed * 2.399) % (Math.PI * 2)
  const radius = 14 + (seed % 44)
  const left = 50 + radius * Math.cos(angle) * 0.86
  const top = 50 + radius * Math.sin(angle) * 0.86
  return {
    left: Math.max(7, Math.min(93, left)),
    top: Math.max(7, Math.min(93, top)),
  }
}

function roleOf(host: LanHost): string | null {
  if (host.is_self) return t('本机')
  if (host.is_gateway) return t('网关')
  return null
}

export default function LanView({ adapter, onNavigate }: Props) {
  const [running, setRunning] = useState(false)
  const [progress, setProgress] = useState<LanProgress | null>(null)
  const [report, setReport] = useState<LanReport | null>(null)
  const [error, setError] = useState<AppError | null>(null)
  const [cancelling, setCancelling] = useState(false)

  useEffect(() => {
    let dispose: (() => void) | undefined
    api
      .onLanProgress((payload) => {
        setProgress(payload)
        if (payload.phase === 'done' || payload.phase === 'cancelled') {
          setRunning(false)
          setCancelling(false)
        }
      })
      .then((unlisten) => {
        dispose = unlisten
      })
      .catch(() => undefined)
    return () => dispose?.()
  }, [])

  const start = useCallback(async () => {
    if (running) return
    if (!adapter) {
      setError({ code: 'NO_ADAPTER', message: t('未检测到活动网卡，请先连接以太网或 Wi-Fi') })
      return
    }
    setError(null)
    setProgress(null)
    setReport(null)
    setCancelling(false)
    setRunning(true)
    try {
      const result = await api.lanScan(adapter.id)
      setReport(result)
    } catch (e) {
      setError(toAppError(e))
    } finally {
      setRunning(false)
    }
  }, [running, adapter])

  const cancel = useCallback(async () => {
    setCancelling(true)
    try {
      await api.cancelLan()
    } catch {
      setCancelling(false)
    }
  }, [])

  const hosts = useMemo(() => report?.hosts ?? progress?.hosts ?? [], [report, progress])
  const scanned = report?.scanned ?? progress?.scanned ?? 0
  const total = report?.total ?? progress?.total ?? 0
  // 大网段被裁剪时 total 是理论可用地址数，进度分母应取实际计划扫描数
  const scanTarget = report
    ? lanScanTarget(report)
    : progress
      ? lanScanTarget(progress)
      : total
  const percent =
    running && scanTarget > 0 ? Math.max(4, (scanned / scanTarget) * 100) : report ? 100 : 0
  const others = useMemo(
    () => hosts.filter((h) => !h.is_self && !h.is_gateway).length,
    [hosts],
  )
  const subnet = report?.subnet ?? networkLabel(adapter)
  const truncateHint = report ? lanTruncationHint(report) : null
  const apHint = report ? lanApIsolationHint(report) : null

  return (
    <div className="lan-view">
      <section className="panel lan-hero">
        <div className="panel__body lan-hero__body">
          <div className="lan-hero__text">
            <div className="lan-hero__title">
              {ICON_RADAR}
              {t('同网段设备发现')}
              {report && (
                <span className="diag-hero__time">
                  {t('耗时 {0} ms · 存活 {1} 台', report.duration_ms, report.alive_count)}
                </span>
              )}
            </div>
            <div className="lan-hero__sub">
              {t('目标网段')} <strong>{subnet}</strong> · {t('并发 ICMP 探测 + ARP 缓存补全 MAC/厂商')}
            </div>

            {(running || report) && (
              <div className="diag-progress">
                <div className="diag-progress__bar">
                  <div className="diag-progress__fill" style={{ width: `${percent}%` }} />
                </div>
                <span className="diag-progress__text">
                  {t('{0}/{1} 已扫描 · 发现 {2} 台', scanned, scanTarget, hosts.length)}
                  {report?.truncated && t('（网段共 {0} 个可用地址）', report.total)}
                </span>
              </div>
            )}

            {truncateHint && (
              <div className="link-hint link-hint--warn lan-truncate-hint">{truncateHint}</div>
            )}
            {apHint && (
              <div className="lan-isolation">
                {ICON_ALERT}
                <div>
                  <div className="lan-isolation__title">{t('可能开启了 AP 隔离 / 客户端隔离')}</div>
                  <div className="lan-isolation__text">
                    {t('{0}。路由器「AP 隔离」「访客网络」或企业 VLAN 会导致同网段设备互不可见。', apHint)}
                  </div>
                </div>
              </div>
            )}
            {report && !report.cancelled && others === 0 && !apHint && (
              <div className="link-hint link-hint--info" style={{ marginTop: 10 }}>
                {t('仅发现本机与网关，其余设备可能开启了防火墙，或路由器启用了 AP 隔离。')}
              </div>
            )}
            {!adapter && (
              <div className="link-hint link-hint--bad" style={{ marginTop: 10 }}>
                {t('未连接以太网或 Wi-Fi，无法确定扫描网段。')}
                <button className="link-inline-btn" onClick={() => onNavigate('diagnose')}>
                  {t('去诊断原因')}
                </button>
              </div>
            )}
          </div>

          <div className="lan-hero__side">
            <div className={`radar${running ? ' is-scanning' : ''}`}>
              <span className="radar__ring radar__ring--1" />
              <span className="radar__ring radar__ring--2" />
              <span className="radar__ring radar__ring--3" />
              <span className="radar__sweep" />
              {hosts.slice(0, 14).map((host) => {
                const pos = blipPos(host.ip)
                return (
                  <span
                    key={host.ip}
                    className={`radar__blip${host.is_self ? ' is-self' : host.is_gateway ? ' is-gateway' : ''}`}
                    style={{ left: `${pos.left}%`, top: `${pos.top}%` }}
                    title={host.ip}
                  />
                )
              })}
            </div>
            {running ? (
              <button className="btn btn--ghost" onClick={cancel} disabled={cancelling}>
                {cancelling ? t('正在停止…') : t('停止扫描')}
              </button>
            ) : (
              <button className="btn btn--primary" onClick={start} disabled={!adapter}>
                {t('开始扫描')}
              </button>
            )}
          </div>
        </div>
        {error && (
          <div className="error-bar" style={{ marginBottom: 14 }}>
            <div>
              <div>{error.message}</div>
              {error.detail && <div className="error-bar__detail">{error.detail}</div>}
            </div>
          </div>
        )}
      </section>

      <section className="panel">
        <div className="panel__head">
          <div className="panel__title">{t('设备列表')}</div>
          <span className="overview-lower__count">
            {report
              ? report.cancelled
                ? t('已取消')
                : t('存活 {0} 台', report.alive_count)
              : running
                ? t('扫描中')
                : t('待扫描')}
          </span>
        </div>
        <div className="panel__body">
          {hosts.length === 0 ? (
            <div className="empty">
              <div className="empty__title">
                {running ? t('正在探测网段…') : t('尚未扫描')}
              </div>
              <div className="empty__hint">
                {running
                  ? t('已发现的设备会实时出现在下方列表与雷达图中。')
                  : t('扫描会并发探测网段内每个地址，并读取 ARP 缓存补全 MAC 与厂商信息。')}
              </div>
            </div>
          ) : (
            <div className="lan-table-scroll">
              <div className="lan-table-head">
                <span>{t('地址')}</span>
                <span>MAC</span>
                <span>{t('厂商')}</span>
                <span>{t('主机名')}</span>
                <span className="lan-col-rtt">{t('延迟')}</span>
              </div>
              <ul className="lan-list">
                {hosts.map((host) => {
                  const role = roleOf(host)
                  return (
                    <li className="lan-row" key={host.ip}>
                      <span className="lan-ip">
                        {host.ip}
                        {role && <span className="tag">{role}</span>}
                      </span>
                      <span className="lan-mac">{host.mac ?? '—'}</span>
                      <span className="lan-vendor">{host.vendor ?? t('未知')}</span>
                      <span className="lan-name">{host.hostname ?? '—'}</span>
                      <span className="lan-rtt">
                        {host.is_self ? t('本机') : host.rtt_ms == null ? '—' : `${host.rtt_ms} ms`}
                      </span>
                    </li>
                  )
                })}
              </ul>
            </div>
          )}
        </div>
      </section>
    </div>
  )
}
