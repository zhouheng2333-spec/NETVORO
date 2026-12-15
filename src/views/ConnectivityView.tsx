import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  api,
  toAppError,
  type AppError,
  type ConnProgress,
  type ConnReport,
  type ConnResult,
} from '../lib/ipc'
import { t, tb } from '../lib/i18n'

/** 每个站点的探测轮次（与后端一致） */
const ROUNDS = 5
/** 后端默认站点总数，进度未知时用于兜底展示 */
const DEFAULT_TOTAL = 20
/** 分组展示顺序，未列出的分组排在后面 */
const PREFERRED_GROUPS = ['中国', '日本', '美国', '全球']

const ICON_HUB = (
  <svg width="14" height="14" viewBox="0 0 24 24" fill="none">
    <circle cx="12" cy="12" r="2.6" stroke="currentColor" strokeWidth="1.7" />
    <circle cx="4.8" cy="6.2" r="1.9" stroke="currentColor" strokeWidth="1.6" />
    <circle cx="19.2" cy="6.2" r="1.9" stroke="currentColor" strokeWidth="1.6" />
    <circle cx="12" cy="19.6" r="1.9" stroke="currentColor" strokeWidth="1.6" />
    <path
      d="M10.1 10.4 6.3 7.6M13.9 10.4l3.8-2.8M12 14.6v3.1"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
    />
  </svg>
)

type RatingTone = 'best' | 'good' | 'fair' | 'bad' | 'muted'

const RATING_MAP: Record<string, { label: string; tone: RatingTone }> = {
  excellent: { label: '优', tone: 'best' },
  good: { label: '良', tone: 'good' },
  fair: { label: '一般', tone: 'fair' },
  poor: { label: '较差', tone: 'bad' },
  优: { label: '优', tone: 'best' },
  良: { label: '良', tone: 'good' },
  一般: { label: '一般', tone: 'fair' },
  较差: { label: '较差', tone: 'bad' },
}

function ratingOf(raw: string | null | undefined): { label: string; tone: RatingTone } {
  if (!raw) return { label: '—', tone: 'muted' }
  return RATING_MAP[raw] ?? RATING_MAP[raw.toLowerCase()] ?? { label: raw, tone: 'muted' }
}

function meanOf(values: number[]): number | null {
  const list = values.filter((value) => Number.isFinite(value))
  if (list.length === 0) return null
  return list.reduce((sum, value) => sum + value, 0) / list.length
}

function groupRank(name: string): number {
  const index = PREFERRED_GROUPS.indexOf(name)
  return index === -1 ? PREFERRED_GROUPS.length : index
}

function dotTone(ms: number): string {
  if (ms < 100) return 'fast'
  if (ms < 400) return 'good'
  return 'slow'
}

interface Dot {
  tone: string
  title: string
}

/** 单站点 5 个轮次状态点：有采样按延迟着色，丢包轮次记红，缺失轮次留空 */
function siteDots(result: ConnResult): Dot[] {
  const dots: Dot[] = []
  for (const [index, ms] of result.samples.slice(0, ROUNDS).entries()) {
    if (Number.isFinite(ms) && ms > 0) {
      dots.push({ tone: dotTone(ms), title: t('第 {0} 轮 · {1} ms', index + 1, Math.round(ms)) })
    } else {
      dots.push({ tone: 'fail', title: t('第 {0} 轮 · 超时', index + 1) })
    }
  }

  const ratio = result.loss > 1 ? result.loss / 100 : result.loss
  const lossRound = Math.round(Math.max(0, Math.min(1, ratio)) * ROUNDS)
  const failed = result.reachable
    ? Math.min(ROUNDS - dots.length, lossRound)
    : ROUNDS - dots.length
  for (let i = 0; i < failed; i += 1) {
    dots.push({ tone: 'fail', title: t('第 {0} 轮 · 超时', dots.length + 1) })
  }
  while (dots.length < ROUNDS) {
    dots.push({ tone: 'idle', title: t('无采样') })
  }
  return dots
}

function failedReason(result: ConnResult): string | undefined {
  if (result.error) return result.error
  if (result.reachable) return undefined
  if (result.status) return `HTTP ${result.status}`
  return t('连接超时或无响应')
}

function ConnRow({ result }: { result: ConnResult }) {
  const dots = siteDots(result)
  const median =
    result.reachable && result.median_ms != null ? Math.round(result.median_ms) : null
  return (
    <li className={`conn-row${result.reachable ? '' : ' is-down'}`} title={failedReason(result) ? tb(failedReason(result)!) : undefined}>
      <span className="conn-row__name">
        <span className="conn-row__label">{tb(result.name)}</span>
        <span className="conn-row__host">{result.host}</span>
      </span>
      <span className="conn-dots">
        {dots.map((dot, index) => (
          <span
            className={`conn-dot conn-dot--${dot.tone}`}
            key={`${result.id}-${index}`}
            title={dot.title}
          />
        ))}
      </span>
      <span className={`conn-ms${median == null ? ' conn-ms--down' : ''}`}>
        {median == null ? t('超时') : `${median} ms`}
      </span>
    </li>
  )
}

export default function ConnectivityView() {
  const [running, setRunning] = useState(false)
  const [progress, setProgress] = useState<ConnProgress | null>(null)
  const [report, setReport] = useState<ConnReport | null>(null)
  const [error, setError] = useState<AppError | null>(null)
  const [cancelling, setCancelling] = useState(false)
  const [hasRun, setHasRun] = useState(false)
  const runningRef = useRef(false)

  useEffect(() => {
    let dispose: (() => void) | undefined
    api
      .onConnectivityProgress((payload) => {
        setProgress(payload)
        if (payload.phase === 'done' || payload.phase === 'cancelled') {
          runningRef.current = false
          setRunning(false)
          setCancelling(false)
        }
      })
      .then((unlisten) => {
        dispose = unlisten
      })
      .catch(() => undefined)
    return () => {
      dispose?.()
      if (runningRef.current) {
        runningRef.current = false
        api.connectivityCancel().catch(() => undefined)
      }
    }
  }, [])

  const start = useCallback(async () => {
    if (runningRef.current) return
    runningRef.current = true
    setRunning(true)
    setHasRun(true)
    setError(null)
    setProgress(null)
    setReport(null)
    setCancelling(false)
    try {
      const result = await api.connectivityRun()
      setReport(result)
    } catch (e) {
      setError(toAppError(e))
    } finally {
      runningRef.current = false
      setRunning(false)
      setCancelling(false)
    }
  }, [])

  // 进入页面自动测试一次，ref 防止重复触发
  const autoStarted = useRef(false)
  useEffect(() => {
    if (autoStarted.current) return
    autoStarted.current = true
    void start()
  }, [start])

  const cancel = useCallback(async () => {
    setCancelling(true)
    try {
      await api.connectivityCancel()
    } catch {
      setCancelling(false)
    }
  }, [])

  const results = report?.results ?? progress?.results ?? []
  const total = report?.total ?? progress?.total ?? DEFAULT_TOTAL
  const completed = report ? results.length : progress?.completed ?? 0
  const reachableCount = report?.reachable ?? results.filter((item) => item.reachable).length
  const avgMs =
    report?.avg_ms ??
    meanOf(
      results
        .filter((item) => item.reachable && item.median_ms != null)
        .map((item) => item.median_ms as number),
    )
  const rating = ratingOf(report?.rating)
  const elapsedSec = ((report?.duration_ms ?? progress?.elapsed_ms ?? 0) / 1000).toFixed(1)
  const percent = report ? 100 : running && total > 0 ? Math.max(4, (completed / total) * 100) : 0

  const groups = useMemo(() => {
    const buckets = new Map<string, ConnResult[]>()
    for (const item of results) {
      const list = buckets.get(item.group) ?? []
      list.push(item)
      buckets.set(item.group, list)
    }
    const names = new Set<string>()
    if (report) {
      report.groups.forEach((name) => names.add(name))
    } else if (running && results.every((item) => PREFERRED_GROUPS.includes(item.group))) {
      // 首轮结果尚未返回时先按默认分组占位，返回未知分组名则不再补占位
      PREFERRED_GROUPS.forEach((name) => names.add(name))
    }
    buckets.forEach((_, name) => names.add(name))

    return Array.from(names)
      .sort((a, b) => groupRank(a) - groupRank(b) || a.localeCompare(b, 'zh-Hans-CN'))
      .map((name) => {
        const rows = buckets.get(name) ?? []
        return {
          name,
          rows,
          reachable: rows.filter((item) => item.reachable).length,
          avg: meanOf(
            rows
              .filter((item) => item.reachable && item.median_ms != null)
              .map((item) => item.median_ms as number),
          ),
        }
      })
  }, [results, report, running])

  const statusText = error
    ? t('测试失败，请查看错误信息后重试')
    : running
      ? t('正在探测 {0} 个站点，已完成 {1} 个', total, completed)
      : report
        ? report.cancelled
          ? t('已取消，保留 {0} 个已完成结果', results.length)
          : t('完成：{0}/{1} 个站点可达', reachableCount, total)
        : t('待测试')

  return (
    <div className="conn-view">
      <section className="panel conn-hero">
        <div className="panel__body conn-hero__body">
          <div className="conn-hero__main">
            <div className="conn-hero__title">
              {ICON_HUB}
              {t('连通性总览')}
              {report && (
                <span className="diag-hero__time">
                  {t('耗时 {0} s', (report.duration_ms / 1000).toFixed(1))}
                </span>
              )}
              {report?.cancelled && <span className="badge badge--warn">{t('已取消')}</span>}
            </div>

            <div className="conn-stats">
              <div className="conn-stat">
                <span className="conn-stat__label">{t('可达')}</span>
                <span className="conn-stat__value">
                  {reachableCount}
                  <span className="conn-stat__unit">/ {total}</span>
                </span>
              </div>
              <div className="conn-stat">
                <span className="conn-stat__label">{t('平均延迟')}</span>
                <span className="conn-stat__value">
                  {avgMs == null ? '—' : Math.round(avgMs)}
                  <span className="conn-stat__unit">ms</span>
                </span>
              </div>
              <div className="conn-stat">
                <span className="conn-stat__label">{t('评级')}</span>
                <span className={`conn-rating conn-rating--${rating.tone}`}>{t(rating.label)}</span>
              </div>
            </div>

            {(running || report || progress) && (
              <div className="diag-progress">
                <div className="diag-progress__bar">
                  <div className="diag-progress__fill" style={{ width: `${percent}%` }} />
                </div>
                <span className="diag-progress__text">
                  {t('{0}/{1} 已完成 · 已用 {2} s', completed, total, elapsedSec)}
                </span>
              </div>
            )}

            <div className="conn-status">{statusText}</div>
          </div>

          <div className="conn-hero__actions">
            {running ? (
              <button className="btn btn--ghost" onClick={cancel} disabled={cancelling}>
                {cancelling ? t('正在取消…') : t('取消')}
              </button>
            ) : (
              <button className="btn btn--primary" onClick={start}>
                {hasRun ? t('重新测试') : t('开始测试')}
              </button>
            )}
          </div>
        </div>
        {error && (
          <div className="error-bar">
            <div>
              <div>{error.message}</div>
              {error.detail && <div className="error-bar__detail">{error.detail}</div>}
            </div>
          </div>
        )}
      </section>

      {groups.map((group) => (
        <section className="panel conn-group" key={group.name}>
          <div className="panel__head">
            <div className="conn-group__name">{t(group.name)}</div>
            <div className="conn-group__meta">
              {report ? (
                <>
                  <span>
                    {t('可达')} <strong>{group.reachable}</strong>/{group.rows.length}
                  </span>
                  <span className="conn-group__sep">·</span>
                  <span>
                    {t('平均')} <strong>{group.avg == null ? '—' : `${Math.round(group.avg)} ms`}</strong>
                  </span>
                </>
              ) : (
                <>
                  <span>
                    {t('可达')} <strong>{group.reachable}</strong>
                  </span>
                  <span className="conn-group__sep">·</span>
                  <span>{group.rows.length > 0 ? t('探测中') : t('等待结果')}</span>
                </>
              )}
            </div>
          </div>
          <div className="conn-group__body">
            {group.rows.length === 0 ? (
              running ? (
                <>
                  <div className="skeleton conn-skel" />
                  <div className="skeleton conn-skel" />
                </>
              ) : (
                <div className="conn-group__empty">{t('该分组暂无结果')}</div>
              )
            ) : (
              <ul className="conn-list">
                {group.rows.map((row) => (
                  <ConnRow key={row.id} result={row} />
                ))}
              </ul>
            )}
          </div>
        </section>
      ))}

      {!running && !report && results.length === 0 && (
        <section className="panel">
          <div className="panel__head">
            <div className="panel__title">{t('分组站点')}</div>
            <span className="overview-lower__count">{t('待测试')}</span>
          </div>
          <div className="panel__body">
            <div className="empty">
              <div className="empty__title">{t('尚未开始测试')}</div>
              <div className="empty__hint">
                {t('将按中国、日本、美国、全球分组探测国内外常用服务的可达性：每个站点多轮往返测试，统计中位数延迟与丢包情况，并在结果中标注失败原因。')}
              </div>
            </div>
          </div>
        </section>
      )}
    </div>
  )
}
