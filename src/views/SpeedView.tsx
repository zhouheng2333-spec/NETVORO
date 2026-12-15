import { useCallback, useEffect, useMemo, useState, type MouseEvent } from 'react'
import { loadSettings } from '../lib/settings'
import {
  api,
  speedRunWithNode,
  toAppError,
  type AppError,
  type NodeCandidate,
  type SpeedProgress,
  type SpeedReport,
} from '../lib/ipc'
import { t, tb } from '../lib/i18n'

const ICON_GAUGE = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <path d="M4 17a8 8 0 1 1 16 0" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
    <path d="M12 17 16.5 9.5" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
    <circle cx="12" cy="17" r="1.4" fill="currentColor" />
  </svg>
)

const STAGES: { key: string; label: string }[] = [
  { key: 'locate', label: '归属地' },
  { key: 'nodes', label: '节点优选' },
  { key: 'latency', label: '延迟' },
  { key: 'download', label: '下载' },
  { key: 'upload', label: '上传' },
]

/** 曲线绘制坐标系（等比映射到容器，preserveAspectRatio=none） */
const PLOT_W = 1000
const PLOT_H = 160
const PLOT_TOP = 12
const PLOT_BOTTOM = 148
/** 后端每个采样点的间隔（与后端 200ms 采样周期一致） */
const SAMPLE_MS = 200
/** 最多展示最近 100 个点，即 20 s */
const MAX_POINTS = 100
/** Y 轴刻度候选值，保证顶格刻度为 50/100/200 这类整数 */
const TICK_STEPS = [10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000, 10000]

interface CurvePoint {
  x: number
  y: number
  value: number
}

interface Curve {
  line: string
  area: string
  points: CurvePoint[]
  step: number
  max: number
  windowSec: number
}

function fmtMbps(value: number | null | undefined): string {
  if (value == null || Number.isNaN(value)) return '—'
  if (value >= 1000) return (value / 1000).toFixed(2)
  return value.toFixed(1)
}

function fmtBytes(bytes: number): string {
  if (!bytes) return '0 MB'
  return `${(bytes / 1_048_576).toFixed(1)} MB`
}

function fmtTick(value: number): string {
  if (value >= 1000) {
    const k = value / 1000
    return `${Number.isInteger(k) ? k : k.toFixed(1)}k`
  }
  return String(Math.round(value))
}

function fmtAxisTime(sec: number): string {
  const abs = Math.abs(sec)
  if (abs < 0.05) return '0s'
  return `-${Number.isInteger(abs) ? abs : abs.toFixed(1)}s`
}

function buildCurve(input: number[]): Curve {
  const samples = input.slice(-MAX_POINTS)
  const peak = samples.length ? Math.max(...samples) : 0
  const step =
    TICK_STEPS.find((candidate) => candidate * 3 >= peak * 1.05) ?? TICK_STEPS[TICK_STEPS.length - 1]
  const max = step * 3
  const toY = (value: number) =>
    PLOT_BOTTOM - (Math.min(max, Math.max(0, value)) / max) * (PLOT_BOTTOM - PLOT_TOP)

  const count = samples.length
  const points: CurvePoint[] = samples.map((value, index) => ({
    x: count <= 1 ? PLOT_W : (index / (count - 1)) * PLOT_W,
    y: toY(value),
    value,
  }))

  const windowSec = count === 0 ? 10 : Math.max(2, (count * SAMPLE_MS) / 1000)

  if (points.length < 2) {
    return { line: '', area: '', points, step, max, windowSec }
  }

  const line = points.map((point, index) => `${index === 0 ? 'M' : 'L'}${point.x.toFixed(1)},${point.y.toFixed(1)}`).join(' ')
  const area = `M${points[0].x.toFixed(1)},${PLOT_BOTTOM} L${points
    .map((point) => `${point.x.toFixed(1)},${point.y.toFixed(1)}`)
    .join(' L')} L${points[points.length - 1].x.toFixed(1)},${PLOT_BOTTOM} Z`

  return { line, area, points, step, max, windowSec }
}

export default function SpeedView() {
  const [running, setRunning] = useState(false)
  const [progress, setProgress] = useState<SpeedProgress | null>(null)
  const [report, setReport] = useState<SpeedReport | null>(null)
  const [error, setError] = useState<AppError | null>(null)
  const [cancelling, setCancelling] = useState(false)
  const [hoverIndex, setHoverIndex] = useState<number | null>(null)
  /** 用户锁定的 speedtest.cn 节点 id；null 表示自动优选 */
  const [lockedId, setLockedId] = useState<string | null>(null)
  /** 最近一次测速返回的候选节点：重测时不清空，便于持续锁定/切换 */
  const [candidates, setCandidates] = useState<NodeCandidate[]>([])

  useEffect(() => {
    let dispose: (() => void) | undefined
    api
      .onSpeedProgress((payload) => {
        setProgress(payload)
        if (payload.phase === 'done') setRunning(false)
      })
      .then((unlisten) => {
        dispose = unlisten
      })
      .catch(() => undefined)
    return () => dispose?.()
  }, [])

  const start = useCallback(
    async (pinId?: string | null) => {
      if (running) return
      setError(null)
      setProgress(null)
      setReport(null)
      setCancelling(false)
      setHoverIndex(null)
      setRunning(true)
      try {
        // 显式带上设置里的测速时长，避免依赖后端 state 的同步时序
        const settings = loadSettings()
        const result = await speedRunWithNode({
          downMs: settings.speedDownMs,
          upMs: settings.speedUpMs,
          nodeId: pinId ?? null,
        })
        setReport(result)
        // 降级到 Cloudflare 时没有候选节点，保留上一次列表以便继续换节点
        if (result.candidates.length > 0) setCandidates(result.candidates)
        // 指定节点不可用时后端已回落，这里同步解除锁定，避免界面与实际节点不一致
        if (pinId && result.node_id !== pinId) setLockedId(null)
      } catch (e) {
        setError(toAppError(e))
      } finally {
        setRunning(false)
      }
    },
    [running],
  )

  /** 点击候选节点：锁定该节点并重新测速；传 null 表示回到自动优选 */
  const pickNode = useCallback(
    (id: string | null) => {
      if (running) return
      setLockedId(id)
      void start(id)
    },
    [running, start],
  )

  const cancel = useCallback(async () => {
    setCancelling(true)
    try {
      await api.cancelSpeed()
    } catch {
      setCancelling(false)
    }
  }, [])

  const curve = useMemo(() => buildCurve(progress?.samples ?? []), [progress?.samples])
  const hasSamples = curve.points.length > 0

  const yTicks = useMemo(
    () =>
      [0, 1, 2, 3].map((k) => ({
        y: PLOT_BOTTOM - (k * (PLOT_BOTTOM - PLOT_TOP)) / 3,
        value: curve.step * k,
      })),
    [curve.step],
  )

  const xTicks = useMemo(
    () =>
      [0, 1, 2, 3, 4].map((i) => {
        const ratio = i / 4
        return { ratio, sec: -curve.windowSec * (1 - ratio) }
      }),
    [curve.windowSec],
  )

  const hoverClamped =
    hoverIndex == null || curve.points.length === 0
      ? null
      : Math.min(Math.max(hoverIndex, 0), curve.points.length - 1)
  const hoverPoint = hoverClamped == null ? null : curve.points[hoverClamped]
  const hoverTime =
    hoverClamped == null ? 0 : -((curve.points.length - 1 - hoverClamped) * SAMPLE_MS) / 1000

  const onPlotMove = useCallback(
    (event: MouseEvent<HTMLDivElement>) => {
      const rect = event.currentTarget.getBoundingClientRect()
      if (!rect.width || curve.points.length === 0) return
      const ratio = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width))
      setHoverIndex(Math.round(ratio * Math.max(0, curve.points.length - 1)))
    },
    [curve.points.length],
  )

  const downValue = report?.down_mbps ?? (running ? progress?.down_mbps ?? 0 : null)
  // 上传阶段才开始显示数值，下载阶段保持 "—"
  const upValue = report
    ? report.up_mbps
    : running && progress?.phase === 'upload'
      ? progress.up_mbps
      : null
  const upMissing = report != null && report.up_mbps == null
  const upPending = !upMissing && running && progress?.phase !== 'upload'
  const uploadPhase = !report && running && progress?.phase === 'upload'
  /** 降级原因：节点服务不可用 / 指定节点回落 / 镜像或 Cloudflare 兜底等 */
  const degradedList = report?.degraded ?? []

  /** 曲线统计：当前（最新采样）、峰值、平均，均基于最近的采样窗口 */
  const curveStats = useMemo(() => {
    const values = (progress?.samples ?? []).slice(-MAX_POINTS)
    if (values.length === 0) return null
    const peak = Math.max(...values)
    const avg = values.reduce((sum, value) => sum + value, 0) / values.length
    return { current: values[values.length - 1], peak, avg }
  }, [progress?.samples])

  const lockedNode = useMemo(
    () => candidates.find((node) => node.id === lockedId) ?? null,
    [candidates, lockedId],
  )

  /** 峰值标注：换算到 SVG 坐标系，用于虚线 + 标签 */
  const peakMark = useMemo(() => {
    if (!curveStats || curve.max <= 0) return null
    const ratio = Math.min(1, Math.max(0, curveStats.peak / curve.max))
    return { y: PLOT_BOTTOM - ratio * (PLOT_BOTTOM - PLOT_TOP), value: curveStats.peak }
  }, [curveStats, curve.max])

  const phaseIndex = useMemo(() => {
    const phase = progress?.phase ?? ''
    if (report) return STAGES.length
    return STAGES.findIndex((s) => s.key === phase)
  }, [progress?.phase, report])

  return (
    <div className="speed-view">
      <section className="panel speed-hero">
        <div className="panel__body speed-hero__body">
          <div className="speed-hero__main">
            <div className="speed-hero__title">
              {ICON_GAUGE}
              {t('网络测速')}
              {lockedId && (
                <span className="speed-lock" title={t('已锁定指定节点，再次测速时优先使用该节点')}>
                  {lockedNode ? t('已锁定 {0}', tb(lockedNode.name)) : t('已锁定节点')}
                </span>
              )}
              {report && (
                <span className="diag-hero__time">
                  {tb(report.node_name)} · {t('耗时 {0} s', (report.duration_ms / 1000).toFixed(1))}
                </span>
              )}
            </div>

            <div className="speed-nums">
              <div className="speed-num">
                <div className="speed-num__label">DOWN</div>
                <div className="speed-num__value">
                  {fmtMbps(downValue)}
                  <span className="speed-num__unit">Mbps</span>
                </div>
              </div>
              <div className="speed-num speed-num--up">
                <div className="speed-num__label">UP</div>
                <div className="speed-num__value">
                  {fmtMbps(upValue)}
                  <span className="speed-num__unit">Mbps</span>
                  {upMissing && <span className="speed-num__flag">{t('上传不可用')}</span>}
                </div>
                {(upMissing || upPending) && (
                  <div className="speed-num__hint">{upMissing ? t('本次未取得上行吞吐') : t('下载阶段，上行待测')}</div>
                )}
              </div>
              <div className="speed-num speed-num--small">
                <div className="speed-num__label">{t('延迟 / 抖动')}</div>
                <div className="speed-num__value">
                  {report?.latency_ms != null ? `${report.latency_ms.toFixed(0)}` : '—'}
                  <span className="speed-num__unit">ms</span>
                </div>
                <div className="speed-num__hint">
                  {t('抖动 {0} · TCP 握手到节点', report?.jitter_ms != null ? `${report.jitter_ms.toFixed(0)} ms` : '—')}
                </div>
              </div>
            </div>

            <div className="speed-stages">
              {STAGES.map((stage, index) => {
                const state = phaseIndex > index ? 'done' : phaseIndex === index ? 'active' : 'idle'
                return (
                  <span className={`speed-stage speed-stage--${state}`} key={stage.key}>
                    <span className="speed-stage__dot" />
                    {t(stage.label)}
                  </span>
                )
              })}
            </div>

            <div className="speed-status">
              {error
                ? tb(error.message)
                : progress?.message
                  ? tb(progress.message)
                  : report
                    ? t('完成：{0}（{1} · {2}）', tb(report.node_name), tb(report.node_operator ?? ''), tb(report.node_region ?? ''))
                    : t('点击开始测速：先定位公网归属，再按延迟优选节点，最后测上下行吞吐。')}
            </div>

            {/* 降级说明：节点服务不可用 / 回落镜像 / Cloudflare 兜底都必须显著展示，不能静默 */}
            {(degradedList.length > 0 || upMissing) && (
              <div className="speed-warn speed-warn--degraded">
                <span className="speed-warn__dot" />
                <div className="speed-warn__body">
                  <span className="speed-warn__title">
                    {upMissing ? t('降级说明 · 上传不可用') : t('降级说明')}
                  </span>
                  {degradedList.length > 0 ? (
                    <ul className="speed-warn__list">
                      {degradedList.map((item, index) => (
                        <li key={`${index}-${item}`}>{tb(item)}</li>
                      ))}
                    </ul>
                  ) : (
                    <span>{t('本次测速未取得上行吞吐数据')}</span>
                  )}
                </div>
              </div>
            )}

            {report && (
              <div className="speed-meta-line">
                <span className="tag">{tb(report.isp) || t('未知运营商')}</span>
                {report.region && <span className="tag">{tb(report.region)}</span>}
                {report.city && <span className="tag">{tb(report.city)}</span>}
                {report.ip && <span className="tag mono">{report.ip}</span>}
                <span className="tag">{t('来源 {0}', tb(report.ip_source))}</span>
              </div>
            )}
          </div>

          <div className="speed-hero__actions">
            {running ? (
              <button className="btn btn--ghost" onClick={cancel} disabled={cancelling}>
                {cancelling ? t('正在停止…') : t('停止测速')}
              </button>
            ) : (
              <button className="btn btn--primary" onClick={() => void start(lockedId)}>
                {t('开始测速')}
              </button>
            )}
          </div>
        </div>
      </section>

      <section className="panel speed-curve-panel">
        <div className="panel__head">
          <div className="panel__title">
            {t('实时吞吐')}
            <span className="speed-chart__unit">Mbps</span>
          </div>
          <span className="overview-lower__count">
            {running
              ? t('采样中 · {0}ms/点', SAMPLE_MS)
              : report
                ? t('接收 {0}', fmtBytes(report.down_bytes))
                : hasSamples
                  ? t('共 {0} 个采样', curve.points.length)
                  : t('待测速')}
          </span>
        </div>
        <div className="panel__body">
          <div className="speed-stats">
            <div className="speed-stat">
              <span className="speed-stat__label">{t('当前')}</span>
              <span className="speed-stat__value">
                {curveStats ? fmtMbps(curveStats.current) : '—'}
                <em>Mbps</em>
              </span>
            </div>
            <div className="speed-stat">
              <span className="speed-stat__label">{t('峰值')}</span>
              <span className="speed-stat__value">
                {curveStats ? fmtMbps(curveStats.peak) : '—'}
                <em>Mbps</em>
              </span>
            </div>
            <div className="speed-stat">
              <span className="speed-stat__label">{t('平均')}</span>
              <span className="speed-stat__value">
                {curveStats ? fmtMbps(curveStats.avg) : '—'}
                <em>Mbps</em>
              </span>
            </div>
            {uploadPhase && (
              <div className="speed-upbar">
                <div className="speed-upbar__track">
                  <div className="speed-upbar__fill" />
                </div>
                <span className="speed-upbar__label">
                  {t('上行测速中 · {0} Mbps', fmtMbps(progress?.up_mbps ?? 0))}
                </span>
              </div>
            )}
          </div>
          <div className="speed-chart">
            <div
              className="speed-chart__canvas"
              onMouseMove={onPlotMove}
              onMouseLeave={() => setHoverIndex(null)}
            >
              <svg
                className="speed-chart__svg"
                viewBox={`0 0 ${PLOT_W} ${PLOT_H}`}
                preserveAspectRatio="none"
                role="img"
                aria-label={t('吞吐曲线')}
              >
                <defs>
                  <linearGradient id="speedFill" x1="0" y1="0" x2="0" y2="1">
                    <stop offset="0%" stopColor="rgba(56, 225, 255, 0.35)" />
                    <stop offset="100%" stopColor="rgba(56, 225, 255, 0)" />
                  </linearGradient>
                </defs>
                {yTicks
                  .filter((_, index) => index > 0)
                  .map((tick) => (
                    <line
                      key={tick.y}
                      x1="0"
                      y1={tick.y}
                      x2={PLOT_W}
                      y2={tick.y}
                      stroke="rgba(125,170,235,0.09)"
                      strokeWidth="1"
                      vectorEffect="non-scaling-stroke"
                    />
                  ))}
                <line
                  x1="0"
                  y1={PLOT_BOTTOM}
                  x2={PLOT_W}
                  y2={PLOT_BOTTOM}
                  stroke="rgba(125,170,235,0.22)"
                  strokeWidth="1"
                  vectorEffect="non-scaling-stroke"
                />
                {curve.area && <path d={curve.area} fill="url(#speedFill)" />}
                {/* 峰值标注：虚线 + 右上角标签 */}
                {peakMark && !hoverPoint && (
                  <line
                    x1="0"
                    y1={peakMark.y}
                    x2={PLOT_W}
                    y2={peakMark.y}
                    stroke="rgba(56,225,255,0.28)"
                    strokeWidth="1"
                    strokeDasharray="5 7"
                    vectorEffect="non-scaling-stroke"
                  />
                )}
                {curve.line && (
                  <path
                    className="speed-chart__line"
                    d={curve.line}
                    fill="none"
                    stroke="var(--cyan)"
                    strokeWidth="2"
                    strokeLinejoin="round"
                    strokeLinecap="round"
                    vectorEffect="non-scaling-stroke"
                  />
                )}
                {!hasSamples && (
                  <line
                    x1="0"
                    y1={PLOT_BOTTOM}
                    x2={PLOT_W}
                    y2={PLOT_BOTTOM}
                    stroke="rgba(125,170,235,0.2)"
                    strokeWidth="1.5"
                    strokeDasharray="4 6"
                    vectorEffect="non-scaling-stroke"
                  />
                )}
              </svg>

              {!hasSamples && <div className="speed-chart__empty">{t('暂无采样')}</div>}

              {peakMark && !hoverPoint && (
                <div
                  className="speed-chart__peak"
                  style={{ top: `${(peakMark.y / PLOT_H) * 100}%` }}
                >
                  {t('峰值 {0} Mbps', fmtMbps(peakMark.value))}
                </div>
              )}

              {hoverPoint && (
                <>
                  <div
                    className="speed-chart__cross"
                    style={{ left: `${(hoverPoint.x / PLOT_W) * 100}%` }}
                  />
                  <div
                    className="speed-chart__dot"
                    style={{
                      left: `${(hoverPoint.x / PLOT_W) * 100}%`,
                      top: `${(hoverPoint.y / PLOT_H) * 100}%`,
                    }}
                  />
                  <div
                    className="speed-chart__tip"
                    style={{
                      left: `${(hoverPoint.x / PLOT_W) * 100}%`,
                      top: `${(hoverPoint.y / PLOT_H) * 100}%`,
                      transform:
                        hoverPoint.x / PLOT_W > 0.72
                          ? 'translate(-100%, -145%)'
                          : hoverPoint.x / PLOT_W < 0.28
                            ? 'translate(0, -145%)'
                            : 'translate(-50%, -145%)',
                    }}
                  >
                    {`t=${hoverTime.toFixed(1)} s · ${hoverPoint.value.toFixed(1)} Mbps`}
                  </div>
                </>
              )}
            </div>

            <div className="speed-chart__yaxis">
              {yTicks.map((tick) => (
                <span
                  className="speed-chart__ytick"
                  key={`y-${tick.value}`}
                  style={{ top: `${(tick.y / PLOT_H) * 100}%` }}
                >
                  {fmtTick(tick.value)}
                </span>
              ))}
            </div>

            <div className="speed-chart__xaxis">
              {xTicks.map((tick) => (
                <span
                  className="speed-chart__xtick"
                  key={`x-${tick.ratio}`}
                  style={{ left: `${tick.ratio * 100}%` }}
                >
                  {fmtAxisTime(tick.sec)}
                </span>
              ))}
            </div>
          </div>
        </div>
      </section>

      {(candidates.length > 0 || report) && (
        <section className="panel">
          <div className="panel__head">
            <div className="panel__title">
              {t('测速结果与节点')}
              <span className="speed-chart__unit">
                {lockedNode ? t('锁定 {0}', tb(lockedNode.name)) : t('自动优选')}
              </span>
            </div>
            <span className="overview-lower__count">
              {t('下行 {0} / 上行 {1} Mbps', fmtMbps(report?.down_mbps), report == null ? '—' : report.up_mbps == null ? t('不可用') : fmtMbps(report.up_mbps))}
            </span>
          </div>
          <div className="panel__body">
            <div className="speed-nodes">
              <div className="speed-nodes__hint">
                {t('点击节点即可锁定并重新测速；锁定后该节点承接本次下载/上传，取消锁定回到自动优选。')}
              </div>
              <button
                type="button"
                className={`speed-node speed-node--auto${lockedId == null ? ' is-picked' : ''}`}
                onClick={() => pickNode(null)}
                disabled={running}
                title={t('取消锁定，按延迟自动优选节点')}
              >
                <span className="speed-node__op">AUTO</span>
                <span className="speed-node__name">{t('自动优选（按延迟）')}</span>
                <span className="speed-node__rtt">{lockedId == null ? t('当前') : t('切换')}</span>
              </button>
              {candidates.length > 0 ? (
                <ul className="speed-node-list">
                  {candidates.map((node) => {
                    const picked = lockedId === node.id
                    return (
                      <li key={node.id}>
                        <button
                          type="button"
                          className={`speed-node${picked ? ' is-picked' : ''}${
                            node.chosen ? ' is-chosen' : ''
                          }`}
                          onClick={() => pickNode(node.id)}
                          disabled={running}
                          title={picked ? t('已锁定，点击重新测速') : t('锁定该节点并重新测速')}
                        >
                          <span className="speed-node__op">{node.operator}</span>
                          <span className="speed-node__region">{node.region}</span>
                          <span className="speed-node__name">{tb(node.name)}</span>
                          <span className="speed-node__rtt">
                            {node.rtt_ms == null ? '—' : node.rtt_ms < 1 ? '<1 ms' : `${node.rtt_ms} ms`}
                          </span>
                          {node.chosen && <span className="speed-node__badge">{t('本次选用')}</span>}
                        </button>
                      </li>
                    )
                  })}
                </ul>
              ) : (
                <div className="speed-nodes__empty">
                  {t('本次由兜底节点完成测速，暂无 speedtest.cn 候选节点可锁定')}
                </div>
              )}
            </div>
          </div>
        </section>
      )}
    </div>
  )
}
