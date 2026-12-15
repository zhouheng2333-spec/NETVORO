import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  api,
  toAppError,
  type AppError,
  type ToolboxArpReport,
  type ToolboxNetstatReport,
  type ToolboxNslookupResult,
  type ToolboxPingProgress,
  type ToolboxPingReport,
  type ToolboxPingSample,
  type ToolboxPortCheckResult,
  type ToolboxRouteReport,
  type ToolboxTraceReport,
} from '../lib/ipc'
import { t, tb } from '../lib/i18n'

function fmtMs(v: number | null | undefined): string {
  if (v == null) return '—'
  return `${v} ms`
}

// 轻量图标（统一 16px）
function Icon({ path }: { path: string }) {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" aria-hidden>
      <path
        d={path}
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  )
}

const ICONS = {
  ping: 'M12 2v6M12 16v6M2 12h6M16 12h6M5 5l3.5 3.5M15.5 15.5 19 19M19 5l-3.5 3.5M8.5 15.5 5 19',
  route: 'M4 6h16M4 12h16M4 18h10',
  port: 'M4 12h4M16 12h4M12 4v4M12 16v4M8 12a4 4 0 1 1 8 0 4 4 0 0 1-8 0z',
  dns: 'M12 3v18M5 7h14M5 12h14M5 17h14',
  arp: 'M4 6h16M4 12h16M4 18h16',
  route2: 'M3 12l9-8 9 8M5 10v10h14V10',
  netstat: 'M4 4h16v16H4zM4 9h16M4 14h16M9 4v16',
  refresh: 'M4 12a8 8 0 0 1 14-5.3M20 12a8 8 0 0 1-14 5.3M18 4v4h-4M6 20v-4h4',
}

export default function ToolboxView() {
  const [notice, setNotice] = useState<{ text: string; kind: 'ok' | 'err' } | null>(null)

  // ---- 共享：长 Ping 进度监听 ----
  const [pingProg, setPingProg] = useState<ToolboxPingProgress | null>(null)
  const [pingRunning, setPingRunning] = useState(false)
  const [pingReport, setPingReport] = useState<ToolboxPingReport | null>(null)
  const [pingError, setPingError] = useState<AppError | null>(null)
  const [liveSamples, setLiveSamples] = useState<ToolboxPingSample[]>([])
  const [pingTarget, setPingTarget] = useState('8.8.8.8')
  const [pingDuration, setPingDuration] = useState(60)

  // ---- 各工具独立状态 ----
  const [traceTarget, setTraceTarget] = useState('8.8.8.8')
  const [traceMaxHops, setTraceMaxHops] = useState(12)
  const [traceTimeout, setTraceTimeout] = useState(1000)
  const [traceLoading, setTraceLoading] = useState(false)
  const [traceReport, setTraceReport] = useState<ToolboxTraceReport | null>(null)
  const [traceError, setTraceError] = useState<AppError | null>(null)

  const [portHost, setPortHost] = useState('8.8.8.8')
  const [portNum, setPortNum] = useState<number>(53)
  const [portLoading, setPortLoading] = useState(false)
  const [portResult, setPortResult] = useState<ToolboxPortCheckResult | null>(null)
  const [portError, setPortError] = useState<AppError | null>(null)

  const [nsDomain, setNsDomain] = useState('www.baidu.com')
  const [nsServer, setNsServer] = useState('')
  const [nsLoading, setNsLoading] = useState(false)
  const [nsResult, setNsResult] = useState<ToolboxNslookupResult | null>(null)
  const [nsError, setNsError] = useState<AppError | null>(null)

  const [arpLoading, setArpLoading] = useState(false)
  const [arpReport, setArpReport] = useState<ToolboxArpReport | null>(null)
  const [arpError, setArpError] = useState<AppError | null>(null)
  const [arpBusy, setArpBusy] = useState(false)

  const [routeLoading, setRouteLoading] = useState(false)
  const [routeReport, setRouteReport] = useState<ToolboxRouteReport | null>(null)
  const [routeError, setRouteError] = useState<AppError | null>(null)

  const [nsPort, setNsPort] = useState<string>('')
  const [nsState, setNsState] = useState<string>('')
  const [netLoading, setNetLoading] = useState(false)
  const [netReport, setNetReport] = useState<ToolboxNetstatReport | null>(null)
  const [netError, setNetError] = useState<AppError | null>(null)
  const [killBusy, setKillBusy] = useState<number | null>(null)

  const [flushBusy, setFlushBusy] = useState(false)

  const samplesEndRef = useRef<HTMLDivElement>(null)

  // 注册全局长 Ping 进度事件
  useEffect(() => {
    let dispose: (() => void) | undefined
    api
      .onToolboxPingProgress((p) => {
        setPingProg(p)
        if (p.phase === 'running') {
          setLiveSamples((prev) =>
            [...prev, { seq: p.seq, rtt_ms: p.last_rtt_ms, ok: p.last_rtt_ms != null }].slice(-200),
          )
        }
        if (p.phase !== 'running') setPingRunning(false)
      })
      .then((un) => {
        dispose = un
      })
      .catch(() => undefined)
    return () => dispose?.()
  }, [])

  useEffect(() => {
    if (!notice) return
    const t = window.setTimeout(() => setNotice(null), 5000)
    return () => window.clearTimeout(t)
  }, [notice])

  useEffect(() => {
    samplesEndRef.current?.scrollTo({ top: samplesEndRef.current.scrollHeight })
  }, [pingProg?.seq])

  const flash = useCallback((text: string, kind: 'ok' | 'err' = 'ok') => {
    setNotice({ text, kind })
  }, [])

  // ---- 长 Ping ----
  const startPing = useCallback(async () => {
    if (pingRunning) return
    if (!pingTarget.trim()) {
      flash(t('请输入目标地址'), 'err')
      return
    }
    setPingRunning(true)
    setPingError(null)
    setPingReport(null)
    setPingProg(null)
    setLiveSamples([])
    try {
      const r = await api.toolboxLongPing(pingTarget.trim(), pingDuration)
      setPingReport(r)
      flash(r.cancelled ? t('已停止长 Ping') : t('长 Ping 完成：{0}/{1} 收到，丢包 {2}%', r.received, r.sent, r.loss))
    } catch (e) {
      setPingError(toAppError(e))
      flash(t('长 Ping 失败'), 'err')
    } finally {
      setPingRunning(false)
    }
  }, [pingRunning, pingTarget, pingDuration, flash])

  const cancelTask = useCallback(async () => {
    try {
      await api.toolboxCancel()
    } catch {
      /* ignore */
    }
  }, [])

  // ---- 路由跟踪 ----
  const runTrace = useCallback(async () => {
    if (!traceTarget.trim()) return flash(t('请输入目标地址'), 'err')
    setTraceLoading(true)
    setTraceError(null)
    setTraceReport(null)
    try {
      setTraceReport(await api.toolboxTracert(traceTarget.trim(), traceMaxHops, traceTimeout))
    } catch (e) {
      setTraceError(toAppError(e))
    } finally {
      setTraceLoading(false)
    }
  }, [traceTarget, traceMaxHops, traceTimeout, flash])

  // ---- 端口检测 ----
  const runPort = useCallback(async () => {
    if (!portHost.trim() || !portNum) return flash(t('请输入主机与端口'), 'err')
    setPortLoading(true)
    setPortError(null)
    setPortResult(null)
    try {
      setPortResult(await api.toolboxPortCheck(portHost.trim(), portNum))
    } catch (e) {
      setPortError(toAppError(e))
    } finally {
      setPortLoading(false)
    }
  }, [portHost, portNum, flash])

  // ---- DNS 查询 ----
  const runNs = useCallback(async () => {
    if (!nsDomain.trim()) return flash(t('请输入域名'), 'err')
    setNsLoading(true)
    setNsError(null)
    setNsResult(null)
    try {
      setNsResult(await api.toolboxNslookup(nsDomain.trim(), nsServer.trim() || undefined))
    } catch (e) {
      setNsError(toAppError(e))
    } finally {
      setNsLoading(false)
    }
  }, [nsDomain, nsServer, flash])

  // ---- ARP ----
  const runArp = useCallback(async () => {
    setArpLoading(true)
    setArpError(null)
    setArpReport(null)
    try {
      setArpReport(await api.toolboxArpList())
    } catch (e) {
      setArpError(toAppError(e))
    } finally {
      setArpLoading(false)
    }
  }, [])

  const flushArp = useCallback(async () => {
    if (!window.confirm(t('确认清空本机 ARP 缓存（arp -d *）？该操作需要管理员权限。'))) return
    setArpBusy(true)
    try {
      await api.toolboxArpFlush()
      flash(t('ARP 缓存已清空'))
      await runArp()
    } catch (e) {
      flash(toAppError(e).message || t('清空失败'), 'err')
    } finally {
      setArpBusy(false)
    }
  }, [runArp, flash])

  // ---- 路由表 ----
  const runRoute = useCallback(async () => {
    setRouteLoading(true)
    setRouteError(null)
    setRouteReport(null)
    try {
      setRouteReport(await api.toolboxRouteList())
    } catch (e) {
      setRouteError(toAppError(e))
    } finally {
      setRouteLoading(false)
    }
  }, [])

  // ---- 网络连接 ----
  const runNet = useCallback(async () => {
    setNetLoading(true)
    setNetError(null)
    setNetReport(null)
    try {
      const raw = nsPort.trim()
      if (raw) {
        const port = Number(raw)
        if (!Number.isInteger(port) || port <= 0 || port > 65535) {
          flash(t('端口号不合法'), 'err')
          return
        }
      }
      // 拉取全量连接，过滤完全交给前端 useMemo，避免“后端子集再过滤”导致换条件后为空。
      setNetReport(await api.toolboxNetstatList(null, undefined))
    } catch (e) {
      setNetError(toAppError(e))
    } finally {
      setNetLoading(false)
    }
  }, [nsPort, flash])

  const killPid = useCallback(
    async (pid: number) => {
      if (!window.confirm(t('确认结束进程 PID {0}？该操作不可撤销。', pid))) return
      setKillBusy(pid)
      try {
        await api.toolboxKillProcess(pid)
        flash(t('已结束进程 {0}', pid))
        await runNet()
      } catch (e) {
        flash(tb(toAppError(e).message) || t('结束进程失败'), 'err')
      } finally {
        setKillBusy(null)
      }
    },
    [runNet, flash],
  )

  // 前端实时过滤：输入端口/选择状态后立即筛选已加载的连接，无需重新点击“查看连接”。
  const filteredEntries = useMemo(() => {
    if (!netReport) return []
    const port = nsPort.trim()
    const st = nsState
    const portOf = (addr: string) => addr.split(':').pop() || ''
    return netReport.entries.filter((e) => {
      if (st && e.state !== st) return false
      if (port && portOf(e.local) !== port && portOf(e.foreign) !== port) return false
      return true
    })
  }, [netReport, nsPort, nsState])

  // ---- 刷新 DNS 缓存 ----
  const runFlushDns = useCallback(async () => {
    setFlushBusy(true)
    try {
      await api.toolboxFlushDns()
      flash(t('DNS 缓存已刷新'))
    } catch (e) {
      flash(toAppError(e).message || t('刷新失败'), 'err')
    } finally {
      setFlushBusy(false)
    }
  }, [flash])

  const conflictIps = new Set((arpReport?.conflicts ?? []).map((c) => c.ip))
  // 运行中用进度事件累积的样本，结束后以完整报告样本为准
  const shownSamples = pingReport ? pingReport.samples : liveSamples

  return (
    <div className="toolbox">
      {notice && (
        <div className={`toolbox-toast toolbox-toast--${notice.kind}`}>{notice.text}</div>
      )}

      <header className="toolbox__head">
        <h2>{t('工具箱')}</h2>
        <p>
          {t('进阶网络排障工具。能自动判断的问题已在「断网诊断」完成；这里提供需要手动查看结果或执行操作的工具。')}
          {t('所有命令均在本机静默执行，不会弹出黑色控制台窗口。')}
        </p>
      </header>

      <div className="toolbox__grid">
        {/* 1. 持续长 Ping */}
        <section className="toolbox-card">
          <div className="toolbox-card__head">
            <span className="toolbox-card__icon">
              <Icon path={ICONS.ping} />
            </span>
            <div>
              <h3>{t('持续长 Ping')}</h3>
              <p className="toolbox-card__desc">
                {t('持续 ping 目标，排查间歇性卡顿与随机丢包。可设置较长时间观察。')}
              </p>
            </div>
          </div>
          <div className="toolbox-card__ctrls">
            <input
              className="toolbox-input"
              value={pingTarget}
              onChange={(e) => setPingTarget(e.target.value)}
              placeholder={t('目标 IP 或域名，如 8.8.8.8')}
              disabled={pingRunning}
            />
            <label className="toolbox-range">
              {t('时长 {0} 秒', pingDuration)}
              <input
                type="range"
                min={10}
                max={600}
                step={5}
                value={pingDuration}
                onChange={(e) => setPingDuration(Number(e.target.value))}
                disabled={pingRunning}
              />
            </label>
            <div className="toolbox-card__btns">
              {!pingRunning ? (
                <button className="btn btn--primary" onClick={startPing}>
                  {t('开始长 Ping')}
                </button>
              ) : (
                <button className="btn btn--danger" onClick={cancelTask}>
                  {t('停止')}
                </button>
              )}
            </div>
          </div>
          {(pingProg || pingReport || pingError) && (
            <div className="toolbox-card__out">
              {pingError && <div className="toolbox-err">{tb(pingError.message)}</div>}
              {pingProg && (
                <div className="toolbox-stats">
                  <span>{t('已发 {0}', pingProg.sent)}</span>
                  <span>{t('收到 {0}', pingProg.received)}</span>
                  <span>{t('丢包 {0}%', pingProg.loss)}</span>
                  <span>{t('最小 {0}', fmtMs(pingProg.min_ms))}</span>
                  <span>{t('最大 {0}', fmtMs(pingProg.max_ms))}</span>
                  <span>{t('平均 {0}', pingProg.avg_ms == null ? '—' : `${pingProg.avg_ms} ms`)}</span>
                  <span>{t('抖动 {0}', pingProg.jitter_ms == null ? '—' : `${pingProg.jitter_ms} ms`)}</span>
                </div>
              )}
              {pingReport && (
                <div className="toolbox-result">
                  {t(
                    '目标 {0}（{1}）：{2}/{3} 收到，丢包 {4}%，平均 {5}，抖动 {6}，用时 {7} 秒',
                    pingReport.target,
                    pingReport.target_ip,
                    pingReport.received,
                    pingReport.sent,
                    pingReport.loss,
                    pingReport.avg_ms == null ? '—' : `${pingReport.avg_ms} ms`,
                    pingReport.jitter_ms == null ? '—' : `${pingReport.jitter_ms} ms`,
                    (pingReport.duration_ms / 1000).toFixed(1),
                  )}
                  {pingReport.cancelled ? t('（已手动停止）') : ''}
                </div>
              )}
              {shownSamples.length > 0 && (
                <div className="toolbox-log" ref={samplesEndRef}>
                  {shownSamples.map((s) => (
                    <div key={s.seq} className={s.ok ? 'toolbox-log__ok' : 'toolbox-log__loss'}>
                      #{s.seq} {s.ok ? `${s.rtt_ms} ms` : t('超时')}
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
          <p className="toolbox-card__hint">
            {t('怎么看：丢包率高或 RTT 波动大（抖动大）说明链路不稳定；全部超时可能是目标禁 ping 或本机出口不通。')}
          </p>
        </section>

        {/* 2. 路由跟踪 */}
        <section className="toolbox-card">
          <div className="toolbox-card__head">
            <span className="toolbox-card__icon">
              <Icon path={ICONS.route} />
            </span>
            <div>
              <h3>{t('路由跟踪')}</h3>
              <p className="toolbox-card__desc">
                {t('逐跳显示到目标的路径，第一个全部「*」的跳就是疑似故障点。')}
              </p>
            </div>
          </div>
          <div className="toolbox-card__ctrls">
            <input
              className="toolbox-input"
              value={traceTarget}
              onChange={(e) => setTraceTarget(e.target.value)}
              placeholder={t('目标，如 8.8.8.8')}
              disabled={traceLoading}
            />
            <label className="toolbox-inline">
              {t('最大跳数')}
              <input
                className="toolbox-input toolbox-input--sm"
                type="number"
                min={1}
                max={30}
                value={traceMaxHops}
                onChange={(e) => setTraceMaxHops(Number(e.target.value))}
                disabled={traceLoading}
              />
            </label>
            <label className="toolbox-inline">
              {t('每跳超时(ms)')}
              <input
                className="toolbox-input toolbox-input--sm"
                type="number"
                min={200}
                max={5000}
                value={traceTimeout}
                onChange={(e) => setTraceTimeout(Number(e.target.value))}
                disabled={traceLoading}
              />
            </label>
            <div className="toolbox-card__btns">
              {traceLoading ? (
                <button className="btn btn--danger" onClick={cancelTask}>
                  {t('停止')}
                </button>
              ) : (
                <button className="btn btn--primary" onClick={runTrace}>
                  {t('开始跟踪')}
                </button>
              )}
            </div>
          </div>
          {traceError && <div className="toolbox-err">{tb(traceError.message)}</div>}
          {traceReport && (
            <div className="toolbox-card__out">
              {traceReport.cancelled && (
                <div className="toolbox-warn">{t('已停止跟踪，以下为已获取的跳数。')}</div>
              )}
              {traceReport.fault_hop != null && (
                <div className="toolbox-warn">
                  {t('疑似故障点：第 {0} 跳起无应答。第 1 跳通常是网关，第 2 跳通常是运营商，断在哪一跳就重点排查哪一段。', traceReport.fault_hop)}
                </div>
              )}
              <table className="toolbox-table">
                <thead>
                  <tr>
                    <th>{t('跳')}</th>
                    <th>RTT1</th>
                    <th>RTT2</th>
                    <th>RTT3</th>
                    <th>IP</th>
                  </tr>
                </thead>
                <tbody>
                  {traceReport.hops.map((h) => (
                    <tr key={h.hop} className={h.timed_out ? 'row-fault' : ''}>
                      <td>{h.hop}</td>
                      {h.rtts.map((r, i) => (
                        <td key={i}>{r == null ? '*' : `${r} ms`}</td>
                      ))}
                      <td>{h.ip ?? t('请求超时')}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
          <p className="toolbox-card__hint">
            {t('怎么看：正常每跳显示 IP 与三次延迟；某行三次都是「*」说明该跳无应答，是定位故障点的关键。')}
          </p>
        </section>

        {/* 3. 端口检测 */}
        <section className="toolbox-card">
          <div className="toolbox-card__head">
            <span className="toolbox-card__icon">
              <Icon path={ICONS.port} />
            </span>
            <div>
              <h3>{t('端口检测')}</h3>
              <p className="toolbox-card__desc">{t('等价 telnet，检测目标端口是否可达（能 ping 通但打不开网页时常用）。')}</p>
            </div>
          </div>
          <div className="toolbox-card__ctrls">
            <input
              className="toolbox-input"
              value={portHost}
              onChange={(e) => setPortHost(e.target.value)}
              placeholder={t('主机，如 8.8.8.8')}
              disabled={portLoading}
            />
            <input
              className="toolbox-input toolbox-input--sm"
              type="number"
              min={1}
              max={65535}
              value={portNum}
              onChange={(e) => setPortNum(Number(e.target.value))}
              disabled={portLoading}
            />
            <div className="toolbox-card__btns">
              <button className="btn btn--primary" onClick={runPort} disabled={portLoading}>
                {portLoading ? t('检测中…') : t('检测端口')}
              </button>
            </div>
          </div>
          {portError && <div className="toolbox-err">{tb(portError.message)}</div>}
          {portResult && (
            <div className="toolbox-card__out">
              <div
                className={`toolbox-result ${portResult.reachable ? 'result-ok' : 'result-fail'}`}
              >
                {portResult.reachable
                  ? t('端口可达：{0}:{1}（解析到 {2}），握手 {3} ms', portResult.host, portResult.port, portResult.resolved_ip ?? '—', portResult.rtt_ms ?? '—')
                  : t('端口不可达：{0}:{1} — {2}', portResult.host, portResult.port, tb(portResult.reason))}
              </div>
            </div>
          )}
          <p className="toolbox-card__hint">
            {t('怎么看：能 ping 通 IP 但端口不可达，说明端口被防火墙封禁或服务未监听；连接超时多为被拦截，连接拒绝多为端口未开放。')}
          </p>
        </section>

        {/* 4. DNS 查询 */}
        <section className="toolbox-card">
          <div className="toolbox-card__head">
            <span className="toolbox-card__icon">
              <Icon path={ICONS.dns} />
            </span>
            <div>
              <h3>{t('DNS 查询')}</h3>
              <p className="toolbox-card__desc">{t('等价 nslookup，排查域名解析故障。可指定 DNS 服务器对比结果。')}</p>
            </div>
          </div>
          <div className="toolbox-card__ctrls">
            <input
              className="toolbox-input"
              value={nsDomain}
              onChange={(e) => setNsDomain(e.target.value)}
              placeholder={t('域名，如 www.baidu.com')}
              disabled={nsLoading}
            />
            <input
              className="toolbox-input toolbox-input--sm"
              value={nsServer}
              onChange={(e) => setNsServer(e.target.value)}
              placeholder={t('DNS 服务器（可空=系统默认）')}
              disabled={nsLoading}
            />
            <div className="toolbox-card__btns">
              <button className="btn btn--primary" onClick={runNs} disabled={nsLoading}>
                {nsLoading ? t('查询中…') : t('查询')}
              </button>
            </div>
          </div>
          {nsError && <div className="toolbox-err">{tb(nsError.message)}</div>}
          {nsResult && (
            <div className="toolbox-card__out">
              {nsResult.ok ? (
                <div className="toolbox-result result-ok">
                  {t('解析成功：{0} → {1}', nsResult.domain, nsResult.addresses.join(', '))}
                  {nsResult.server ? t('（经 {0}）', nsResult.server) : t('（系统默认 DNS）')}
                  {nsResult.rtt_ms != null ? t('，耗时 {0} ms', nsResult.rtt_ms.toFixed(0)) : ''}
                </div>
              ) : (
                <div className="toolbox-result result-fail">
                  {t('解析失败：{0}', nsResult.error ? tb(nsResult.error) : t('未知原因'))}
                </div>
              )}
            </div>
          )}
          <p className="toolbox-card__hint">
            {t('怎么看：系统默认 DNS 解析失败但指定公共 DNS（如 223.5.5.5）成功，说明当前 DNS 服务器有问题，去「DNS 优选」更换即可。')}
          </p>
        </section>

        {/* 5. ARP 表 */}
        <section className="toolbox-card">
          <div className="toolbox-card__head">
            <span className="toolbox-card__icon">
              <Icon path={ICONS.arp} />
            </span>
            <div>
              <h3>{t('ARP 表与冲突')}</h3>
              <p className="toolbox-card__desc">
                {t('查看本机 IP 与 MAC 映射；同一 IP 对应两个不同 MAC 即为地址冲突。')}
              </p>
            </div>
          </div>
          <div className="toolbox-card__ctrls">
            <div className="toolbox-card__btns">
              <button className="btn btn--primary" onClick={runArp} disabled={arpLoading}>
                {arpLoading ? t('读取中…') : t('查看 ARP 表')}
              </button>
              <button
                className="btn btn--danger"
                onClick={flushArp}
                disabled={arpBusy}
                title={t('arp -d *，需要管理员权限')}
              >
                {arpBusy ? t('清空中…') : t('清空 ARP 缓存')}
              </button>
            </div>
          </div>
          {arpError && <div className="toolbox-err">{tb(arpError.message)}</div>}
          {arpReport && (
            <div className="toolbox-card__out">
              {arpReport.conflicts.length > 0 ? (
                <div className="toolbox-warn">
                  {t('发现 {0} 处 IP 冲突：', arpReport.conflicts.length)}
                  {arpReport.conflicts.map((c) => (
                    <span key={c.ip}>
                      {' '}
                      {c.ip}（{c.macs.join(' / ')}）
                    </span>
                  ))}
                  {t('。建议先清空缓存，再去交换机定位冲突设备。')}
                </div>
              ) : (
                <div className="toolbox-result result-ok">{t('未发现同一 IP 对应多个 MAC 的冲突。')}</div>
              )}
              <table className="toolbox-table">
                <thead>
                  <tr>
                    <th>{t('IP 地址')}</th>
                    <th>{t('MAC 地址')}</th>
                    <th>{t('类型')}</th>
                  </tr>
                </thead>
                <tbody>
                  {arpReport.entries.map((e, i) => (
                    <tr key={i} className={conflictIps.has(e.ip) ? 'row-fault' : ''}>
                      <td>{e.ip}</td>
                      <td>{e.mac}</td>
                      <td>{e.kind}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
          <p className="toolbox-card__hint">
            {t('怎么看：冲突行会高亮。出现冲突时先点「清空 ARP 缓存」，若仍冲突说明局域网内有设备抢占同一 IP，需在交换机上定位。')}
          </p>
        </section>

        {/* 6. 路由表 */}
        <section className="toolbox-card">
          <div className="toolbox-card__head">
            <span className="toolbox-card__icon">
              <Icon path={ICONS.route2} />
            </span>
            <div>
              <h3>{t('路由表')}</h3>
              <p className="toolbox-card__desc">{t('查看本机路由表，重点确认 0.0.0.0/0 默认路由是否存在。')}</p>
            </div>
          </div>
          <div className="toolbox-card__ctrls">
            <div className="toolbox-card__btns">
              <button className="btn btn--primary" onClick={runRoute} disabled={routeLoading}>
                {routeLoading ? t('读取中…') : t('查看路由表')}
              </button>
            </div>
          </div>
          {routeError && <div className="toolbox-err">{tb(routeError.message)}</div>}
          {routeReport && (
            <div className="toolbox-card__out">
              {routeReport.has_default ? (
                <div className="toolbox-result result-ok">{t('存在 0.0.0.0/0 默认路由（已高亮）。')}</div>
              ) : (
                <div className="toolbox-warn">
                  {t('未发现 0.0.0.0/0 默认路由！可尝试以管理员执行：route add 0.0.0.0 mask 0.0.0.0 网关IP')}
                </div>
              )}
              <table className="toolbox-table">
                <thead>
                  <tr>
                    <th>{t('目标')}</th>
                    <th>{t('掩码')}</th>
                    <th>{t('网关')}</th>
                    <th>{t('接口')}</th>
                    <th>{t('跃点')}</th>
                  </tr>
                </thead>
                <tbody>
                  {routeReport.entries.map((e, i) => (
                    <tr key={i} className={e.is_default ? 'row-default' : ''}>
                      <td>{e.destination}</td>
                      <td>{e.mask}</td>
                      <td>{e.gateway}</td>
                      <td>{e.interface}</td>
                      <td>{e.metric}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
          <p className="toolbox-card__hint">
            {t('怎么看：没有 0.0.0.0 默认路由时只能访问同网段设备，外网必然不通。黄色高亮行即默认路由。')}
          </p>
        </section>

        {/* 7. 网络连接 */}
        <section className="toolbox-card toolbox-card--wide">
          <div className="toolbox-card__head">
            <span className="toolbox-card__icon">
              <Icon path={ICONS.netstat} />
            </span>
            <div>
              <h3>{t('网络连接（netstat）')}</h3>
              <p className="toolbox-card__desc">
                {t('查看所有连接与监听端口，可按端口过滤定位占用进程并结束；大量 SYN_SENT 疑似中毒。')}
              </p>
            </div>
          </div>
          <div className="toolbox-card__ctrls">
            <input
              className="toolbox-input toolbox-input--sm"
              value={nsPort}
              onChange={(e) => setNsPort(e.target.value)}
              placeholder={t('按端口过滤（本地或远端，可空）')}
            />
            <select
              className="toolbox-input toolbox-input--sm"
              value={nsState}
              onChange={(e) => setNsState(e.target.value)}
            >
              <option value="">{t('全部状态')}</option>
              <option value="LISTENING">LISTENING</option>
              <option value="ESTABLISHED">ESTABLISHED</option>
              <option value="SYN_SENT">SYN_SENT</option>
              <option value="TIME_WAIT">TIME_WAIT</option>
              <option value="CLOSE_WAIT">CLOSE_WAIT</option>
            </select>
            <div className="toolbox-card__btns">
              <button className="btn btn--primary" onClick={runNet} disabled={netLoading}>
                {netLoading ? t('读取中…') : t('查看连接')}
              </button>
            </div>
          </div>
          {netError && <div className="toolbox-err">{tb(netError.message)}</div>}
          {netReport && (
            <div className="toolbox-card__out">
              {netReport.syn_sent_warn ? (
                <div className="toolbox-warn">
                  {t('SYN_SENT 连接 {0} 条，数量异常偏多，疑似中病毒，建议尽快查杀！', netReport.syn_sent)}
                </div>
              ) : (
                <div className="toolbox-result result-ok">
                  {t('SYN_SENT 连接 {0} 条，在正常范围内。', netReport.syn_sent)}
                </div>
              )}
              <div className="toolbox-table-wrap">
                <table className="toolbox-table">
                  <thead>
                    <tr>
                      <th>{t('协议')}</th>
                      <th>{t('本地地址')}</th>
                      <th>{t('远端地址')}</th>
                      <th>{t('状态')}</th>
                      <th>PID</th>
                      <th>{t('进程')}</th>
                      <th>{t('操作')}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {filteredEntries.length === 0 ? (
                      <tr>
                        <td colSpan={7} style={{ textAlign: 'center' }}>
                          {t('无匹配连接')}
                        </td>
                      </tr>
                    ) : (
                      filteredEntries.map((e, i) => (
                        <tr key={i} className={e.state === 'SYN_SENT' ? 'row-syn' : ''}>
                          <td>{e.proto}</td>
                          <td>{e.local}</td>
                          <td>{e.foreign}</td>
                          <td>{e.state || '—'}</td>
                          <td>{e.pid}</td>
                          <td>{e.process}</td>
                          <td>
                            <button
                              className="btn btn--sm btn--danger"
                              onClick={() => killPid(e.pid)}
                              disabled={killBusy === e.pid}
                            >
                              {killBusy === e.pid ? t('结束中…') : t('结束进程')}
                            </button>
                          </td>
                        </tr>
                      ))
                    )}
                  </tbody>
                </table>
              </div>
            </div>
          )}
          <p className="toolbox-card__hint">
            {t('怎么看：按端口过滤（本地或远端）可查到谁占用了该端口（最后一列进程名）；大量 SYN_SENT 向外发起连接大概率中病毒，应断网查杀。')}
          </p>
        </section>

        {/* 8. 刷新 DNS 缓存 */}
        <section className="toolbox-card">
          <div className="toolbox-card__head">
            <span className="toolbox-card__icon">
              <Icon path={ICONS.refresh} />
            </span>
            <div>
              <h3>{t('刷新 DNS 缓存')}</h3>
              <p className="toolbox-card__desc">
                {t('执行 ipconfig /flushdns，清空本机 DNS 解析缓存。换 DNS 或域名解析异常时先刷新一次。')}
              </p>
            </div>
          </div>
          <div className="toolbox-card__ctrls">
            <div className="toolbox-card__btns">
              <button className="btn btn--primary" onClick={runFlushDns} disabled={flushBusy}>
                {flushBusy ? t('刷新中…') : t('刷新 DNS 缓存')}
              </button>
            </div>
          </div>
          <p className="toolbox-card__hint">
            {t('怎么看：点击后提示成功即完成。若刷新后仍解析异常，用上方「DNS 查询」对比不同 DNS 服务器的结果。')}
          </p>
        </section>
      </div>
    </div>
  )
}
