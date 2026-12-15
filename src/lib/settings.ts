import type { LanguagePref } from './i18n'
import type { Theme } from './theme'

export interface AppSettings {
  /** 界面语言：auto 跟随系统 */
  language: LanguagePref
  /** 主题：dark 深色 / light 钢琴白 */
  theme: Theme
  /** 链路采样频率（毫秒） */
  refreshMs: number
  /** DNS 基准测试轮数 */
  dnsRounds: number
  /** 参与测速的 DNS 解析器 IP 列表 */
  dnsCandidates: string[]
  /** 下载测速时长（毫秒） */
  speedDownMs: number
  /** 上传测速时长（毫秒） */
  speedUpMs: number
}

export interface DnsCatalogEntry {
  ip: string
  name: string
  group: '国内' | '海外'
}

export const DNS_CATALOG: DnsCatalogEntry[] = [
  { ip: '223.5.5.5', name: '阿里 DNS', group: '国内' },
  { ip: '223.6.6.6', name: '阿里 DNS', group: '国内' },
  { ip: '119.29.29.29', name: '腾讯 DNSPod', group: '国内' },
  { ip: '182.254.116.116', name: '腾讯 DNSPod', group: '国内' },
  { ip: '114.114.114.114', name: '114 DNS', group: '国内' },
  { ip: '114.114.115.115', name: '114 DNS', group: '国内' },
  { ip: '180.76.76.76', name: '百度 DNS', group: '国内' },
  { ip: '1.2.4.8', name: 'CNNIC', group: '国内' },
  { ip: '210.2.4.8', name: 'CNNIC', group: '国内' },
  { ip: '180.184.1.1', name: '字节 DNS', group: '国内' },
  { ip: '1.1.1.1', name: 'Cloudflare', group: '海外' },
  { ip: '8.8.8.8', name: 'Google', group: '海外' },
]

export const DEFAULT_SETTINGS: AppSettings = {
  language: 'auto',
  theme: 'dark',
  refreshMs: 1000,
  dnsRounds: 5,
  dnsCandidates: DNS_CATALOG.filter((d) => d.group === '国内').map((d) => d.ip),
  speedDownMs: 5000,
  speedUpMs: 3000,
}

const STORAGE_KEY = 'netvoro.settings.v1'

export function clampSettings(input: Partial<AppSettings>): AppSettings {
  const merged = { ...DEFAULT_SETTINGS, ...input }
  return {
    language: merged.language === 'zh' || merged.language === 'en' ? merged.language : 'auto',
    theme: merged.theme === 'light' ? 'light' : 'dark',
    refreshMs: Math.min(5000, Math.max(500, Math.round(merged.refreshMs / 500) * 500)),
    dnsRounds: Math.min(9, Math.max(3, merged.dnsRounds | 0)),
    dnsCandidates:
      Array.isArray(merged.dnsCandidates) && merged.dnsCandidates.length > 0
        ? merged.dnsCandidates.filter((ip) => DNS_CATALOG.some((d) => d.ip === ip))
        : DEFAULT_SETTINGS.dnsCandidates,
    speedDownMs: Math.min(8000, Math.max(4000, merged.speedDownMs | 0)),
    speedUpMs: Math.min(6000, Math.max(3000, merged.speedUpMs | 0)),
  }
}

export function loadSettings(): AppSettings {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return { ...DEFAULT_SETTINGS }
    return clampSettings(JSON.parse(raw) as Partial<AppSettings>)
  } catch {
    return { ...DEFAULT_SETTINGS }
  }
}

export function saveSettings(next: AppSettings): AppSettings {
  const value = clampSettings(next)
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(value))
  } catch {
    /* 存储不可用时仅本次会话生效 */
  }
  window.dispatchEvent(new CustomEvent<AppSettings>('netvoro:settings', { detail: value }))
  return value
}
