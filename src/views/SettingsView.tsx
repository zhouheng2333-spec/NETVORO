import { useCallback, useEffect, useState } from 'react'
import { api, toAppError, type AppError } from '../lib/ipc'
import { DNS_CATALOG, loadSettings, saveSettings, type AppSettings } from '../lib/settings'
import { isDesktop } from '../lib/platform'

const REFRESH_OPTIONS = [500, 1000, 2000, 3000]
const ROUND_OPTIONS = [3, 5, 7, 9]
const GROUPS: Array<'国内' | '海外'> = ['国内', '海外']
const DOMESTIC_IPS = DNS_CATALOG.filter((d) => d.group === '国内').map((d) => d.ip)
const ALL_IPS = DNS_CATALOG.map((d) => d.ip)

const ICON_PULSE = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <path
      d="M3 12.5h3.6l2-5 3 10 2.4-6 1.6 3H21"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
    />
  </svg>
)

const ICON_GAUGE = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <path d="M4 17a8 8 0 1 1 16 0" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" />
    <path d="M12 17 16.5 9.5" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
    <circle cx="12" cy="17" r="1.4" fill="currentColor" />
  </svg>
)

const ICON_SERVER = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <rect x="3" y="4" width="18" height="7" rx="2" stroke="currentColor" strokeWidth="1.7" />
    <rect x="3" y="13" width="18" height="7" rx="2" stroke="currentColor" strokeWidth="1.7" />
    <path d="M7 7.5h.01M7 16.5h.01" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" />
  </svg>
)

function fmtSeconds(ms: number): string {
  return `${(ms / 1000).toFixed(1)} s`
}

function fmtRefresh(ms: number): string {
  return ms >= 1000 ? `${ms / 1000}s` : `${ms}ms`
}

export default function SettingsView() {
  const [draft, setDraft] = useState<AppSettings>(() => loadSettings())
  const [saving, setSaving] = useState(false)
  const [saved, setSaved] = useState(false)
  const [error, setError] = useState<AppError | null>(null)

  useEffect(() => {
    if (!saved) return
    const timer = window.setTimeout(() => setSaved(false), 6000)
    return () => window.clearTimeout(timer)
  }, [saved])

  const patch = useCallback((next: Partial<AppSettings>) => {
    setDraft((prev) => ({ ...prev, ...next }))
    setSaved(false)
  }, [])

  const toggleCandidate = useCallback((ip: string) => {
    setSaved(false)
    setDraft((prev) => {
      if (prev.dnsCandidates.includes(ip)) {
        // 至少保留 1 个候选
        if (prev.dnsCandidates.length <= 1) return prev
        return { ...prev, dnsCandidates: prev.dnsCandidates.filter((v) => v !== ip) }
      }
      return { ...prev, dnsCandidates: [...prev.dnsCandidates, ip] }
    })
  }, [])

  const pickCandidates = useCallback((ips: string[]) => {
    setSaved(false)
    setDraft((prev) => ({ ...prev, dnsCandidates: ips.length > 0 ? ips : ['223.5.5.5'] }))
  }, [])

  const save = useCallback(async () => {
    setSaving(true)
    setError(null)
    setSaved(false)
    try {
      const next = saveSettings(draft)
      await api.applySettings({
        refreshMs: next.refreshMs,
        speedDownMs: next.speedDownMs,
        speedUpMs: next.speedUpMs,
        dnsCandidates: next.dnsCandidates,
      })
      setDraft(next)
      setSaved(true)
    } catch (e) {
      setError(toAppError(e))
    } finally {
      setSaving(false)
    }
  }, [draft])

  const totalSeconds = ((draft.speedDownMs + draft.speedUpMs) / 1000 + 1.5).toFixed(1)
  const selectedCount = draft.dnsCandidates.length

  return (
    <div className="settings-view">
      <section className="panel">
        <div className="panel__head">
          <div className="panel__title">
            {ICON_PULSE}
            采样与刷新
          </div>
          <span className="settings-head-hint">当前 {fmtRefresh(draft.refreshMs)}</span>
        </div>
        <div className="panel__body">
          <div className="settings-row">
            <div className="settings-row__text">
              <div className="settings-label">刷新频率</div>
              <div className="settings-desc">链路、IP 与网关状态的采样间隔，越短越实时，开销也越高</div>
            </div>
            <div className="settings-seg" role="group" aria-label="刷新频率">
              {REFRESH_OPTIONS.map((ms) => (
                <button
                  key={ms}
                  type="button"
                  className={`settings-seg__btn${draft.refreshMs === ms ? ' settings-seg__btn--on' : ''}`}
                  aria-pressed={draft.refreshMs === ms}
                  onClick={() => patch({ refreshMs: ms })}
                >
                  {fmtRefresh(ms)}
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>

      <section className="panel">
        <div className="panel__head">
          <div className="panel__title">
            {ICON_GAUGE}
            测速参数
          </div>
          <span className="settings-head-hint">预计总耗时 {totalSeconds} s</span>
        </div>
        <div className="panel__body">
          <div className="settings-row">
            <div className="settings-row__text">
              <div className="settings-label">下载时长</div>
              <div className="settings-desc">下行吞吐采样窗口，更长更稳定</div>
            </div>
            <div className="settings-slider">
              <input
                className="settings-range"
                type="range"
                min={4000}
                max={8000}
                step={500}
                value={draft.speedDownMs}
                aria-label="下载时长"
                onChange={(e) => patch({ speedDownMs: Number(e.target.value) })}
              />
              <span className="settings-range__value">{fmtSeconds(draft.speedDownMs)}</span>
            </div>
          </div>

          <div className="settings-row">
            <div className="settings-row__text">
              <div className="settings-label">上传时长</div>
              <div className="settings-desc">上行吞吐采样窗口，按带宽情况调整</div>
            </div>
            <div className="settings-slider">
              <input
                className="settings-range"
                type="range"
                min={3000}
                max={6000}
                step={500}
                value={draft.speedUpMs}
                aria-label="上传时长"
                onChange={(e) => patch({ speedUpMs: Number(e.target.value) })}
              />
              <span className="settings-range__value">{fmtSeconds(draft.speedUpMs)}</span>
            </div>
          </div>

          <div className="settings-total">
            下载 {fmtSeconds(draft.speedDownMs)} + 上传 {fmtSeconds(draft.speedUpMs)} + 约 1.5 s 节点优选
            {' = '}
            <span className="settings-total__value">{totalSeconds} s</span>
          </div>
        </div>
      </section>

      {isDesktop && (
      <section className="panel">
        <div className="panel__head">
          <div className="panel__title">
            {ICON_SERVER}
            DNS 候选
          </div>
          <div className="settings-presets">
            <span className="settings-head-hint">已选 {selectedCount} / {DNS_CATALOG.length}</span>
            <button type="button" className="btn btn--sm btn--ghost" onClick={() => pickCandidates(DOMESTIC_IPS)}>
              仅国内
            </button>
            <button type="button" className="btn btn--sm btn--ghost" onClick={() => pickCandidates(ALL_IPS)}>
              全选
            </button>
            <button
              type="button"
              className="btn btn--sm btn--ghost"
              onClick={() => pickCandidates(['223.5.5.5'])}
              disabled={selectedCount <= 1}
              title={selectedCount <= 1 ? '至少保留 1 个候选' : '仅保留首个候选'}
            >
              清空
            </button>
          </div>
        </div>
        <div className="panel__body">
          {GROUPS.map((group) => (
            <div className="settings-dns-group" key={group}>
              <div className="settings-dns-group__head">
                {group}
                <span className="settings-dns-group__line" />
              </div>
              <div className="settings-dns-grid">
                {DNS_CATALOG.filter((d) => d.group === group).map((entry) => {
                  const on = draft.dnsCandidates.includes(entry.ip)
                  return (
                    <label
                      key={entry.ip}
                      className={`settings-dns${on ? ' settings-dns--on' : ''}`}
                      title={`${entry.name} · ${entry.ip}`}
                    >
                      <input type="checkbox" checked={on} onChange={() => toggleCandidate(entry.ip)} />
                      <span className="settings-dns__text">
                        <span className="settings-dns__ip">{entry.ip}</span>
                        <span className="settings-dns__name">{entry.name}</span>
                      </span>
                    </label>
                  )
                })}
              </div>
            </div>
          ))}

          <div className="settings-row settings-row--tight">
            <div className="settings-row__text">
              <div className="settings-label">测试轮数</div>
              <div className="settings-desc">DNS 基准测试的采样轮数，轮数越多结果越稳</div>
            </div>
            <div className="settings-seg" role="group" aria-label="DNS 测试轮数">
              {ROUND_OPTIONS.map((rounds) => (
                <button
                  key={rounds}
                  type="button"
                  className={`settings-seg__btn${draft.dnsRounds === rounds ? ' settings-seg__btn--on' : ''}`}
                  aria-pressed={draft.dnsRounds === rounds}
                  onClick={() => patch({ dnsRounds: rounds })}
                >
                  {rounds} 轮
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>
      )}

      {error && <div className="link-hint link-hint--bad">保存失败：{error.message}</div>}

      <div className="settings-actions">
        <button type="button" className="btn btn--primary" onClick={() => void save()} disabled={saving}>
          {saving ? '正在应用…' : '保存设置'}
        </button>
        {saved && <span className="settings-saved">已保存并应用</span>}
        <span className="settings-footnote">
          {isDesktop ? '设置保存在本机，并即时同步到采样、测速与 DNS 模块。' : '设置保存在本机，并即时同步到采样与测速模块。'}
        </span>
      </div>
    </div>
  )
}
