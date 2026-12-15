import { useCallback, useEffect, useState } from 'react'
import type { NavKey } from '../components/Rail'
import {
  api,
  toAppError,
  type AppError,
  type NatProgress,
  type NatReport,
} from '../lib/ipc'
import { t, tb } from '../lib/i18n'

interface Props {
  adapterId: string | null
  adapterName: string | null
  onNavigate: (key: NavKey) => void
}

const ICON_GLOBE = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <circle cx="12" cy="12" r="8.6" stroke="currentColor" strokeWidth="1.6" />
    <path d="M3.4 12h17.2M12 3.4c2.4 2.3 3.6 5.3 3.6 8.6s-1.2 6.3-3.6 8.6c-2.4-2.3-3.6-5.3-3.6-8.6S9.6 5.7 12 3.4z" stroke="currentColor" strokeWidth="1.4" />
  </svg>
)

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

function stateIcon(state: string) {
  if (state === 'ok') return ICON_OK
  if (state === 'fail') return ICON_FAIL
  if (state === 'warn') return ICON_WARN
  return null
}

const TYPE_HINT: Record<string, string> = {
  OPEN: '公网直连',
  FULL_CONE: '全锥形',
  RESTRICTED: '地址受限',
  PORT_RESTRICTED: '端口受限',
  SYMMETRIC: '对称型',
  BLOCKED: 'UDP 被阻断',
  UNKNOWN: '无法确定',
}

/// 过滤行为结论 → 文案（后端 filter_state）
const FILTER_LABEL: Record<string, string> = {
  full_cone: '任意地址可回连',
  restricted: '仅换端口可回连',
  port_restricted: '换 IP/端口均无回包',
  unsupported: '服务端未实现该属性',
  skipped: '未执行过滤测试',
  unknown: '未获得有效结论',
}

function filterStateTone(state: string | null | undefined): string {
  if (state === 'full_cone') return 'ok'
  if (state === 'restricted' || state === 'port_restricted') return 'warn'
  return 'skip'
}

export default function NatView({ adapterId, adapterName, onNavigate }: Props) {
  const [running, setRunning] = useState(false)
  const [progress, setProgress] = useState<NatProgress | null>(null)
  const [report, setReport] = useState<NatReport | null>(null)
  const [error, setError] = useState<AppError | null>(null)
  const [cancelling, setCancelling] = useState(false)

  useEffect(() => {
    let dispose: (() => void) | undefined
    api
      .onNatProgress((payload) => {
        setProgress(payload)
        if (payload.phase === 'done') setRunning(false)
      })
      .then((unlisten) => {
        dispose = unlisten
      })
      .catch(() => undefined)
    return () => dispose?.()
  }, [])

  const start = useCallback(async () => {
    if (running) return
    setError(null)
    setProgress(null)
    setReport(null)
    setCancelling(false)
    setRunning(true)
    try {
      const result = await api.natDetect(adapterId)
      setReport(result)
    } catch (e) {
      setError(toAppError(e))
    } finally {
      setRunning(false)
    }
  }, [running, adapterId])

  const cancel = useCallback(async () => {
    setCancelling(true)
    try {
      await api.cancelNat()
    } catch {
      setCancelling(false)
    }
  }, [])

  const tests = report?.tests ?? progress?.tests ?? []
  const completed = report?.tests.length ?? progress?.completed ?? 0

  const total = progress?.total ?? 6
  const percent = report ? 100 : running ? Math.max(4, (completed / total) * 100) : 0
  const publicAddr = report?.public_ip
    ? `${report.public_ip}${report.public_port ? `:${report.public_port}` : ''}`
    : null
  const localAddr = report?.local_ip
    ? `${report.local_ip}${report.local_port ? `:${report.local_port}` : ''}`
    : null

  // 判定依据：服务器数量决定「映射一致性」能否交叉验证
  const serverCount = report?.server_count ?? 0
  const crossChecked = serverCount >= 2
  const filterState = report?.filter_state ?? 'unknown'

  return (
    <div className="nat-view">
      <section className="panel nat-hero">
        <div className="panel__body nat-hero__body">
          <div className="nat-hero__text">
            <div className="nat-hero__title">
              {ICON_GLOBE}
              {t('NAT 环境检测')}
              {report && (
                <span className="diag-hero__time">
                  {t('耗时 {0} ms · {1}', report.duration_ms, t(TYPE_HINT[report.nat_type] ?? report.nat_type))}
                </span>
              )}
            </div>
            <div className="nat-hero__sub">
              {adapterName ? (
                <>
                  {t('经由')} <strong>{tb(adapterName)}</strong> {t('向公共 STUN 服务器探测映射地址与过滤行为')}
                </>
              ) : (
                t('未检测到活动网卡，检测可能无法完成')
              )}
            </div>

            {(running || report) && (
              <div className="diag-progress">
                <div className="diag-progress__bar">
                  <div className="diag-progress__fill" style={{ width: `${percent}%` }} />
                </div>
                <span className="diag-progress__text">
                  {t('{0}/{1} 项完成', completed, total)}
                </span>
              </div>
            )}

            {(localAddr || publicAddr) && (
              <div className="nat-cards">
                <div className="nat-card">
                  <div className="nat-card__label">{t('本机出口')}</div>
                  <div className="nat-card__value">{localAddr ?? '—'}</div>
                  <div className="nat-card__hint">{t('UDP 套接字绑定地址')}</div>
                </div>
                <div className="nat-card">
                  <div className="nat-card__label">{t('公网映射')}</div>
                  <div className="nat-card__value">{publicAddr ?? '—'}</div>
                  <div className="nat-card__hint">
                    {report?.cgnat ? t('运营商级 NAT 地址') : t('STUN 观测到的外部地址')}
                  </div>
                </div>
              </div>
            )}

            {report && (
              <div className="nat-flags">
                <span className={`badge${report.cgnat ? ' badge--warn' : ' badge--ok'}`}>
                  {report.cgnat ? 'CGNAT 100.64/10' : t('非 CGNAT')}
                </span>
                <span className={`badge${report.port_preserved ? ' badge--ok' : ' badge--muted'}`}>
                  {t('端口')}{report.port_preserved ? t('保持') : t('转换')}
                </span>
                <span className={`badge${report.mapping_consistent ? ' badge--ok' : ' badge--warn'}`}>
                  {t('映射')}{report.mapping_consistent ? t('一致') : t('随目标变化')}
                </span>
                <span className="badge badge--muted">{t('{0} 台服务器', serverCount || 1)}</span>
                {report.local_private && <span className="badge badge--muted">{t('私有出口')}</span>}
              </div>
            )}
          </div>

          <div className="nat-hero__actions">
            {running ? (
              <button className="btn btn--ghost" onClick={cancel} disabled={cancelling}>
                {cancelling ? t('正在停止…') : t('停止检测')}
              </button>
            ) : (
              <button className="btn btn--primary" onClick={start}>
                {t('开始检测')}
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

      {report && (
        <section className={`panel verdict verdict--${report.severity}`}>
          <div className="panel__body verdict__body">
            <div className="verdict__head">
              <span className="verdict__icon">
                {stateIcon(report.severity === 'ok' ? 'ok' : report.severity === 'warn' ? 'warn' : 'fail')}
              </span>
              <div>
                <div className="verdict__title">{tb(report.type_label)}</div>
                <div className="verdict__detail">{tb(report.detail)}</div>
              </div>
            </div>
            {report.cgnat && (
              <div className="nat-cgnat">
                <span className="nat-cgnat__icon">{ICON_WARN}</span>
                <div>
                  <div className="nat-cgnat__title">{t('运营商级 NAT（CGNAT）')}</div>
                  <div className="nat-cgnat__desc">
                    {t('公网侧地址落在 100.64.0.0/10，运营商侧已做一次 NAT，路由器端口映射不会生效；需向运营商申请公网')}
                    {t('IP 或改用 IPv6。')}
                  </div>
                </div>
              </div>
            )}
            <div className="nat-basis">
              <div className="nat-basis__item">
                <div className="nat-basis__label">{t('映射一致性')}</div>
                <div
                  className={`nat-basis__value nat-basis__value--${
                    crossChecked ? (report.mapping_consistent ? 'ok' : 'fail') : 'skip'
                  }`}
                >
                  {crossChecked ? (report.mapping_consistent ? t('一致') : t('随目标变化')) : t('未交叉验证')}
                </div>
                <div className="nat-basis__hint">
                  {crossChecked
                    ? (report.mapping_consistent
                        ? t('{0} 台服务器返回同一映射', serverCount)
                        : t('{0} 台服务器返回不同映射', serverCount))
                    : t('可用服务器不足 2 台，无法比对映射')}
                </div>
              </div>
              <div className="nat-basis__item">
                <div className="nat-basis__label">{t('端口保持')}</div>
                <div
                  className={`nat-basis__value nat-basis__value--${report.port_preserved ? 'ok' : 'warn'}`}
                >
                  {report.port_preserved ? t('保持') : t('已转换')}
                </div>
                <div className="nat-basis__hint">
                  {report.local_port ?? '?'} → {report.public_port ?? '?'}
                </div>
              </div>
              <div className="nat-basis__item">
                <div className="nat-basis__label">{t('过滤行为')}</div>
                <div className={`nat-basis__value nat-basis__value--${filterStateTone(filterState)}`}>
                  {t(FILTER_LABEL[filterState] ?? '未获得有效结论')}
                </div>
                <div className="nat-basis__hint">
                  {report.filter_supported === false
                    ? t('候选服务器均未实现 CHANGE-REQUEST')
                    : report.filter_supported
                      ? t('已由支持该属性的服务器验证')
                      : t('无 CHANGE-REQUEST 证据')}
                </div>
              </div>
            </div>
            <div className="verdict__suggestion">
              <span className="verdict__label">{t('建议')}</span>
              {tb(report.suggestion)}
            </div>
            {report.evidence.length > 0 && (
              <ul className="verdict__evidence">
                {report.evidence.map((line) => (
                  <li key={line}>{tb(line)}</li>
                ))}
              </ul>
            )}
            {report.severity === 'error' && (
              <div className="verdict__actions">
                <button className="btn btn--ghost" onClick={() => onNavigate('diagnose')}>
                  {t('去断网诊断')}
                </button>
                <button className="btn btn--ghost" onClick={start}>
                  {t('重新检测')}
                </button>
              </div>
            )}
          </div>
        </section>
      )}

      <section className="panel">
        <div className="panel__head">
          <div className="panel__title">{t('探测明细')}</div>
          <span className="overview-lower__count">
            {running ? t('检测中') : report ? t('已完成') : t('待检测')}
          </span>
        </div>
        <div className="panel__body">
          {tests.length === 0 ? (
            <div className="empty">
              <div className="empty__title">{t('尚未检测')}</div>
              <div className="empty__hint">
                {t('将依次测试：UDP 出站、STUN 服务器可达、映射地址、多服务器映射一致性、CHANGE-REQUEST')}
                {t('过滤行为。')}
              </div>
            </div>
          ) : (
            <ul className="diag-step-list">
              {tests.map((test) => (
                <li className={`diag-step diag-step--${test.state}`} key={test.key}>
                  <span className="diag-step__dot">{stateIcon(test.state)}</span>
                  <span className="diag-step__label">{tb(test.label)}</span>
                  <span className="diag-step__detail">{tb(test.detail)}</span>
                  <span className="diag-step__time" />
                </li>
              ))}
            </ul>
          )}
        </div>
      </section>
    </div>
  )
}
