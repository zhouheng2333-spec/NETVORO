import { useCallback, useEffect, useState } from 'react'
import type { NavKey } from '../components/Rail'
import { isAndroid } from '../lib/platform'
import {
  api,
  toAppError,
  type AppError,
  type DiagnoseReport,
  type DiagnoseStep,
  type FixAction,
} from '../lib/ipc'
import { t, tb } from '../lib/i18n'

interface Props {
  adapterId: string | null
  adapterName: string | null
  onNavigate: (key: NavKey) => void
}

const LAYERS: { key: string; label: string; hint: string }[] = [
  { key: 'link', label: '物理链路', hint: '网卡启用状态与连接情况' },
  { key: 'loopback', label: '本机回环', hint: 'ping 127.0.0.1，不通多为网卡驱动问题' },
  { key: 'ip', label: 'IP 配置', hint: 'IPv4 地址与掩码合法性，169.254 开头为未拿到地址' },
  { key: 'dhcp', label: 'DHCP 分配', hint: '地址来源与租约状态' },
  { key: 'gateway', label: '网关与网段', hint: '网关是否同网段且可达（ping 网关）' },
  { key: 'route', label: '默认路由', hint: '是否存在 0.0.0.0/0 默认路由（route print）' },
  { key: 'arp', label: 'ARP 冲突', hint: '同 IP 是否对应多个 MAC（arp -a）' },
  { key: 'dns_config', label: 'DNS 配置', hint: '是否配置了 DNS 服务器' },
  { key: 'dns_resolve', label: 'DNS 解析', hint: '实测解析 www.baidu.com（nslookup）' },
  { key: 'internet', label: '上游连通', hint: 'ping 8.8.8.8 测试外网出口' },
  { key: 'tracert', label: '路由跟踪', hint: '逐跳查路径，定位故障点（tracert）' },
  { key: 'anomy', label: '异常连接', hint: 'SYN_SENT 数量等，疑似中毒特征（netstat）' },
]

const ICON_OK = (
  <svg width="12" height="12" viewBox="0 0 24 24" fill="none">
    <path d="M5 12.5 9.5 17 19 7" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" />
  </svg>
)

const ICON_WARN = (
  <svg width="12" height="12" viewBox="0 0 24 24" fill="none">
    <path d="M12 4.5 21 20H3L12 4.5z" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" />
    <path d="M12 10v4.2M12 17.2h.01" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
  </svg>
)

const ICON_FAIL = (
  <svg width="12" height="12" viewBox="0 0 24 24" fill="none">
    <path d="M6 6l12 12M18 6 6 18" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" />
  </svg>
)

const ICON_SHIELD = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <path
      d="M12 3l7 3v5.5c0 4.3-2.9 8.1-7 9.5-4.1-1.4-7-5.2-7-9.5V6l7-3z"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinejoin="round"
    />
    <path d="M9 12.2l2.1 2.1L15.4 10" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
  </svg>
)

function stateIcon(state: string) {
  if (state === 'ok') return ICON_OK
  if (state === 'fail') return ICON_FAIL
  if (state === 'warn') return ICON_WARN
  return null
}

function fmtTime(ms: number): string {
  if (!ms) return '—'
  return new Date(ms).toLocaleTimeString('zh-CN', { hour12: false })
}

export default function DiagnoseView({ adapterId, adapterName, onNavigate }: Props) {
  const [running, setRunning] = useState(false)
  const [steps, setSteps] = useState<DiagnoseStep[]>([])
  const [report, setReport] = useState<DiagnoseReport | null>(null)
  const [error, setError] = useState<AppError | null>(null)
  const [busyFix, setBusyFix] = useState<string | null>(null)
  const [notice, setNotice] = useState<string | null>(null)

  useEffect(() => {
    let dispose: (() => void) | undefined
    api
      .onDiagnoseProgress((payload) => {
        setSteps(payload.steps)
        if (payload.phase !== 'running') setRunning(false)
      })
      .then((unlisten) => {
        dispose = unlisten
      })
      .catch(() => undefined)
    return () => dispose?.()
  }, [])

  useEffect(() => {
    if (!notice) return
    const timer = window.setTimeout(() => setNotice(null), 6000)
    return () => window.clearTimeout(timer)
  }, [notice])

  const start = useCallback(async () => {
    if (running) return
    setError(null)
    setNotice(null)
    setReport(null)
    setSteps([])
    setRunning(true)
    try {
      const result = await api.diagnose(adapterId)
      setReport(result)
      setSteps(result.steps)
    } catch (e) {
      setError(toAppError(e))
    } finally {
      setRunning(false)
    }
  }, [running, adapterId])

  const cancel = useCallback(async () => {
    try {
      await api.cancelDiagnose()
    } catch {
      /* 取消失败时让后端自然结束 */
    }
  }, [])

  const runFix = useCallback(
    async (fix: FixAction) => {
      if (fix.id === 'open_dns') {
        onNavigate('dns')
        return
      }
      if (fix.id === 'open_toolbox') {
        onNavigate('toolbox')
        return
      }
      if (fix.id === 'rerun') {
        void start()
        return
      }
      setBusyFix(fix.id)
      setError(null)
      setNotice(null)
      try {
        if (fix.id === 'flush_dns') {
          await api.flushDns()
          setNotice(t('已刷新 DNS 解析缓存，正在重新诊断…'))
        } else if (fix.id === 'renew_ip') {
          const result = await api.renewIp()
          setNotice(
            result.ipv4.length
              ? t('续租完成，当前地址 {0}，正在重新诊断…', result.ipv4.join(' / '))
              : t('续租完成，正在重新诊断…'),
          )
        }
        await start()
      } catch (e) {
        setError(toAppError(e))
      } finally {
        setBusyFix(null)
      }
    },
    [onNavigate, start],
  )

  const stepByKey = new Map(steps.map((s) => [s.key, s]))
  const completed = steps.length
  const percent = report ? 100 : running ? Math.max(4, (completed / LAYERS.length) * 100) : 0
  const verdict = report?.root_cause
  const visibleFixes = verdict
    ? isAndroid
      ? verdict.fixes.filter((fix) => fix.id !== 'open_dns' && fix.id !== 'open_toolbox')
      : verdict.fixes
    : []

  return (
    <div className="diag-view">
      <section className="panel diag-hero">
        <div className="panel__body diag-hero__body">
          <div className="diag-hero__text">
            <div className="diag-hero__title">
              {ICON_SHIELD}
              {t('一键体检')}
              {report && (
                <span className="diag-hero__time">
                  {t('耗时 {0} ms · {1}', report.duration_ms, fmtTime(report.ts_ms))}
                </span>
              )}
            </div>
            <div className="diag-hero__sub">
              {adapterName ? (
                <>
                  {t('目标链路')} <strong>{tb(adapterName)}</strong> · {t('按 链路 → IP → DHCP → 网关 → DNS → 上游 逐层定位')}
                </>
              ) : (
                t('未检测到活动网卡，仍可运行诊断以确认断开原因')
              )}
            </div>
            {running && (
              <div className="diag-progress">
                <div className="diag-progress__bar">
                  <div className="diag-progress__fill" style={{ width: `${percent}%` }} />
                </div>
                <span className="diag-progress__text">
                  {t('{0}/{1} 层完成', completed, LAYERS.length)}
                </span>
              </div>
            )}
            {notice && (
              <div className="status-line status-line--ok" style={{ marginTop: 10 }}>
                <span className="notice-dot notice-dot--ok" />
                <strong>{notice}</strong>
              </div>
            )}
          </div>

          <div className="diag-hero__actions">
            {running ? (
              <button className="btn btn--ghost" onClick={cancel}>
                {t('取消诊断')}
              </button>
            ) : (
              <button className="btn btn--primary" onClick={start}>
                {t('开始诊断')}
              </button>
            )}
          </div>
        </div>
        {error && (
          <div className="error-bar" style={{ marginBottom: 14 }}>
            <div>
              <div>{tb(error.message)}</div>
              {error.detail && <div className="error-bar__detail">{tb(error.detail)}</div>}
            </div>
          </div>
        )}
      </section>

      {verdict && (
        <section className={`panel verdict verdict--${verdict.severity}`}>
          <div className="panel__body verdict__body">
            <div className="verdict__head">
              <span className="verdict__icon">{stateIcon(verdict.severity === 'ok' ? 'ok' : verdict.severity === 'warn' ? 'warn' : 'fail')}</span>
              <div>
                <div className="verdict__title">{tb(verdict.title)}</div>
                <div className="verdict__detail">{tb(verdict.detail)}</div>
              </div>
            </div>
            <div className="verdict__suggestion">
              <span className="verdict__label">{t('建议')}</span>
              {tb(verdict.suggestion)}
            </div>
            {report && report.evidence.length > 0 && (
              <ul className="verdict__evidence">
                {report.evidence.map((line) => (
                  <li key={line}>{tb(line)}</li>
                ))}
              </ul>
            )}
            {visibleFixes.length > 0 && (
              <div className="verdict__actions">
                {visibleFixes.map((fix, index) => (
                  <button
                    key={fix.id}
                    className={`btn ${index === 0 ? 'btn--primary' : 'btn--ghost'}`}
                    onClick={() => void runFix(fix)}
                    disabled={busyFix !== null || running}
                  >
                    {busyFix === fix.id ? t('执行中…') : tb(fix.label)}
                  </button>
                ))}
              </div>
            )}
          </div>
        </section>
      )}

      <section className="panel diag-steps">
        <div className="panel__head">
          <div className="panel__title">{t('分层检查')}</div>
          <span className="overview-lower__count">
            {running ? t('执行中') : report ? (report.cancelled ? t('已取消') : t('已完成')) : t('待运行')}
          </span>
        </div>
        <div className="panel__body">
          <ul className="diag-step-list">
            {LAYERS.map((layer, index) => {
              const step = stepByKey.get(layer.key)
              const active = running && !step && index === completed
              const state = step?.state ?? (active ? 'active' : 'pending')
              return (
                <li className={`diag-step diag-step--${state}`} key={layer.key}>
                  <span className="diag-step__dot">
                    {step ? stateIcon(step.state) : <span className="diag-step__pulse" />}
                  </span>
                  <span className="diag-step__label">{step?.label ? tb(step.label) : t(layer.label)}</span>
                  <span className="diag-step__detail">{step?.detail ? tb(step.detail) : t(layer.hint)}</span>
                  <span className="diag-step__time">
                    {step && step.elapsed_ms > 0 ? `${step.elapsed_ms} ms` : ''}
                  </span>
                </li>
              )
            })}
          </ul>
        </div>
      </section>
    </div>
  )
}
