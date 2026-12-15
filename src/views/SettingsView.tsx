import { useCallback, useEffect, useState } from 'react'
import { api, toAppError, type AppError } from '../lib/ipc'
import { DNS_CATALOG, loadSettings, saveSettings, type AppSettings } from '../lib/settings'
import type { LanguagePref } from '../lib/i18n'
import { isDesktop } from '../lib/platform'
import { applyLanguage, t, tb, useLanguage } from '../lib/i18n'
import { applyTheme, type Theme } from '../lib/theme'

const REFRESH_OPTIONS = [500, 1000, 2000, 3000]
const ROUND_OPTIONS = [3, 5, 7, 9]
const GROUPS: Array<'国内' | '海外'> = ['国内', '海外']
const DOMESTIC_IPS = DNS_CATALOG.filter((d) => d.group === '国内').map((d) => d.ip)
const ALL_IPS = DNS_CATALOG.map((d) => d.ip)
const LANG_OPTIONS: Array<{ value: LanguagePref; label: string }> = [
  { value: 'auto', label: '跟随系统' },
  { value: 'zh', label: '简体中文' },
  { value: 'en', label: 'English' },
]
const THEME_OPTIONS: Array<{ value: Theme; label: string }> = [
  { value: 'dark', label: '深色' },
  { value: 'light', label: '钢琴白' },
]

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

const ICON_PALETTE = (
  <svg width="13" height="13" viewBox="0 0 24 24" fill="none">
    <path
      d="M12 3a9 9 0 1 0 0 18c1.3 0 2.2-.9 2.2-2 0-.6-.3-1-.6-1.4-.3-.4-.5-.8-.5-1.3 0-1 .8-1.8 1.8-1.8H17a4 4 0 0 0 4-4c0-4.3-4-7.5-9-7.5z"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinejoin="round"
    />
    <circle cx="7.6" cy="11.2" r="1.2" fill="currentColor" />
    <circle cx="11" cy="7.4" r="1.2" fill="currentColor" />
    <circle cx="15.4" cy="8.4" r="1.2" fill="currentColor" />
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
  useLanguage()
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

  const applyImmediate = useCallback(
    (next: Partial<AppSettings>) => {
      const merged = saveSettings({ ...draft, ...next })
      if (next.theme) applyTheme(merged.theme)
      if (next.language) applyLanguage(merged.language)
      setDraft(merged)
      setSaved(false)
    },
    [draft],
  )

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
      <section className="panel settings-appearance">
        <div className="panel__head">
          <div className="panel__title">
            {ICON_PALETTE}
            {t('外观与语言')}
          </div>
          <span className="settings-head-hint">{t('即时生效并自动保存')}</span>
        </div>
        <div className="panel__body">
          <div className="settings-row">
            <div className="settings-row__text">
              <div className="settings-label">{t('界面语言')}</div>
              <div className="settings-desc">{t('默认跟随系统语言，也可手动指定')}</div>
            </div>
            <div className="settings-seg" role="group" aria-label={t('界面语言')}>
              {LANG_OPTIONS.map((option) => (
                <button
                  key={option.value}
                  type="button"
                  className={`settings-seg__btn${draft.language === option.value ? ' settings-seg__btn--on' : ''}`}
                  aria-pressed={draft.language === option.value}
                  onClick={() => applyImmediate({ language: option.value })}
                >
                  {t(option.label)}
                </button>
              ))}
            </div>
          </div>
          <div className="settings-row">
            <div className="settings-row__text">
              <div className="settings-label">{t('界面主题')}</div>
              <div className="settings-desc">{t('深色沉稳内敛，钢琴白简洁明亮')}</div>
            </div>
            <div className="settings-seg settings-seg--themes" role="group" aria-label={t('界面主题')}>
              {THEME_OPTIONS.map((option) => (
                <button
                  key={option.value}
                  type="button"
                  className={`settings-seg__btn settings-seg__btn--theme${draft.theme === option.value ? ' settings-seg__btn--on' : ''}`}
                  aria-pressed={draft.theme === option.value}
                  onClick={() => applyImmediate({ theme: option.value })}
                >
                  <span className={`theme-swatch theme-swatch--${option.value}`} aria-hidden="true">
                    <i />
                    <i />
                    <i />
                  </span>
                  {t(option.label)}
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>

      <section className="panel">
        <div className="panel__head">
          <div className="panel__title">
            {ICON_PULSE}
            {t('采样与刷新')}
          </div>
          <span className="settings-head-hint">{t('当前 {0}', fmtRefresh(draft.refreshMs))}</span>
        </div>
        <div className="panel__body">
          <div className="settings-row">
            <div className="settings-row__text">
              <div className="settings-label">{t('刷新频率')}</div>
              <div className="settings-desc">{t('链路、IP 与网关状态的采样间隔，越短越实时，开销也越高')}</div>
            </div>
            <div className="settings-seg" role="group" aria-label={t('刷新频率')}>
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
            {t('测速参数')}
          </div>
          <span className="settings-head-hint">{t('预计总耗时 {0} s', totalSeconds)}</span>
        </div>
        <div className="panel__body">
          <div className="settings-row">
            <div className="settings-row__text">
              <div className="settings-label">{t('下载时长')}</div>
              <div className="settings-desc">{t('下行吞吐采样窗口，更长更稳定')}</div>
            </div>
            <div className="settings-slider">
              <input
                className="settings-range"
                type="range"
                min={4000}
                max={8000}
                step={500}
                value={draft.speedDownMs}
                aria-label={t('下载时长')}
                onChange={(e) => patch({ speedDownMs: Number(e.target.value) })}
              />
              <span className="settings-range__value">{fmtSeconds(draft.speedDownMs)}</span>
            </div>
          </div>

          <div className="settings-row">
            <div className="settings-row__text">
              <div className="settings-label">{t('上传时长')}</div>
              <div className="settings-desc">{t('上行吞吐采样窗口，按带宽情况调整')}</div>
            </div>
            <div className="settings-slider">
              <input
                className="settings-range"
                type="range"
                min={3000}
                max={6000}
                step={500}
                value={draft.speedUpMs}
                aria-label={t('上传时长')}
                onChange={(e) => patch({ speedUpMs: Number(e.target.value) })}
              />
              <span className="settings-range__value">{fmtSeconds(draft.speedUpMs)}</span>
            </div>
          </div>

          <div className="settings-total">
            {t('下载 {0} + 上传 {1} + 约 1.5 s 节点优选', fmtSeconds(draft.speedDownMs), fmtSeconds(draft.speedUpMs))}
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
            {t('DNS 候选')}
          </div>
          <div className="settings-presets">
            <span className="settings-head-hint">{t('已选 {0} / {1}', selectedCount, DNS_CATALOG.length)}</span>
            <button type="button" className="btn btn--sm btn--ghost" onClick={() => pickCandidates(DOMESTIC_IPS)}>
              {t('仅国内')}
            </button>
            <button type="button" className="btn btn--sm btn--ghost" onClick={() => pickCandidates(ALL_IPS)}>
              {t('全选')}
            </button>
            <button
              type="button"
              className="btn btn--sm btn--ghost"
              onClick={() => pickCandidates(['223.5.5.5'])}
              disabled={selectedCount <= 1}
              title={selectedCount <= 1 ? t('至少保留 1 个候选') : t('仅保留首个候选')}
            >
              {t('清空')}
            </button>
          </div>
        </div>
        <div className="panel__body">
          {GROUPS.map((group) => (
            <div className="settings-dns-group" key={group}>
              <div className="settings-dns-group__head">
                {t(group)}
                <span className="settings-dns-group__line" />
              </div>
              <div className="settings-dns-grid">
                {DNS_CATALOG.filter((d) => d.group === group).map((entry) => {
                  const on = draft.dnsCandidates.includes(entry.ip)
                  return (
                    <label
                      key={entry.ip}
                      className={`settings-dns${on ? ' settings-dns--on' : ''}`}
                      title={`${t(entry.name)} · ${entry.ip}`}
                    >
                      <input type="checkbox" checked={on} onChange={() => toggleCandidate(entry.ip)} />
                      <span className="settings-dns__text">
                        <span className="settings-dns__ip">{entry.ip}</span>
                        <span className="settings-dns__name">{t(entry.name)}</span>
                      </span>
                    </label>
                  )
                })}
              </div>
            </div>
          ))}

          <div className="settings-row settings-row--tight">
            <div className="settings-row__text">
              <div className="settings-label">{t('测试轮数')}</div>
              <div className="settings-desc">{t('DNS 基准测试的采样轮数，轮数越多结果越稳')}</div>
            </div>
            <div className="settings-seg" role="group" aria-label={t('DNS 测试轮数')}>
              {ROUND_OPTIONS.map((rounds) => (
                <button
                  key={rounds}
                  type="button"
                  className={`settings-seg__btn${draft.dnsRounds === rounds ? ' settings-seg__btn--on' : ''}`}
                  aria-pressed={draft.dnsRounds === rounds}
                  onClick={() => patch({ dnsRounds: rounds })}
                >
                  {t('{0} 轮', rounds)}
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>
      )}

      {error && <div className="link-hint link-hint--bad">{t('保存失败：{0}', tb(error.message))}</div>}

      <div className="settings-actions">
        <button type="button" className="btn btn--primary" onClick={() => void save()} disabled={saving}>
          {saving ? t('正在应用…') : t('保存设置')}
        </button>
        {saved && <span className="settings-saved">{t('已保存并应用')}</span>}
        <span className="settings-footnote">
          {isDesktop ? t('设置保存在本机，并即时同步到采样、测速与 DNS 模块。') : t('设置保存在本机，并即时同步到采样与测速模块。')}
        </span>
      </div>
    </div>
  )
}
