import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react'
import {
  api,
  toAppError,
  type AppError,
  type LinkTestDirection,
  type LinkTestDiscoverResult,
  type LinkTestProgress,
  type LinkTestReport,
  type LinkTestServerStatus,
} from '../lib/ipc'
import { isAndroid } from '../lib/platform'

const DEFAULT_PORT = 45201
const DIRECTIONS: Array<{ value: LinkTestDirection; label: string }> = [
  { value: 'upload', label: '上传' },
  { value: 'download', label: '下载' },
  { value: 'bidirectional', label: '双向' },
]
const DIRECTION_LABELS: Record<string, string> = {
  upload: '上传',
  download: '下载',
  bidirectional: '双向（顺序执行）',
}
const PHASE_LABELS: Record<string, string> = {
  ping: '延迟探测',
  upload: '上传测试',
  download: '下载测试',
  done: '已完成',
  cancelled: '已取消',
}

interface FieldErrors {
  host?: string
  port?: string
  code?: string
  duration?: string
  serverPort?: string
}

function parsePort(value: string): number | null {
  if (!/^\d+$/.test(value.trim())) return null
  const port = Number(value)
  return Number.isInteger(port) && port >= 1 && port <= 65535 ? port : null
}

function formatMbps(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  return value.toLocaleString('zh-CN', {
    minimumFractionDigits: value < 100 ? 2 : 1,
    maximumFractionDigits: value < 100 ? 2 : 1,
  })
}

function formatBytes(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return '0 B'
  const units = ['B', 'KB', 'MB', 'GB', 'TB']
  const index = Math.min(Math.floor(Math.log(value) / Math.log(1024)), units.length - 1)
  const scaled = value / 1024 ** index
  return `${scaled.toFixed(index === 0 ? 0 : scaled >= 100 ? 1 : 2)} ${units[index]}`
}

function formatMilliseconds(value: number | null | undefined): string {
  return value == null || !Number.isFinite(value) ? '—' : `${value.toFixed(1)} ms`
}

function directionLabel(value: string): string {
  return DIRECTION_LABELS[value] ?? value
}

function ErrorMessage({ error }: { error: AppError }) {
  return (
    <div className="error-bar linktest-error" role="alert">
      <div>
        <div>{error.message}</div>
        {error.detail && <div className="error-bar__detail">{error.detail}</div>}
      </div>
    </div>
  )
}

export default function LinkTestView() {
  const [serverStatus, setServerStatus] = useState<LinkTestServerStatus | null>(null)
  const [serverPort, setServerPort] = useState(String(DEFAULT_PORT))
  const [serverAdvanced, setServerAdvanced] = useState(false)
  const [serverBusy, setServerBusy] = useState(false)
  const [statusLoading, setStatusLoading] = useState(true)
  const [serverError, setServerError] = useState<AppError | null>(null)

  const [advanced, setAdvanced] = useState(false)
  const [code, setCode] = useState('')
  const [host, setHost] = useState('')
  const [port, setPort] = useState(String(DEFAULT_PORT))
  const [durationSec, setDurationSec] = useState('10')
  const [direction, setDirection] = useState<LinkTestDirection>('bidirectional')
  const [fieldErrors, setFieldErrors] = useState<FieldErrors>({})
  const [running, setRunning] = useState(false)
  const [discovering, setDiscovering] = useState(false)
  const [discovered, setDiscovered] = useState<LinkTestDiscoverResult | null>(null)
  const [cancelling, setCancelling] = useState(false)
  const [progress, setProgress] = useState<LinkTestProgress | null>(null)
  const [report, setReport] = useState<LinkTestReport | null>(null)
  const [testError, setTestError] = useState<AppError | null>(null)
  const runningRef = useRef(false)

  const refreshServerStatus = useCallback(async () => {
    setStatusLoading(true)
    try {
      const status = await api.serverStatus()
      setServerStatus(status)
      if (status.running && status.port) setServerPort(String(status.port))
      setServerError(null)
    } catch (error) {
      setServerError(toAppError(error))
    } finally {
      setStatusLoading(false)
    }
  }, [])

  useEffect(() => {
    void refreshServerStatus()
  }, [refreshServerStatus])

  useEffect(() => {
    let mounted = true
    let dispose: (() => void) | undefined
    api
      .onLinktestProgress((payload) => {
        if (mounted) setProgress(payload)
      })
      .then((unlisten) => {
        if (mounted) dispose = unlisten
        else unlisten()
      })
      .catch(() => undefined)
    return () => {
      mounted = false
      dispose?.()
    }
  }, [])

  const toggleServer = useCallback(async () => {
    if (serverBusy) return
    setServerError(null)
    setFieldErrors((prev) => ({ ...prev, serverPort: undefined }))

    if (serverStatus?.running) {
      setServerBusy(true)
      try {
        setServerStatus(await api.serverStop())
      } catch (error) {
        setServerError(toAppError(error))
      } finally {
        setServerBusy(false)
      }
      return
    }

    let parsedPort: number | undefined
    if (serverAdvanced) {
      const value = parsePort(serverPort)
      if (value == null) {
        setFieldErrors((prev) => ({ ...prev, serverPort: '请输入 1–65535 的整数端口' }))
        return
      }
      parsedPort = value
    }

    setServerBusy(true)
    try {
      const status = await api.serverStart(parsedPort)
      setServerStatus(status)
      if (status.port) setServerPort(String(status.port))
    } catch (error) {
      setServerError(toAppError(error))
    } finally {
      setServerBusy(false)
    }
  }, [serverAdvanced, serverBusy, serverPort, serverStatus?.running])

  const start = useCallback(async () => {
    if (runningRef.current) return
    const parsedDuration = /^\d+$/.test(durationSec.trim()) ? Number(durationSec) : NaN
    const errors: FieldErrors = {}
    let targetHost = host.trim()
    let targetPort: number | null = null

    if (advanced) {
      const parsedPort = parsePort(port)
      if (!targetHost) errors.host = '请输入对端 IP 或主机名'
      else if (/\s/.test(targetHost)) errors.host = 'IP 或主机名不能包含空白字符'
      if (parsedPort == null) errors.port = '请输入 1–65535 的整数端口'
      targetPort = parsedPort
    } else if (!/^\d{4,6}$/.test(code.trim())) {
      errors.code = '请输入服务端显示的连接码（4–6 位数字）'
    }
    if (!Number.isInteger(parsedDuration) || parsedDuration < 1 || parsedDuration > 60) {
      errors.duration = '请输入 1–60 秒的整数时长'
    }

    setFieldErrors(errors)
    if (Object.keys(errors).length > 0) return

    runningRef.current = true
    setRunning(true)
    setCancelling(false)
    setProgress(null)
    setReport(null)
    setTestError(null)
    setDiscovered(null)
    try {
      if (!advanced) {
        setDiscovering(true)
        const found = await api.linktestDiscover(Number(code.trim()))
        setDiscovered(found)
        setDiscovering(false)
        targetHost = found.host
        targetPort = found.port
      }
      const result = await api.linktestRun(
        targetHost,
        targetPort ?? undefined,
        parsedDuration * 1000,
        direction,
      )
      setReport(result)
    } catch (error) {
      setTestError(toAppError(error))
    } finally {
      setDiscovering(false)
      runningRef.current = false
      setRunning(false)
      setCancelling(false)
    }
  }, [advanced, code, direction, durationSec, host, port])

  const cancel = useCallback(async () => {
    setCancelling(true)
    setTestError(null)
    try {
      await api.linktestCancel()
    } catch (error) {
      setTestError(toAppError(error))
      setCancelling(false)
    }
  }, [])

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    void start()
  }

  const serverState = statusLoading && !serverStatus
    ? '读取中'
    : serverStatus
      ? serverStatus.running
        ? '运行中'
        : '已停止'
      : '状态未知'

  return (
    <div className="linktest-view">
      <section className="panel linktest-server">
        <div className="panel__head">
          <div className="panel__title">本机服务端</div>
          <span className={`chip${serverStatus?.running ? ' chip--ok' : ''}`}>
            <span className="chip__dot" />
            {serverState}
          </span>
        </div>
        <div className="panel__body">
          <div className="linktest-code">
            <span className="linktest-code__label">连接码</span>
            <strong className="linktest-code__value">
              {serverStatus?.running ? (serverStatus.code ?? '—') : '—'}
            </strong>
            <span className="linktest-code__hint">
              {serverStatus?.running
                ? `对端在「链路实测」输入此连接码（或监听端口 ${serverStatus.port}）即可连接。`
                : '启动服务端后这里会显示连接码，对端无需知道 IP。'}
            </span>
          </div>

          <div className="linktest-server__stats">
            <div className="meta-item">
              <div className="meta-item__label">监听端口</div>
              <div className="meta-item__value">{serverStatus?.port ?? DEFAULT_PORT}</div>
            </div>
            <div className="meta-item">
              <div className="meta-item__label">活跃测试数</div>
              <div className="meta-item__value">{serverStatus?.active_tests ?? '—'}</div>
            </div>
          </div>

          <button
            type="button"
            className="linktest-advanced-toggle"
            aria-expanded={serverAdvanced}
            onClick={() => setServerAdvanced((value) => !value)}
          >
            {serverAdvanced ? '收起高级设置' : '高级设置（指定端口）'}
          </button>
          {serverAdvanced && (
            <div className="linktest-advanced">
              <div className="linktest-server__port">
                <label htmlFor="linktest-server-port">启动端口</label>
                <input
                  id="linktest-server-port"
                  className="linktest-input"
                  type="number"
                  inputMode="numeric"
                  min={1}
                  max={65535}
                  step={1}
                  value={serverPort}
                  disabled={serverBusy || serverStatus?.running}
                  aria-invalid={Boolean(fieldErrors.serverPort)}
                  aria-describedby={
                    fieldErrors.serverPort ? 'linktest-server-port-error' : undefined
                  }
                  onChange={(event) => {
                    setServerPort(event.target.value)
                    setFieldErrors((prev) => ({ ...prev, serverPort: undefined }))
                  }}
                />
              </div>
              {fieldErrors.serverPort && (
                <div className="linktest-field__error" id="linktest-server-port-error">
                  {fieldErrors.serverPort}
                </div>
              )}
            </div>
          )}

          <div className="linktest-address-block">
            <span className="linktest-address-block__label">监听地址</span>
            <div className="linktest-addresses">
              {serverStatus && serverStatus.addresses.length > 0 ? (
                serverStatus.addresses.map((address) => (
                  <code className="linktest-address" key={address}>
                    {address}
                  </code>
                ))
              ) : (
                <span className="linktest-addresses__empty">
                  {serverStatus ? '后端未返回监听地址' : '尚未获取监听地址'}
                </span>
              )}
            </div>
          </div>

          <div className="linktest-server__actions">
            <button
              type="button"
              className={`btn ${serverStatus?.running ? 'btn--danger' : 'btn--primary'}`}
              disabled={serverBusy}
              onClick={() => void toggleServer()}
            >
              {serverBusy
                ? '正在处理…'
                : serverStatus?.running
                  ? '停止服务端'
                  : '启动服务端'}
            </button>
            <button
              type="button"
              className="btn btn--ghost"
              disabled={serverBusy || statusLoading}
              onClick={() => void refreshServerStatus()}
            >
              {statusLoading ? '正在刷新…' : '刷新状态'}
            </button>
          </div>

          {serverError && <ErrorMessage error={serverError} />}
          <div className="link-hint link-hint--warn">仅在可信局域网开启，使用后请关闭。</div>
          <div className="linktest-note">
            另一端也安装 NETVORO 后，即可互测，无需安装 iperf3。
          </div>
        </div>
      </section>

      <section className="panel linktest-client">
        <div className="panel__head">
          <div className="panel__title">链路实测</div>
          {report && (
            <span className={`badge${report.cancelled ? ' badge--warn' : ' badge--live'}`}>
              {report.cancelled ? '已取消' : '测试完成'}
            </span>
          )}
        </div>
        <div className="panel__body">
          <form onSubmit={submit} noValidate aria-busy={running}>
            <div className="linktest-mode">
              <button
                type="button"
                className="linktest-mode__toggle"
                aria-expanded={advanced}
                onClick={() => {
                  setAdvanced((value) => !value)
                  setFieldErrors({})
                  setTestError(null)
                }}
              >
                {advanced ? '返回连接码模式' : '高级模式（手动填写 IP 与端口）'}
              </button>
            </div>

            <div className="linktest-form__grid">
              {advanced ? (
                <>
                  <div className="linktest-field">
                    <label htmlFor="linktest-host">对端 IP / 主机名</label>
                    <input
                      id="linktest-host"
                      className="linktest-input"
                      type="text"
                      inputMode={isAndroid ? 'url' : 'text'}
                      autoCapitalize="none"
                      autoCorrect="off"
                      spellCheck={false}
                      placeholder="例如 192.168.1.20"
                      value={host}
                      disabled={running}
                      aria-invalid={Boolean(fieldErrors.host)}
                      aria-describedby={fieldErrors.host ? 'linktest-host-error' : undefined}
                      onChange={(event) => {
                        setHost(event.target.value)
                        setFieldErrors((prev) => ({ ...prev, host: undefined }))
                      }}
                    />
                    {fieldErrors.host && (
                      <span className="linktest-field__error" id="linktest-host-error">
                        {fieldErrors.host}
                      </span>
                    )}
                  </div>

                  <div className="linktest-field">
                    <label htmlFor="linktest-port">端口</label>
                    <input
                      id="linktest-port"
                      className="linktest-input"
                      type="number"
                      inputMode="numeric"
                      min={1}
                      max={65535}
                      step={1}
                      value={port}
                      disabled={running}
                      aria-invalid={Boolean(fieldErrors.port)}
                      aria-describedby={fieldErrors.port ? 'linktest-port-error' : undefined}
                      onChange={(event) => {
                        setPort(event.target.value)
                        setFieldErrors((prev) => ({ ...prev, port: undefined }))
                      }}
                    />
                    {fieldErrors.port && (
                      <span className="linktest-field__error" id="linktest-port-error">
                        {fieldErrors.port}
                      </span>
                    )}
                  </div>
                </>
              ) : (
                <div className="linktest-field">
                  <label htmlFor="linktest-code">连接码</label>
                  <input
                    id="linktest-code"
                    className="linktest-input"
                    type="text"
                    inputMode="numeric"
                    autoComplete="off"
                    placeholder="输入对端显示的 6 位连接码"
                    value={code}
                    disabled={running}
                    aria-invalid={Boolean(fieldErrors.code)}
                    aria-describedby={fieldErrors.code ? 'linktest-code-error' : undefined}
                    onChange={(event) => {
                      setCode(event.target.value.replace(/\D/g, '').slice(0, 6))
                      setFieldErrors((prev) => ({ ...prev, code: undefined }))
                    }}
                  />
                  {fieldErrors.code && (
                    <span className="linktest-field__error" id="linktest-code-error">
                      {fieldErrors.code}
                    </span>
                  )}
                  <span className="linktest-field__hint">
                    对端启动服务端后显示连接码；输入其监听端口也可以。
                  </span>
                </div>
              )}

              <div className="linktest-field">
                <label htmlFor="linktest-duration">每方向时长（秒）</label>
                <div className="linktest-duration">
                  <input
                    id="linktest-duration"
                    className="linktest-input"
                    type="number"
                    inputMode="numeric"
                    min={1}
                    max={60}
                    step={1}
                    value={durationSec}
                    disabled={running}
                    aria-invalid={Boolean(fieldErrors.duration)}
                    aria-describedby={fieldErrors.duration ? 'linktest-duration-error' : undefined}
                    onChange={(event) => {
                      setDurationSec(event.target.value)
                      setFieldErrors((prev) => ({ ...prev, duration: undefined }))
                    }}
                  />
                  {[5, 10].map((seconds) => (
                    <button
                      type="button"
                      className={`linktest-quick${durationSec === String(seconds) ? ' is-active' : ''}`}
                      key={seconds}
                      disabled={running}
                      aria-pressed={durationSec === String(seconds)}
                      onClick={() => {
                        setDurationSec(String(seconds))
                        setFieldErrors((prev) => ({ ...prev, duration: undefined }))
                      }}
                    >
                      {seconds}s
                    </button>
                  ))}
                </div>
                {fieldErrors.duration && (
                  <span className="linktest-field__error" id="linktest-duration-error">
                    {fieldErrors.duration}
                  </span>
                )}
              </div>
            </div>

            <div className="linktest-direction">
              <span className="linktest-direction__label">测试方向</span>
              <div className="linktest-directions" role="group" aria-label="测试方向">
                {DIRECTIONS.map((item) => (
                  <button
                    type="button"
                    className={`linktest-directions__btn${direction === item.value ? ' is-active' : ''}`}
                    key={item.value}
                    aria-pressed={direction === item.value}
                    disabled={running}
                    onClick={() => setDirection(item.value)}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
              <span className="linktest-direction__hint">双向测试将按顺序执行上传与下载。</span>
            </div>

            <div className="linktest-run-actions">
              <span className="linktest-run-actions__status">
                {running
                  ? discovering
                    ? '正在同网段查找服务端…'
                    : progress?.message || '正在连接对端并准备测试…'
                  : report
                    ? `${report.host}:${report.port} · ${directionLabel(report.direction)}`
                    : discovered
                      ? `已发现 ${discovered.host}:${discovered.port}`
                      : advanced
                        ? '填写对端信息后开始测试'
                        : '输入对端连接码后开始测试'}
              </span>
              {running ? (
                <button
                  type="button"
                  className="btn btn--danger"
                  disabled={cancelling || discovering}
                  onClick={() => void cancel()}
                >
                  {cancelling ? '正在取消…' : discovering ? '查找中…' : '取消测试'}
                </button>
              ) : (
                <button type="submit" className="btn btn--primary">
                  开始实测
                </button>
              )}
            </div>
          </form>

          {testError && <ErrorMessage error={testError} />}

          {progress && !report && !testError && (
            <div className="linktest-live" aria-live="polite">
              <div className="linktest-live__head">
                <strong>{PHASE_LABELS[progress.phase] ?? progress.phase}</strong>
                <span>{progress.message || '正在接收实时进度'}</span>
              </div>
              <div className="linktest-live__bar">
                <span />
              </div>
              <div className="linktest-live__grid">
                <div>
                  <span>当前方向</span>
                  <strong>{directionLabel(progress.direction) || '—'}</strong>
                </div>
                <div>
                  <span>已用时</span>
                  <strong>{(progress.elapsed_ms / 1000).toFixed(1)} s</strong>
                </div>
                <div>
                  <span>已传输</span>
                  <strong>{formatBytes(progress.bytes)}</strong>
                </div>
                <div>
                  <span>实时速率</span>
                  <strong>{formatMbps(progress.mbps)} Mbps</strong>
                </div>
              </div>
            </div>
          )}

          {report && (
            <div className="linktest-report" aria-live="polite">
              <div className="linktest-result-grid">
                <div className="linktest-result">
                  <span>上传速率</span>
                  <strong>{formatMbps(report.upload_mbps)}<small>Mbps</small></strong>
                </div>
                <div className="linktest-result">
                  <span>下载速率</span>
                  <strong>{formatMbps(report.download_mbps)}<small>Mbps</small></strong>
                </div>
                <div className="linktest-result">
                  <span>往返延迟 RTT</span>
                  <strong>{formatMilliseconds(report.rtt_ms)}</strong>
                </div>
                <div className="linktest-result">
                  <span>抖动</span>
                  <strong>{formatMilliseconds(report.jitter_ms)}</strong>
                </div>
              </div>
              <div className="linktest-report__meta">
                <div>
                  <span>上传字节</span>
                  <strong>{formatBytes(report.upload_bytes)}</strong>
                </div>
                <div>
                  <span>下载字节</span>
                  <strong>{formatBytes(report.download_bytes)}</strong>
                </div>
                <div>
                  <span>实际耗时</span>
                  <strong>{(report.duration_ms / 1000).toFixed(1)} s</strong>
                </div>
                <div>
                  <span>取消状态</span>
                  <strong>{report.cancelled ? '已取消，保留部分结果' : '正常完成'}</strong>
                </div>
                <div>
                  <span>协议</span>
                  <strong>{report.protocol}</strong>
                </div>
              </div>
            </div>
          )}

          <div className="linktest-protocol-note">
            使用 NETVORO TCP/2 协议（连接码通过 UDP 广播在同网段发现），与第三方 iperf3 不兼容；结果反映两端无线链路与 AP 转发的综合表现。
          </div>
        </div>
      </section>
    </div>
  )
}
