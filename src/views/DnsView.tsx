import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import ScoreRing from '../components/ScoreRing'
import { loadSettings } from '../lib/settings'
import {
  api,
  DNS_PAIRS,
  queryIsAdmin,
  toAppError,
  type BenchProgress,
  type BenchReport,
  type DnsScore,
  type DnsSnapshot,
  type AppError,
} from '../lib/ipc'
import { t, tb } from '../lib/i18n'

interface Props {
  snapshot: DnsSnapshot | null
  loading: boolean
  error: AppError | null
  onRefresh: () => void
}

interface Notice {
  kind: 'ok' | 'warn'
  title: string
  text?: string
  action?: { label: string; run: () => void }
}

const ICON_SERVER = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <rect x="3" y="4" width="18" height="7" rx="2" stroke="currentColor" strokeWidth="1.7" />
    <rect x="3" y="13" width="18" height="7" rx="2" stroke="currentColor" strokeWidth="1.7" />
    <path d="M7 7.5h.01M7 16.5h.01" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" />
  </svg>
)

const ICON_SPARK = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <path
      d="M12 3l1.9 5.6L19.5 10l-5.6 1.9L12 17.5l-1.9-5.6L4.5 10l5.6-1.4L12 3z"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinejoin="round"
    />
  </svg>
)

const ICON_PLAY = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <path d="M8 5.5v13l10-6.5-10-6.5z" fill="currentColor" />
  </svg>
)

const CROWN = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" className="crown">
    <path
      d="M4 17h16l1-9-4.5 3.5L12 5 7.5 11.5 3 8l1 9z"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinejoin="round"
    />
  </svg>
)

const ICON_LOCK = (
  <svg width="16" height="16" viewBox="0 0 24 24" fill="none">
    <rect x="4.5" y="10.5" width="15" height="9.5" rx="2.5" stroke="currentColor" strokeWidth="1.7" />
    <path d="M8 10.5V8a4 4 0 1 1 8 0v2.5" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
    <path d="M12 14.5v2" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" />
  </svg>
)

/** 提权失败原因：detail 里是后端给的具体原因（如「用户取消了 UAC 提权请求」），缺失时退回 message */
function elevateText(err: AppError): string {
  const detail = err.detail?.trim()
  return detail ? detail : err.message
}

function fmtSpeed(bps: number): string {
  if (!bps) return '—'
  const mbps = bps / 1_000_000
  if (mbps >= 1000) return `${(mbps / 1000).toFixed(1)} Gbps`
  return `${mbps.toFixed(0)} Mbps`
}

function latTone(ms: number): 'good' | 'mid' | 'warn' | 'bad' {
  if (ms <= 0) return 'bad'
  if (ms < 25) return 'good'
  if (ms < 60) return 'mid'
  if (ms < 120) return 'warn'
  return 'bad'
}

function scoreTone(score: number): 'high' | 'mid' | 'low' {
  if (score >= 75) return 'high'
  if (score >= 50) return 'mid'
  return 'low'
}

function barWidth(ms: number, maxAvg: number): number {
  if (ms <= 0) return 100
  return Math.max(8, Math.min(100, (ms / maxAvg) * 100))
}

function reasonFor(row: DnsScore): string {
  const parts = [t('平均 {0} ms', row.avg_ms.toFixed(1))]
  if (row.jitter_ms < 6) parts.push(t('抖动极小'))
  else if (row.jitter_ms < 16) parts.push(t('抖动稳定'))
  else parts.push(t('抖动偏大'))
  if (row.loss === 0) parts.push(t('零丢包'))
  else parts.push(t('丢包 {0}%', row.loss.toFixed(0)))
  return parts.join(' · ')
}

export default function DnsView({ snapshot, loading, error, onRefresh }: Props) {
  const [running, setRunning] = useState(false)
  const [cancelling, setCancelling] = useState(false)
  const [progress, setProgress] = useState<BenchProgress | null>(null)
  const [report, setReport] = useState<BenchReport | null>(null)
  const [busyIp, setBusyIp] = useState<string | null>(null)
  const [restoring, setRestoring] = useState(false)
  const [flushBusy, setFlushBusy] = useState(false)
  const [actionError, setActionError] = useState<AppError | null>(null)
  const [notice, setNotice] = useState<Notice | null>(null)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [pickerOpen, setPickerOpen] = useState(false)
  const [settings, setSettings] = useState(() => loadSettings())
  const [adminProbe, setAdminProbe] = useState<boolean | null>(null)
  const [prompt, setPrompt] = useState<{ ip: string | null } | null>(null)
  const [elevating, setElevating] = useState(false)
  const [elevateError, setElevateError] = useState<AppError | null>(null)
  const pickerRef = useRef<HTMLDivElement | null>(null)

  // 本地探测结果优先（可覆盖首屏快照里过期的 is_admin）；null 表示尚未确认
  const isAdmin: boolean | null = adminProbe ?? snapshot?.is_admin ?? null

  const activeAdapter = useMemo(() => {
    const id = selectedId ?? snapshot?.active_id
    return (
      snapshot?.adapters.find((a) => a.id === id) ??
      snapshot?.adapters.find((a) => a.id === snapshot.active_id) ??
      null
    )
  }, [snapshot, selectedId])

  const adapters = useMemo(
    () => snapshot?.adapters.filter((a) => a.kind !== 'tunnel' && a.kind !== 'loopback') ?? [],
    [snapshot],
  )

  useEffect(() => {
    if (!selectedId && snapshot?.active_id) setSelectedId(snapshot.active_id)
  }, [snapshot, selectedId])

  // 进入页面与窗口重新获得焦点时刷新权限（UAC 弹窗会夺焦，回到本窗口时重新确认）
  useEffect(() => {
    let alive = true
    const probe = () => {
      queryIsAdmin()
        .then((value) => {
          if (alive) setAdminProbe(value)
        })
        .catch(() => {
          /* app_is_admin 尚未注册或调用失败时，回落到 DnsSnapshot.is_admin */
        })
    }
    probe()
    window.addEventListener('focus', probe)
    return () => {
      alive = false
      window.removeEventListener('focus', probe)
    }
  }, [])

  // 已确认是管理员后，之前打开的提权弹层与失败原因都没有意义了
  useEffect(() => {
    if (isAdmin === true) {
      setPrompt(null)
      setElevateError(null)
    }
  }, [isAdmin])

  useEffect(() => {
    if (!pickerOpen) return
    const onPointerDown = (event: MouseEvent) => {
      if (pickerRef.current && !pickerRef.current.contains(event.target as Node)) {
        setPickerOpen(false)
      }
    }
    document.addEventListener('mousedown', onPointerDown)
    return () => document.removeEventListener('mousedown', onPointerDown)
  }, [pickerOpen])

  const candidateCount = settings.dnsCandidates.length
  const planText = t(
    '{0} 个解析器 × 5 域名 × {1} 轮 = {2} 次查询',
    candidateCount,
    settings.dnsRounds,
    candidateCount * 5 * settings.dnsRounds,
  )

  useEffect(() => {
    let dispose: (() => void) | undefined
    api
      .onDnsProgress((payload) => {
        setProgress(payload)
        if (payload.phase === 'running') {
          setRunning(true)
        } else {
          setRunning(false)
          setCancelling(false)
        }
      })
      .then((unlisten) => {
        dispose = unlisten
      })
      .catch(() => {
        /* 事件通道不可用时不阻塞主流程 */
      })
    return () => dispose?.()
  }, [])

  const rows = useMemo(() => {
    if (report && !running) return report.results
    if (progress?.results.length) return progress.results
    return report?.results ?? []
  }, [report, progress, running])

  const recommended = useMemo(() => rows.find((r) => r.recommended) ?? null, [rows])

  const maxAvg = useMemo(
    () => Math.max(12, ...rows.map((r) => r.avg_ms)) || 12,
    [rows],
  )

  /** 触发提权重启：成功则由新实例接管（当前实例退出），失败则保留界面并展示后端原因 */
  const elevate = useCallback(async () => {
    if (elevating) return
    setElevating(true)
    setElevateError(null)
    setActionError(null)
    try {
      await api.relaunchElevated()
      setPrompt(null)
      setNotice({ kind: 'ok', title: t('正在以管理员身份重启，请稍候…'), text: t('重启后需重新选择并应用 DNS') })
    } catch (e) {
      setElevateError(toAppError(e))
      setElevating(false)
    }
  }, [elevating])

  const describeError = useCallback((e: unknown) => {
    const err = toAppError(e)
    if (err.code === 'NEED_ADMIN') {
      // 后端判定权限不足时不再把原始错误抛给用户，直接引导提权
      setPrompt({ ip: null })
      return
    }
    setActionError(err)
    setNotice(null)
  }, [])

  useEffect(() => {
    if (notice?.kind !== 'ok') return
    const timer = window.setTimeout(() => setNotice(null), 6000)
    return () => window.clearTimeout(timer)
  }, [notice])

  const start = useCallback(async () => {
    if (running) return
    const current = loadSettings()
    setSettings(current)
    setActionError(null)
    setProgress(null)
    setReport(null)
    setCancelling(false)
    setRunning(true)
    try {
      const result = await api.benchmark(current.dnsRounds, current.dnsCandidates)
      setReport(result)
    } catch (e) {
      describeError(e)
    } finally {
      setRunning(false)
    }
  }, [running, describeError])

  const cancel = useCallback(async () => {
    setCancelling(true)
    try {
      await api.cancel()
    } catch {
      setCancelling(false)
    }
  }, [])

  const apply = useCallback(
    async (ip: string) => {
      if (!activeAdapter) {
        setActionError({ code: 'NO_ADAPTER', message: t('未找到活动网卡，请确认已连接以太网或 Wi-Fi') })
        return
      }
      if (isAdmin !== true) {
        // 非管理员：不调用 dns_apply（避免拿到原始 NEED_ADMIN 错误），先引导提权
        setElevateError(null)
        setPrompt({ ip })
        return
      }
      const secondary = DNS_PAIRS[ip]
      const servers = secondary ? [ip, secondary] : [ip]
      setBusyIp(ip)
      setActionError(null)
      setNotice(null)
      try {
        const result = await api.applyDns(activeAdapter.id, servers)
        setNotice({
          kind: 'ok',
          title: t('DNS 已生效'),
          text: t('{0} → {1}（已回读校验）', result.adapter_name, result.applied.join(' / ')),
        })
        onRefresh()
      } catch (e) {
        describeError(e)
      } finally {
        setBusyIp(null)
      }
    },
    [activeAdapter, isAdmin, onRefresh, describeError],
  )

  const restore = useCallback(async () => {
    if (!activeAdapter) return
    if (isAdmin !== true) {
      setElevateError(null)
      setPrompt({ ip: null })
      return
    }
    setRestoring(true)
    setActionError(null)
    setNotice(null)
    try {
      const result = await api.restoreDns(activeAdapter.id)
      setNotice({
        kind: 'ok',
        title: t('已恢复修改前配置'),
        text: result.actual.length
          ? t('当前 DNS：{0}', result.actual.join(' / '))
          : t('已恢复为自动获取'),
      })
      onRefresh()
    } catch (e) {
      describeError(e)
    } finally {
      setRestoring(false)
    }
  }, [activeAdapter, isAdmin, onRefresh, describeError])

  const flushDns = useCallback(async () => {
    setFlushBusy(true)
    setActionError(null)
    setNotice(null)
    try {
      await api.flushDns()
      setNotice({
        kind: 'ok',
        title: t('DNS 缓存已刷新'),
        text: t('已执行 ipconfig /flushdns，本机 DNS 解析缓存已清空。'),
      })
    } catch (e) {
      describeError(e)
    } finally {
      setFlushBusy(false)
    }
  }, [describeError])

  const percent = progress && progress.total > 0 ? (progress.completed / progress.total) * 100 : running ? 4 : 0

  const totalRounds = Math.max(1, progress?.total_rounds ?? settings.dnsRounds)
  const currentRound = Math.min(Math.max(1, progress?.round ?? 1), totalRounds)
  const queriesPerRound = Math.max(
    1,
    Math.round((progress?.total ?? candidateCount * 5 * totalRounds) / totalRounds),
  )
  const roundDone = progress
    ? Math.min(queriesPerRound, Math.max(0, progress.completed - (currentRound - 1) * queriesPerRound))
    : 0
  const totalQueries = progress?.total ?? candidateCount * 5 * totalRounds

  return (
    <div className="dns-view">
      {/* 非管理员权限提示条：管理员模式下整块不渲染 */}
      {isAdmin === false && (
        <section className="priv-banner" role="status">
          <span className="priv-banner__icon">{ICON_LOCK}</span>
          <div className="priv-banner__text">
            <div className="priv-banner__title">{t('当前为非管理员权限，无法写入系统 DNS')}</div>
            <div className="priv-banner__hint">
              {t('DNS 测速与推荐不受影响；应用或还原系统 DNS 需要以管理员身份重启本程序，重启后需重新选择并应用 DNS。')}
            </div>
            {elevateError && <div className="priv-banner__error">{elevateText(elevateError)}</div>}
          </div>
          <div className="priv-banner__actions">
            <button className="btn btn--sm btn--primary" onClick={() => void elevate()} disabled={elevating}>
              {elevating ? (
                <>
                  <span className="btn__spin" />
                  {t('正在请求提权…')}
                </>
              ) : (
                t('以管理员身份重启')
              )}
            </button>
          </div>
        </section>
      )}

      <section className="dns-hero">
        <div className="panel current-card">
          <div className="panel__head">
            <div className="panel__title">
              {ICON_SERVER}
              {t('当前系统 DNS')}
            </div>
            {activeAdapter && (
              <span className="badge">{activeAdapter.dns_static ? t('手动配置') : t('自动获取 (DHCP)')}</span>
            )}
          </div>
          <div className="panel__body">
            {loading && !activeAdapter ? (
              <>
                <div className="skeleton" style={{ margin: 0 }} />
                <div className="skeleton" style={{ margin: 0, height: 62 }} />
              </>
            ) : activeAdapter ? (
              <>
                <div className="adapter-line">
                  <div className="picker" ref={pickerRef}>
                    <button
                      className="picker__btn"
                      onClick={() => setPickerOpen((v) => !v)}
                      disabled={adapters.length < 2}
                      aria-haspopup="listbox"
                      aria-expanded={pickerOpen}
                      title={adapters.length > 1 ? t('切换目标网卡') : undefined}
                    >
                      <span className="adapter-name">{tb(activeAdapter.name)}</span>
                      {adapters.length > 1 && (
                        <svg
                          width="12"
                          height="12"
                          viewBox="0 0 24 24"
                          fill="none"
                          className={`picker__chev${pickerOpen ? ' is-open' : ''}`}
                        >
                          <path
                            d="m6 9 6 6 6-6"
                            stroke="currentColor"
                            strokeWidth="2"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                          />
                        </svg>
                      )}
                    </button>
                    {pickerOpen && (
                      <div className="picker__menu" role="listbox">
                        {adapters.map((item) => (
                          <button
                            key={item.id}
                            role="option"
                            aria-selected={item.id === activeAdapter.id}
                            className={`picker__item${item.id === activeAdapter.id ? ' is-active' : ''}`}
                            onClick={() => {
                              setSelectedId(item.id)
                              setPickerOpen(false)
                            }}
                          >
                            <span>{tb(item.name)}</span>
                            <span className="picker__meta">
                              {item.ipv4[0]?.address ?? t('无地址')}
                              {item.up ? '' : t(' · 已断开')}
                            </span>
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                  <span className={`badge${activeAdapter.up ? ' badge--live' : ''}`}>
                    {activeAdapter.up ? t('链路已连接') : t('链路断开')}
                  </span>
                  <span className="badge">
                    {activeAdapter.kind === 'wifi' ? 'Wi-Fi' : activeAdapter.kind === 'ethernet' ? t('以太网') : t('其他')}
                  </span>
                </div>

                <div className="meta-grid">
                  <div className="meta-item">
                    <div className="meta-item__label">{t('IPv4 地址')}</div>
                    <div className="meta-item__value">
                      {activeAdapter.ipv4[0]
                        ? `${activeAdapter.ipv4[0].address}/${activeAdapter.ipv4[0].prefix_len}`
                        : t('未分配')}
                    </div>
                  </div>
                  <div className="meta-item">
                    <div className="meta-item__label">{t('默认网关')}</div>
                    <div className="meta-item__value">{activeAdapter.gateways[0] ?? '—'}</div>
                  </div>
                  <div className="meta-item">
                    <div className="meta-item__label">{t('链路速率')}</div>
                    <div className="meta-item__value">{fmtSpeed(activeAdapter.link_speed_bps)}</div>
                  </div>
                </div>

                <div>
                  <div className="meta-item__label" style={{ marginBottom: 7 }}>
                    {t('已配置的 DNS')}
                  </div>
                  <div className="dns-chips">
                    {activeAdapter.dns.length ? (
                      activeAdapter.dns.map((ip) => (
                        <span className="dns-chip" key={ip}>
                          <span className="dns-chip__dot" />
                          {ip}
                        </span>
                      ))
                    ) : (
                      <span className="dns-chip dns-chip--empty">
                        <span
                          className="dns-chip__dot"
                          style={{ background: 'var(--text-4)', boxShadow: 'none' }}
                        />
                        {t('未显式配置，依赖 DHCP 下发')}
                      </span>
                    )}
                  </div>
                </div>

                <div className="hero-actions">
                  <button
                    className="btn btn--ghost btn--sm"
                    onClick={restore}
                    disabled={restoring || busyIp !== null || flushBusy}
                  >
                    {restoring ? t('还原中…') : t('恢复修改前配置')}
                  </button>
                  <button
                    className="btn btn--ghost btn--sm"
                    onClick={() => void flushDns()}
                    disabled={flushBusy || restoring || busyIp !== null}
                    title={t('执行 ipconfig /flushdns')}
                  >
                    {flushBusy ? t('刷新中…') : t('刷新 DNS 缓存')}
                  </button>
                  <span className="hero-actions__hint">
                    {isAdmin === null
                      ? t('正在检测运行权限…')
                      : isAdmin
                        ? t('当前已具备管理员权限')
                        : t('普通权限：仅可测试，写入需提权')}
                  </span>
                </div>
              </>
            ) : (
              <div className="empty">
                <div className="empty__title">{t('未检测到活动网卡')}</div>
                <div className="empty__hint">
                  {t('请连接以太网或 Wi-Fi 后点击刷新；若网卡被禁用，需要在系统设置中启用。')}
                </div>
                <button className="btn btn--sm" onClick={onRefresh}>
                  {t('重新读取')}
                </button>
              </div>
            )}
          </div>
        </div>

        <div className="panel recommend-card">
          <div className="panel__head">
            <div className="panel__title">
              {ICON_SPARK}
              {t('推荐 DNS')}
            </div>
            {report && <span className="badge">{t('{0} ms 完成', report.duration_ms)}</span>}
          </div>
          <div className="panel__body">
            {recommended ? (
              <>
                <ScoreRing score={recommended.score} />
                <div className="reco-body">
                  <div className="reco-name">{tb(recommended.name)}</div>
                  <div className="reco-ip">{recommended.ip}</div>
                  <div className="reco-reason">{reasonFor(recommended)}</div>
                </div>
                <button
                  className="btn btn--primary"
                  onClick={() => apply(recommended.ip)}
                  disabled={busyIp !== null || recommended.success === 0}
                >
                  {busyIp === recommended.ip ? (
                    <>
                      <span className="btn__spin" />
                      {t('应用中…')}
                    </>
                  ) : (
                    t('应用到系统')
                  )}
                </button>
              </>
            ) : (
              <div className="reco-empty">
                <ScoreRing score={0} muted />
                <div>{running ? t('正在评估候选 DNS…') : t('还没有测试结果')}</div>
                <div className="reco-reason">
                  {t('完成一次测试后，这里会给出延迟最低、波动最稳的 DNS，并支持一键写入系统。')}
                </div>
              </div>
            )}
          </div>
        </div>
      </section>

      <section className="panel">
        <div className="toolbar">
          <div className="toolbar__left">
            <button className="btn btn--primary" onClick={start} disabled={running || loading}>
              {running ? (
                <>
                  <span className="btn__spin" />
                  {t('测试中…')}
                </>
              ) : (
                <>
                  {ICON_PLAY}
                  {t('开始测试')}
                </>
              )}
            </button>
            {running && (
              <button className="btn btn--ghost btn--sm" onClick={cancel} disabled={cancelling}>
                {cancelling ? t('正在取消…') : t('取消')}
              </button>
            )}
            <span className={`status-line${running ? ' status-line--live' : ''}`}>
              {running && <span className="pulse-dot" />}
              {running
                ? t('第 {0}/{1} 轮 · {2}/{3} 次查询', currentRound, totalRounds, progress?.completed ?? 0, totalQueries)
                : report
                  ? t(
                      report.cancelled
                        ? '已取消 · {0} 次查询 · 失败 {1} · 用时 {2} ms'
                        : '{0} 次查询 · 失败 {1} · 用时 {2} ms',
                      report.total_queries,
                      report.failed_queries,
                      report.duration_ms,
                    )
                  : t('准备就绪')}
            </span>
            {notice && (
              <span className={`status-line status-line--${notice.kind}`}>
                <span className={`notice-dot notice-dot--${notice.kind}`} />
                <strong>{notice.title}</strong>
                {notice.text ? ` · ${notice.text}` : ''}
              </span>
            )}
          </div>
          <div className="toolbar__right">
            {notice ? (
              <>
                {notice.action && (
                  <button className="btn btn--sm btn--primary" onClick={() => notice.action?.run()}>
                    {notice.action.label}
                  </button>
                )}
                <button className="btn btn--sm btn--ghost" onClick={() => setNotice(null)}>
                  {t('关闭')}
                </button>
              </>
            ) : (
              <span className="status-line">{planText}</span>
            )}
          </div>
        </div>

        {running && (
          <div className="dns-progress">
            <div className="dns-progress__head">
              <span className="dns-progress__round">
                {t('第 ')}<b>{currentRound}</b> / {totalRounds} {t('轮')}
              </span>
              <span className="dns-progress__meta">
                {t('本轮 ')}<b>{roundDone}</b> / {queriesPerRound} {t('次')}
              </span>
              <span className="dns-progress__meta">
                {t('总计 ')}<b>{progress?.completed ?? 0}</b> / {totalQueries} {t('次')}
              </span>
              <span className="dns-progress__meta dns-progress__meta--time">
                {t('已用 {0} s', ((progress?.elapsed_ms ?? 0) / 1000).toFixed(1))}
              </span>
            </div>
            <div className="dns-progress__bar">
              <div className="dns-progress__fill" style={{ width: `${percent}%` }} />
            </div>
            <div className="dns-progress__pips">
              {Array.from({ length: totalRounds }, (_, index) => {
                const roundNo = index + 1
                const state = roundNo < currentRound ? 'done' : roundNo === currentRound ? 'active' : 'idle'
                return (
                  <span
                    key={roundNo}
                    className={`dns-pip dns-pip--${state}`}
                    title={t('第 {0} 轮', roundNo)}
                  />
                )
              })}
            </div>
          </div>
        )}

        {(actionError || error) && (
          <div className="error-bar">
            <div>
              <div>{actionError?.message ?? error?.message}</div>
              {(actionError?.detail || error?.detail) && (
                <div className="error-bar__detail">{actionError?.detail ?? error?.detail}</div>
              )}
            </div>
          </div>
        )}

        <div className="table-head">
          <span>{t('排名')}</span>
          <span>{t('DNS 服务器')}</span>
          <span>{t('平均延迟')}</span>
          <span>{t('抖动')}</span>
          <span>{t('丢包')}</span>
          <span>{t('评分')}</span>
          <span style={{ textAlign: 'right' }}>{t('操作')}</span>
        </div>

        <div className="results">
          {rows.length === 0 && running && (
            <div style={{ padding: '14px 0' }}>
              {[0, 1, 2, 3, 4].map((i) => (
                <div className="skeleton" key={i} style={{ marginBottom: 10 }} />
              ))}
            </div>
          )}

          {rows.length === 0 && !running && (
            <div className="empty">
              <div className="empty__title">{t('尚未开始测试')}</div>
              <div className="empty__hint">
                {t('将向 {0} 个候选解析器并发发起真实 DNS 查询，按平均延迟、抖动与丢包加权评分，', candidateCount)}
                {t('并自动标记当前配置以便对比。')}
              </div>
              <button className="btn btn--primary" onClick={start} disabled={loading}>
                {ICON_PLAY}
                {t('开始测试')}
              </button>
            </div>
          )}

          {rows.map((row, index) => (
            <div
              key={row.id}
              className={`result-row${row.recommended ? ' result-row--best' : ''}${
                row.success === 0 ? ' result-row--dead' : ''
              }`}
              style={{ animationDelay: `${Math.min(index, 10) * 22}ms` }}
            >
              <div className={`rank${index === 0 ? ' rank--1' : ''}`}>
                {index === 0 && CROWN}
                <span>{String(index + 1).padStart(2, '0')}</span>
              </div>

              <div className="srv">
                <span className="srv__avatar">{row.name.replace(/[^\u4e00-\u9fa5A-Za-z]/g, '').slice(0, 1) || 'D'}</span>
                <div className="srv__text">
                  <div className="srv__name">{tb(row.name)}</div>
                  <div className="srv__meta">
                    <span>{row.ip}</span>
                    <span className={`tag${row.group === '当前配置' ? ' tag--sys' : ''}`}>{t(row.group)}</span>
                    {row.success > 0 && <span>min {row.min_ms.toFixed(1)} ms</span>}
                  </div>
                </div>
              </div>

              <div className="lat-wrap">
                <span className="metric">{row.success > 0 ? `${row.avg_ms.toFixed(1)} ms` : t('超时')}</span>
                <div className="lat-bar">
                  <span
                    className={`lat-bar__fill lat-bar__fill--${latTone(row.avg_ms)}`}
                    style={{ width: `${barWidth(row.avg_ms, maxAvg)}%` }}
                  />
                </div>
              </div>

              <div className="metric metric--muted">
                {row.success > 0 ? `±${row.jitter_ms.toFixed(1)}` : '—'}
              </div>
              <div className="metric metric--muted">{row.loss === 0 ? '0%' : `${row.loss.toFixed(0)}%`}</div>
              <div className="score-cell">
                <span className={`score-num score-num--${scoreTone(row.score)}`}>
                  {row.success > 0 ? Math.round(row.score) : '—'}
                </span>
              </div>
              <div className="row-actions">
                <button
                  className="btn btn--sm"
                  onClick={() => apply(row.ip)}
                  disabled={busyIp !== null || row.success === 0}
                >
                  {busyIp === row.ip ? t('应用中…') : t('应用')}
                </button>
              </div>
            </div>
          ))}

          {running && rows.length > 0 && <div className="scanline" />}
        </div>
      </section>

      {/* 提权确认弹层：非管理员点击「应用/还原」时出现，UAC 取消后保留可重试 */}
      {prompt && (
        <div
          className="priv-modal"
          role="dialog"
          aria-modal="true"
          aria-labelledby="priv-modal-title"
          onClick={() => {
            if (!elevating) setPrompt(null)
          }}
        >
          <div className="priv-modal__card" onClick={(event) => event.stopPropagation()}>
            <div className="priv-modal__title" id="priv-modal-title">
              {ICON_LOCK}
              {t('需要管理员权限')}
            </div>
            <div className="priv-modal__body">
              {prompt.ip ? (
                <p>
                  {t('写入系统 DNS（')}<span className="priv-modal__ip">{prompt.ip}</span>
                  {t('）需要管理员权限，普通权限下无法修改网络适配器的 DNS 设置。')}
                </p>
              ) : (
                <p>{t('应用或还原系统 DNS 需要管理员权限，普通权限下无法修改网络适配器的 DNS 设置。')}</p>
              )}
            </div>
            <div className="priv-modal__note">
              {t('点击下方按钮后，程序将通过 UAC 以管理员身份重新启动，当前窗口随即退出；重启后需重新选择并应用 DNS。若在')}
              {t('UAC 弹窗中选择「否」，程序会留在当前页面，可继续测速。')}
            </div>
            {elevateError && <div className="priv-modal__error">{elevateText(elevateError)}</div>}
            <div className="priv-modal__actions">
              <button className="btn btn--ghost btn--sm" onClick={() => setPrompt(null)} disabled={elevating}>
                {t('暂不')}
              </button>
              <button className="btn btn--primary btn--sm" onClick={() => void elevate()} disabled={elevating}>
                {elevating ? (
                  <>
                    <span className="btn__spin" />
                    {t('正在请求提权…')}
                  </>
                ) : (
                  t('以管理员身份重启')
                )}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}
