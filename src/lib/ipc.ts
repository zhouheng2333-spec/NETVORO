import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { t, tb } from './i18n'

export interface Ipv4Entry {
  address: string
  prefix_len: number
  is_apipa: boolean
}

export interface WifiLink {
  ssid: string
  bssid: string
  /// 信号质量 0-100
  signal: number
  /// 接收信号强度（dBm）
  rssi_dbm: number
  rx_bps: number
  tx_bps: number
  phy: string
  profile: string
}

export interface AdapterInfo {
  id: string
  name: string
  description: string
  kind: 'ethernet' | 'wifi' | 'other' | 'tunnel' | string
  if_index: number
  up: boolean
  dhcp: boolean
  ipv4: Ipv4Entry[]
  gateways: string[]
  dns: string[]
  dns_static: boolean
  link_speed_bps: number
  mac: string
  wifi: WifiLink | null
}

export interface LinkEvent {
  /// link-up / link-down / adapter-added / adapter-removed / ip-change / gateway-change / wifi-change
  kind: string
  adapter_id: string
  adapter_name: string
  text: string
}

export interface LinkStatus {
  seq: number
  ts_ms: number
  /// online / offline / no-adapter
  state: 'online' | 'offline' | 'no-adapter' | string
  active_id: string | null
  adapters: AdapterInfo[]
  events: LinkEvent[]
}

export interface DnsCandidate {
  id: string
  name: string
  ip: string
  group: string
}

export interface DnsScore {
  id: string
  name: string
  ip: string
  group: string
  min_ms: number
  avg_ms: number
  jitter_ms: number
  loss: number
  score: number
  success: number
  total: number
  sample_answer: string | null
  recommended: boolean
}

export interface BenchProgress {
  phase: 'running' | 'done' | 'cancelled'
  round: number
  total_rounds: number
  completed: number
  total: number
  elapsed_ms: number
  results: DnsScore[]
}

export interface BenchReport {
  results: DnsScore[]
  recommended_id: string | null
  duration_ms: number
  total_queries: number
  failed_queries: number
  cancelled: boolean
}

export interface DnsSnapshot {
  adapters: AdapterInfo[]
  active_id: string | null
  is_admin: boolean
  candidates: DnsCandidate[]
  version: string
}

export interface ApplyResult {
  adapter_name: string
  applied: string[]
  verified: boolean
  actual: string[]
}

export interface DiagnoseStep {
  key: string
  label: string
  /// ok / warn / fail / skip
  state: 'ok' | 'warn' | 'fail' | 'skip' | string
  detail: string
  elapsed_ms: number
}

export interface FixAction {
  /// renew_ip / flush_dns / open_dns / rerun
  id: string
  label: string
}

export interface RootCause {
  code: string
  title: string
  detail: string
  suggestion: string
  /// ok / warn / error
  severity: 'ok' | 'warn' | 'error' | string
  fixes: FixAction[]
}

export interface DiagnoseProgress {
  /// running / done / cancelled
  phase: string
  steps: DiagnoseStep[]
  completed: number
  total: number
}

export interface DiagnoseReport {
  steps: DiagnoseStep[]
  root_cause: RootCause
  evidence: string[]
  adapter_id: string | null
  adapter_name: string | null
  duration_ms: number
  cancelled: boolean
  ts_ms: number
}

export interface RenewResult {
  ipv4: string[]
}

export interface LanHost {
  ip: string
  mac: string | null
  vendor: string | null
  hostname: string | null
  rtt_ms: number | null
  is_gateway: boolean
  is_self: boolean
}

export interface LanProgress {
  phase: string
  scanned: number
  total: number
  alive: number
  hosts: LanHost[]
}

export interface LanReport {
  subnet: string
  prefix: number
  local_ip: string
  gateway: string | null
  hosts: LanHost[]
  alive_count: number
  scanned: number
  total: number
  truncated: boolean
  cancelled: boolean
  duration_ms: number
  ts_ms: number
}

export interface NatTest {
  key: string
  label: string
  /// ok / warn / fail / skip
  state: 'ok' | 'warn' | 'fail' | 'skip' | string
  detail: string
}

export interface NatProgress {
  phase: string
  tests: NatTest[]
  completed: number
  total: number
}

export interface NatReport {
  /// OPEN / FULL_CONE / RESTRICTED / PORT_RESTRICTED / SYMMETRIC / BLOCKED / UNKNOWN
  nat_type: string
  type_label: string
  /// ok / warn / error
  severity: 'ok' | 'warn' | 'error' | string
  detail: string
  suggestion: string
  evidence: string[]
  tests: NatTest[]
  public_ip: string | null
  public_port: number | null
  local_ip: string | null
  local_port: number | null
  cgnat: boolean
  /// 本机出口是否为 RFC1918 私有地址（与 CGNAT 分开标注）
  local_private: boolean | null
  /// RFC 5780 §4.3 映射行为：endpoint_independent / address_dependent / address_and_port_dependent / unknown
  mapping_behavior: string
  /// RFC 5780 §4.4 过滤行为（CHANGE-REQUEST）：endpoint_independent / address_dependent / address_and_port_dependent / unknown
  filtering_behavior: string
  /// 结论可信度：high / medium / low
  confidence: 'high' | 'medium' | 'low' | string
  /// 是否完成 RFC 5780 备用地址（OTHER-ADDRESS）交叉验证
  rfc5780: boolean
  /// 成功返回映射的 STUN 服务器数量；少于 2 台时无法交叉验证映射行为
  server_count: number | null
  /// 多服务器返回的公网 IP:端口是否完全一致
  mapping_consistent: boolean
  /// 是否真的完成了第二台服务器的映射交叉验证（false 时 mapping_consistent 无参考意义）
  consistency_checked: boolean
  port_preserved: boolean
  duration_ms: number
  ts_ms: number
}

export interface NodeCandidate {
  id: string
  name: string
  operator: string
  region: string
  rtt_ms: number | null
  chosen: boolean
}

export interface SpeedProgress {
  phase: string
  message: string
  down_mbps: number
  up_mbps: number
  samples: number[]
  elapsed_ms: number
}

export interface SpeedReport {
  ip: string
  isp: string
  region: string
  city: string
  ip_source: string
  node_id: string
  node_name: string
  node_operator: string
  node_region: string
  candidates: NodeCandidate[]
  latency_ms: number | null
  jitter_ms: number | null
  down_mbps: number | null
  up_mbps: number | null
  down_bytes: number
  up_bytes: number
  duration_ms: number
  degraded: string[]
  cancelled: boolean
  ts_ms: number
}

export type LinkTestDirection = 'upload' | 'download' | 'bidirectional'

export interface LinkTestServerStatus {
  running: boolean
  port: number
  addresses: string[]
  active_tests: number
  /** 简单模式下对端需要输入的连接码；未运行时为 null */
  code: number | null
}

export interface LinkTestDiscoverResult {
  host: string
  port: number
  rtt_ms: number | null
}

export interface WifiSignal {
  ssid: string
  bssid: string
  rssi_dbm: number
  signal: number
  phy: string
}

export interface LinkTestProgress {
  phase: string
  direction: string
  elapsed_ms: number
  bytes: number
  mbps: number
  message: string
}

export interface LinkTestReport {
  host: string
  port: number
  protocol: string
  direction: string
  duration_ms: number
  upload_mbps: number | null
  download_mbps: number | null
  upload_bytes: number
  download_bytes: number
  rtt_ms: number | null
  jitter_ms: number | null
  cancelled: boolean
}

export interface SettingsPayload {
  refreshMs: number
  speedDownMs: number
  speedUpMs: number
  dnsCandidates: string[]
}

export interface AppError {
  code: string
  message: string
  detail?: string | null
}

export function toAppError(e: unknown): AppError {
  if (typeof e === 'string') return { code: 'UNKNOWN', message: tb(e) }
  if (e && typeof e === 'object' && 'message' in e) {
    const obj = e as Record<string, unknown>
    return {
      code: String(obj.code ?? 'UNKNOWN'),
      message: tb(String(obj.message ?? t('未知错误'))),
      detail: obj.detail == null ? null : tb(String(obj.detail)),
    }
  }
  return { code: 'UNKNOWN', message: t('未知错误') }
}

// --- [F] 工具箱（断网排障进阶工具） ---
export interface ToolboxArpEntry {
  ip: string
  mac: string
  kind: string
}
export interface ToolboxArpConflict {
  ip: string
  macs: string[]
}
export interface ToolboxArpReport {
  entries: ToolboxArpEntry[]
  conflicts: ToolboxArpConflict[]
}
export interface ToolboxRouteEntry {
  destination: string
  mask: string
  gateway: string
  interface: string
  metric: string
  is_default: boolean
}
export interface ToolboxRouteReport {
  entries: ToolboxRouteEntry[]
  has_default: boolean
}
export interface ToolboxNetstatEntry {
  proto: string
  local: string
  foreign: string
  state: string
  pid: number
  process: string
}
export interface ToolboxNetstatReport {
  entries: ToolboxNetstatEntry[]
  syn_sent: number
  syn_sent_warn: boolean
}
export interface ToolboxTraceHop {
  hop: number
  rtts: Array<number | null>
  ip: string | null
  timed_out: boolean
}
export interface ToolboxTraceReport {
  target: string
  hops: ToolboxTraceHop[]
  fault_hop: number | null
  cancelled: boolean
}
export interface ToolboxPingProgress {
  phase: string
  seq: number
  sent: number
  received: number
  loss: number
  last_rtt_ms: number | null
  min_ms: number | null
  max_ms: number | null
  avg_ms: number | null
  jitter_ms: number | null
  target_ip: string
}
export interface ToolboxPingSample {
  seq: number
  rtt_ms: number | null
  ok: boolean
}
export interface ToolboxPingReport {
  target: string
  target_ip: string
  sent: number
  received: number
  loss: number
  min_ms: number | null
  max_ms: number | null
  avg_ms: number | null
  jitter_ms: number | null
  samples: ToolboxPingSample[]
  duration_ms: number
  cancelled: boolean
}
export interface ToolboxPortCheckResult {
  host: string
  port: number
  resolved_ip: string | null
  reachable: boolean
  rtt_ms: number | null
  reason: string
}
export interface ToolboxNslookupResult {
  domain: string
  server: string | null
  addresses: string[]
  rtt_ms: number | null
  ok: boolean
  error: string | null
}

export const api = {
  winMinimize: () => invoke<void>('window_minimize'),
  winToggleMaximize: () => invoke<boolean>('window_toggle_maximize'),
  winIsMaximized: () => invoke<boolean>('window_is_maximized'),
  winClose: () => invoke<void>('window_close'),
  linkStatus: () => invoke<LinkStatus>('link_snapshot'),
  onLinkStatus: (cb: (s: LinkStatus) => void) =>
    listen<LinkStatus>('link://status', (event) => cb(event.payload)),
  snapshot: () => invoke<DnsSnapshot>('dns_snapshot'),
  diagnose: (adapterId?: string | null) =>
    invoke<DiagnoseReport>('net_diagnose', { adapterId: adapterId ?? null }),
  cancelDiagnose: () => invoke<void>('net_diagnose_cancel'),
  renewIp: () => invoke<RenewResult>('net_renew_ip'),
  flushDns: () => invoke<void>('dns_flush'),
  onDiagnoseProgress: (cb: (p: DiagnoseProgress) => void) =>
    listen<DiagnoseProgress>('diagnose://progress', (event) => cb(event.payload)),
  lanScan: (adapterId?: string | null) =>
    invoke<LanReport>('lan_scan', { adapterId: adapterId ?? null }),
  cancelLan: () => invoke<void>('lan_cancel'),
  onLanProgress: (cb: (p: LanProgress) => void) =>
    listen<LanProgress>('lanscan://progress', (event) => cb(event.payload)),
  natDetect: (adapterId?: string | null) =>
    invoke<NatReport>('nat_detect', { adapterId: adapterId ?? null }),
  cancelNat: () => invoke<void>('nat_cancel'),
  onNatProgress: (cb: (p: NatProgress) => void) =>
    listen<NatProgress>('nat://progress', (event) => cb(event.payload)),
  /** 将设置同步到后端（采样频率、测速时长、DNS 候选） */
  applySettings: (payload: SettingsPayload) =>
    invoke<void>('settings_apply', { ...payload }),
  speedRun: (opts?: { downMs?: number; upMs?: number }) =>
    invoke<SpeedReport>('speed_run', { downMs: opts?.downMs ?? null, upMs: opts?.upMs ?? null }),
  cancelSpeed: () => invoke<void>('speed_cancel'),
  onSpeedProgress: (cb: (p: SpeedProgress) => void) =>
    listen<SpeedProgress>('speed://progress', (event) => cb(event.payload)),
  serverStart: (port?: number) =>
    invoke<LinkTestServerStatus>('linktest_server_start', { port: port ?? null }),
  serverStop: () => invoke<LinkTestServerStatus>('linktest_server_stop'),
  serverStatus: () => invoke<LinkTestServerStatus>('linktest_server_status'),
  linktestDiscover: (key: number) =>
    invoke<LinkTestDiscoverResult>('linktest_discover', { key }),
  /** Wi-Fi 热力图：读取当前已连接 Wi-Fi 的实时信号 */
  wifiSignal: () => invoke<WifiSignal>('wifi_signal'),
  heatmapSave: (data: string) => invoke<void>('heatmap_project_save', { data }),
  heatmapLoad: () => invoke<string | null>('heatmap_project_load'),
  heatmapExport: (data: string, name: string) =>
    invoke<string>('heatmap_export', { data, name }),
  linktestRun: (
    host: string,
    port?: number,
    durationMs?: number,
    direction?: LinkTestDirection,
  ) =>
    invoke<LinkTestReport>('linktest_run', {
      host,
      port: port ?? null,
      durationMs: durationMs ?? null,
      direction: direction ?? null,
    }),
  linktestCancel: () => invoke<void>('linktest_cancel'),
  onLinktestProgress: (cb: (p: LinkTestProgress) => void) =>
    listen<LinkTestProgress>('linktest://progress', (event) => cb(event.payload)),
  benchmark: (rounds = 5, candidates?: string[]) =>
    invoke<BenchReport>('dns_benchmark', { rounds, candidates: candidates ?? null }),
  cancel: () => invoke<void>('dns_cancel'),
  applyDns: (adapterId: string, servers: string[]) =>
    invoke<ApplyResult>('dns_apply', { adapterId, servers }),
  restoreDns: (adapterId: string) => invoke<ApplyResult>('dns_restore', { adapterId }),
  relaunchElevated: () => invoke<void>('app_relaunch_elevated'),
  onDnsProgress: (cb: (p: BenchProgress) => void) =>
    listen<BenchProgress>('dns://progress', (event) => cb(event.payload)),

  /** 网络连通性测试 */
  connectivityRun: () => invoke<ConnReport>('connectivity_run'),
  connectivityCancel: () => invoke<void>('connectivity_cancel'),
  onConnectivityProgress: (cb: (p: ConnProgress) => void) =>
    listen<ConnProgress>('connectivity://progress', (event) => cb(event.payload)),

  /** 工具箱：持续长 Ping（durationS 范围 10-600，后端会再 clamp） */
  toolboxLongPing: (target: string, durationS: number) =>
    invoke<ToolboxPingReport>('toolbox_long_ping', { target, durationS }),
  toolboxCancel: () => invoke<void>('toolbox_cancel'),
  onToolboxPingProgress: (cb: (p: ToolboxPingProgress) => void) =>
    listen<ToolboxPingProgress>('toolbox://ping', (event) => cb(event.payload)),
  toolboxTracert: (target: string, maxHops?: number, timeoutMs?: number) =>
    invoke<ToolboxTraceReport>('toolbox_tracert', {
      target,
      maxHops: maxHops ?? null,
      timeoutMs: timeoutMs ?? null,
    }),
  toolboxPortCheck: (host: string, port: number) =>
    invoke<ToolboxPortCheckResult>('toolbox_port_check', { host, port }),
  toolboxNslookup: (domain: string, server?: string) =>
    invoke<ToolboxNslookupResult>('toolbox_nslookup', {
      domain,
      server: server ?? null,
    }),
  toolboxArpList: () => invoke<ToolboxArpReport>('toolbox_arp_list'),
  toolboxArpFlush: () => invoke<void>('toolbox_arp_flush'),
  toolboxRouteList: () => invoke<ToolboxRouteReport>('toolbox_route_list'),
  toolboxNetstatList: (port?: number | null, stateFilter?: string) =>
    invoke<ToolboxNetstatReport>('toolbox_netstat_list', {
      port: port ?? null,
      stateFilter: stateFilter ?? null,
    }),
  toolboxKillProcess: (pid: number) => invoke<void>('toolbox_kill_process', { pid }),
  toolboxFlushDns: () => invoke<void>('toolbox_flush_dns'),
}

export interface ConnResult {
  id: string
  name: string
  group: string
  host: string
  reachable: boolean
  median_ms: number | null
  min_ms: number | null
  max_ms: number | null
  loss: number
  samples: number[]
  status: number | null
  error: string | null
}

export interface ConnProgress {
  phase: string
  completed: number
  total: number
  elapsed_ms: number
  results: ConnResult[]
}

export interface ConnReport {
  groups: string[]
  results: ConnResult[]
  total: number
  reachable: number
  avg_ms: number | null
  rating: string
  duration_ms: number
  cancelled: boolean
  ts_ms: number
}

/// 同一厂商的主备 DNS 配对，应用主 DNS 时自动带上备节点
export const DNS_PAIRS: Record<string, string> = {
  '223.5.5.5': '223.6.6.6',
  '223.6.6.6': '223.5.5.5',
  '119.29.29.29': '182.254.116.116',
  '182.254.116.116': '119.29.29.29',
  '114.114.114.114': '114.114.115.115',
  '114.114.115.115': '114.114.114.114',
  '1.2.4.8': '210.2.4.8',
  '210.2.4.8': '1.2.4.8',
  '180.184.1.1': '180.184.2.2',
  '180.184.2.2': '180.184.1.1',
}

// ===== IPC 扩展区（并行开发，各自只在自己的区块内追加，不要改动别人的区块） =====
// --- [B] 提权交互 ---
/**
 * 实时查询当前进程是否具备管理员权限。
 * 依赖后端命令 `app_is_admin`（需在 lib.rs 的 invoke_handler 中注册）；
 * 若尚未注册，调用会 reject，调用方应回落到 DnsSnapshot.is_admin。
 */
export function queryIsAdmin(): Promise<boolean> {
  return invoke<boolean>('app_is_admin')
}

// --- [C] 局域网扫描 ---
/**
 * 单次扫描的地址上限，与 Rust 端 `lanscan::MAX_SCAN_HOSTS` 保持一致：
 * 理论可用地址数不超过该值时全扫（/22 及更小网段），超过时只扫本机附近的窗口。
 */
export const LAN_MAX_SCAN_HOSTS = 1024

// 通过 interface 合并补齐 [C] 新增字段（旧后端不返回时按可选处理，前端自行兜底）
export interface LanProgress {
  /** 本次计划扫描的地址数 = min(total, LAN_MAX_SCAN_HOSTS) */
  planned?: number
}

export interface LanReport {
  /** 本次计划扫描的地址数 = min(total, LAN_MAX_SCAN_HOSTS) */
  planned?: number
  /** 实际扫描区间的首尾地址，仅用于说明裁剪范围 */
  scan_start?: string
  scan_end?: string
  /** 结合 Wi-Fi 接入与存活情况推测 AP 隔离 */
  ap_isolation_suspected?: boolean
  ap_isolation_reason?: string | null
}

/** 大网段裁剪说明；未裁剪时返回 null */
export function lanTruncationHint(report: LanReport): string | null {
  if (!report.truncated) return null
  const planned = report.planned ?? Math.min(report.total, LAN_MAX_SCAN_HOSTS)
  const range =
    report.scan_start && report.scan_end ? `（${report.scan_start} – ${report.scan_end}）` : ''
  return t('网段较大（{0}，理论 {1} 个地址），为避免长时间扫描，仅扫描本机附近的 {2} 个地址{3}。', report.subnet, report.total, planned, range)
}

/** AP 隔离提示的原因文案；未怀疑时返回 null */
export function lanApIsolationHint(report: LanReport): string | null {
  if (!report.ap_isolation_suspected) return null
  return report.ap_isolation_reason
    ? tb(report.ap_isolation_reason)
    : t('除本机与网关外未发现其他同网段设备，且当前为 Wi-Fi 接入。')
}

/** 进度分母：大网段被裁剪时 total 远大于实际扫描量，优先用 planned */
export function lanScanTarget(src: { total: number; planned?: number }): number {
  return src.planned ?? src.total
}
// --- [D] NAT 检测 ---
// NatReport 已按后端新契约整体定义（见文件上部），此处不再做 interface 合并。
// --- [E] 测速 ---
/**
 * 带节点锁定的测速调用：`nodeId` 为 speedtest.cn 节点 id（来自 SpeedReport.candidates）。
 * 传 null 或不传时后端自动按延迟优选；指定节点不可用时后端会回落到自动最优，
 * 并在 SpeedReport.degraded 中写明「指定节点不可用，已回落到 X」。
 */
export function speedRunWithNode(opts?: {
  downMs?: number
  upMs?: number
  nodeId?: string | null
}): Promise<SpeedReport> {
  return invoke<SpeedReport>('speed_run', {
    downMs: opts?.downMs ?? null,
    upMs: opts?.upMs ?? null,
    nodeId: opts?.nodeId ?? null,
  })
}
