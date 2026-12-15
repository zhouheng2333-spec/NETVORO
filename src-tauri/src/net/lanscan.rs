use crate::net::adapter;
use crate::net::probe;
use serde::Serialize;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
#[cfg(windows)]
use windows_sys::Win32::NetworkManagement::IpHelper::{GetIpNetTable, MIB_IPNETTABLE};
#[cfg(windows)]
use windows_sys::Win32::Networking::WinSock::{GetNameInfoW, SOCKADDR};

pub const EVENT_LAN: &str = "lanscan://progress";

/// 单次扫描的地址上限：理论可用地址数不超过该值时全扫（/22 及更小网段），
/// 超过时只扫描本机地址所在的 1024 个地址构成的窗口，避免大网段长时间卡死。
pub const MAX_SCAN_HOSTS: u32 = 1024;
const PING_TIMEOUT_MS: u32 = 450;
const PING_CONCURRENCY: usize = 64;
const REVERSE_TIMEOUT_MS: u64 = 700;
const REVERSE_LIMIT: usize = 32;
const NO_ERROR: u32 = 0;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

pub type Emit = Arc<dyn Fn(LanProgress) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct LanHost {
    pub ip: String,
    pub mac: Option<String>,
    pub vendor: Option<String>,
    pub hostname: Option<String>,
    pub rtt_ms: Option<u32>,
    pub is_gateway: bool,
    pub is_self: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LanProgress {
    /// running / resolving / done / cancelled
    pub phase: String,
    /// 实际已扫描（探测）的地址数
    pub scanned: u32,
    /// 理论可用地址数（网段内除去网络号与广播地址）
    pub total: u32,
    /// 本次计划扫描的地址数 = min(total, MAX_SCAN_HOSTS)
    pub planned: u32,
    pub alive: u32,
    pub hosts: Vec<LanHost>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LanReport {
    /// 形如 192.168.31.0/24
    pub subnet: String,
    pub prefix: u8,
    pub local_ip: String,
    pub gateway: Option<String>,
    pub hosts: Vec<LanHost>,
    /// 含本机与网关的存活数
    pub alive_count: usize,
    /// 实际扫描（探测）的地址数
    pub scanned: u32,
    /// 理论可用地址数（网段内除去网络号与广播地址），可能远大于 scanned
    pub total: u32,
    /// 本次计划扫描的地址数 = min(total, MAX_SCAN_HOSTS)
    pub planned: u32,
    /// 实际扫描区间的首尾地址，便于前端说明裁剪范围
    pub scan_start: String,
    pub scan_end: String,
    /// 网段可用地址数超过 MAX_SCAN_HOSTS，只扫描了本机附近的窗口
    pub truncated: bool,
    pub cancelled: bool,
    /// 结合「Wi-Fi 接入 + 除本机/网关外无其他存活设备」推测 AP 隔离
    pub ap_isolation_suspected: bool,
    /// AP 隔离推测的依据文案，未触发时为 None
    pub ap_isolation_reason: Option<String>,
    pub duration_ms: u64,
    pub ts_ms: u64,
}

/// AP 隔离推测结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApIsolationVerdict {
    pub suspected: bool,
    pub reason: Option<String>,
}

/// AP 隔离推测（纯函数，便于单测）。
///
/// 判定依据：家庭/办公路由器开启「AP 隔离」「客户端隔离」或切到访客网络后，
/// 同一网段内的客户端之间无法互 ping，但网关通常仍可达、本机地址照常下发。
/// 因此把「Wi-Fi 接入 + 扫描确实跑过 + 除本机与网关外看不到任何存活设备」
/// 作为怀疑条件；只要能看到任意一台非网关设备，就说明二层互通正常，不再提示。
/// 有线接入不提示：交换机/企业 VLAN 场景下该现象无法归因到 AP 隔离。
pub fn judge_ap_isolation(
    is_wifi: bool,
    alive_count: usize,
    gateway_alive: bool,
    scanned: u32,
    cancelled: bool,
) -> ApIsolationVerdict {
    let not_suspected = ApIsolationVerdict {
        suspected: false,
        reason: None,
    };
    if !is_wifi {
        return not_suspected;
    }
    if cancelled {
        return not_suspected;
    }
    if scanned == 0 {
        return not_suspected;
    }
    if alive_count == 0 {
        // 报告里本机必然在列，存活数为 0 属于异常样本，不做推测
        return not_suspected;
    }
    // 除本机与网关之外可见的设备数
    let peers = alive_count.saturating_sub(1 + usize::from(gateway_alive));
    if peers > 0 {
        return not_suspected;
    }
    let reason = if gateway_alive {
        "当前为 Wi-Fi 接入，仅网关与本机可达，未发现其他同网段设备".to_string()
    } else {
        "当前为 Wi-Fi 接入，除本机外未发现任何存活设备（网关也未响应）".to_string()
    };
    ApIsolationVerdict {
        suspected: true,
        reason: Some(reason),
    }
}

/// 扫描计划：把「理论网段」与「实际要扫的地址窗口」分开表达
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanPlan {
    /// 网段网络地址（u32 大端序解释）
    pub network: u32,
    /// 本机真实前缀，展示用，不做收敛
    pub prefix: u8,
    /// 理论可用地址数（去掉网络号与定向广播地址）
    pub total: u32,
    /// 实际计划扫描的地址数 = min(total, MAX_SCAN_HOSTS)
    pub planned: u32,
    /// 实际扫描区间首个地址；total == 0 时区间为空
    pub start: u32,
    pub end: u32,
    /// 理论可用地址数超过上限、区间被裁剪
    pub truncated: bool,
}

fn prefix_mask(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix as u32)
    }
}

/// 按本机地址与掩码推导扫描计划（纯函数，便于单测）
pub fn plan_scan(ip: Ipv4Addr, prefix: u8) -> ScanPlan {
    let prefix = prefix.min(32);
    let ipn = u32::from(ip);
    let mask = prefix_mask(prefix);
    let network = ipn & mask;
    plan_with_bounds(network, network | !mask, prefix, ipn)
}

/// 扫描计划核心：network/broadcast 决定理论可用地址，ipn 决定裁剪窗口位置。
/// 裁剪策略：以本机地址所在的 1024 地址块为窗口（确定性，可单测），
/// 而不是固定从网段头部开始扫，避免 /16 等大网段白白扫掉无关地址。
fn plan_with_bounds(network: u32, broadcast: u32, prefix: u8, ipn: u32) -> ScanPlan {
    let (start, end) = if prefix >= 31 {
        // /31、/32 没有独立广播地址概念，地址全部可用
        (network, broadcast)
    } else {
        (network.saturating_add(1), broadcast.saturating_sub(1))
    };
    if start > end {
        // 可用地址为 0 的退化边界：不发起任何探测
        return ScanPlan {
            network,
            prefix,
            total: 0,
            planned: 0,
            start,
            end,
            truncated: false,
        };
    }
    let total = end - start + 1;
    if total <= MAX_SCAN_HOSTS {
        return ScanPlan {
            network,
            prefix,
            total,
            planned: total,
            start,
            end,
            truncated: false,
        };
    }

    // 本机地址在网段内的偏移 → 对齐到 1024 地址块的窗口
    let block = ipn.saturating_sub(network) / MAX_SCAN_HOSTS;
    let block_start = network.saturating_add(block.saturating_mul(MAX_SCAN_HOSTS));
    let block_end = block_start.saturating_add(MAX_SCAN_HOSTS - 1);
    let mut win_start = block_start.max(start);
    let mut win_end = block_end.min(end);
    if win_start > win_end {
        // 兜底：本机地址在可用范围外时，从可用范围头部取 1024 个
        win_start = start;
        win_end = start.saturating_add(MAX_SCAN_HOSTS - 1).min(end);
    }
    ScanPlan {
        network,
        prefix,
        total,
        planned: win_end - win_start + 1,
        start: win_start,
        end: win_end,
        truncated: true,
    }
}

fn network_label(network: u32, prefix: u8) -> String {
    format!("{}/{}", Ipv4Addr::from(network), prefix)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 读取系统 ARP 缓存：IP → MAC
#[cfg(windows)]
fn read_arp() -> HashMap<String, String> {
    let mut map = HashMap::new();
    unsafe {
        let mut size: u32 = 0;
        let ret = GetIpNetTable(std::ptr::null_mut(), &mut size, 0);
        if ret != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return map;
        }
        let mut buf: Vec<u32> = vec![0; (size as usize + 3) / 4];
        let ret = GetIpNetTable(buf.as_mut_ptr() as *mut MIB_IPNETTABLE, &mut size, 0);
        if ret != NO_ERROR {
            return map;
        }
        let table = &*(buf.as_ptr() as *const MIB_IPNETTABLE);
        let rows = std::slice::from_raw_parts(table.table.as_ptr(), table.dwNumEntries as usize);
        for row in rows {
            if row.Anonymous.dwType == 1 {
                // 无效条目
                continue;
            }
            let len = (row.dwPhysAddrLen as usize).min(6);
            if len != 6 {
                continue;
            }
            let mac = row.bPhysAddr[..6]
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(":");
            if mac == "00:00:00:00:00:00" {
                continue;
            }
            map.insert(Ipv4Addr::from(row.dwAddr.to_le_bytes()).to_string(), mac);
        }
    }
    map
}

/// Android 可读取时从内核 ARP 表补全 MAC；新版本系统拒绝读取时自然降级为空。
#[cfg(target_os = "android")]
fn read_arp() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(text) = std::fs::read_to_string("/proc/net/arp") else {
        return map;
    };
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 6 || fields[0].parse::<Ipv4Addr>().is_err() {
            continue;
        }
        let flags = u32::from_str_radix(fields[2].trim_start_matches("0x"), 16).unwrap_or(0);
        let mac = fields[3].to_uppercase();
        if flags & 0x2 != 0 && mac.len() == 17 && mac != "00:00:00:00:00:00" {
            map.insert(fields[0].to_string(), mac);
        }
    }
    map
}

#[cfg(not(any(windows, target_os = "android")))]
fn read_arp() -> HashMap<String, String> {
    HashMap::new()
}

/// 反向解析主机名（PTR / NetBIOS），失败静默返回 None
#[cfg(windows)]
fn reverse_name(ip: Ipv4Addr) -> Option<String> {
    unsafe {
        let mut sa = [0u8; 16];
        sa[0..2].copy_from_slice(&2u16.to_ne_bytes());
        sa[2..4].copy_from_slice(&0u16.to_be_bytes());
        sa[4..8].copy_from_slice(&ip.octets());

        let mut buf = [0u16; 256];
        let rc = GetNameInfoW(
            sa.as_ptr() as *const SOCKADDR,
            16,
            buf.as_mut_ptr(),
            256,
            std::ptr::null_mut(),
            0,
            4, // NI_NAMEREQD
        );
        if rc != 0 {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
        if len == 0 {
            return None;
        }
        let name = String::from_utf16_lossy(&buf[..len]);
        let trimmed = name.trim_end_matches('.').to_string();
        if trimmed.is_empty() || trimmed == ip.to_string() {
            None
        } else {
            Some(trimmed)
        }
    }
}

#[cfg(not(windows))]
fn reverse_name(_ip: Ipv4Addr) -> Option<String> {
    None
}

/// 精简 OUI 库：覆盖家庭/办公常见厂商，未收录时显示未知
fn vendor_of(mac: &str) -> Option<&'static str> {
    const TABLE: [(&str, &str); 32] = [
        ("001B21", "Intel"),
        ("3C970E", "Intel"),
        ("8C1645", "Intel"),
        ("00E04C", "Realtek"),
        ("50642B", "TP-Link"),
        ("A42BB0", "TP-Link"),
        ("C46E1F", "TP-Link"),
        ("640980", "Xiaomi"),
        ("7811DC", "Xiaomi"),
        ("F0B429", "Xiaomi"),
        ("00E0FC", "华为"),
        ("70723C", "华为"),
        ("2CAB00", "华为"),
        ("000393", "Apple"),
        ("3C0754", "Apple"),
        ("A483E7", "Apple"),
        ("F01898", "Apple"),
        ("0012FB", "Samsung"),
        ("342387", "Samsung"),
        ("8C7712", "Samsung"),
        ("001B11", "D-Link"),
        ("1C7EE5", "D-Link"),
        ("001AA1", "Cisco"),
        ("000C85", "Cisco"),
        ("002389", "H3C"),
        ("3C8C40", "H3C"),
        ("001A2B", "ZTE"),
        ("34E0CF", "ZTE"),
        ("4419B6", "海康威视"),
        ("C056E3", "海康威视"),
        ("3CEF8C", "大华"),
        ("240AC4", "Espressif"),
    ];
    let key = mac.replace(':', "").to_uppercase();
    if key.len() < 6 {
        return None;
    }
    let prefix = &key[..6];
    TABLE
        .iter()
        .find(|(oui, _)| *oui == prefix)
        .map(|(_, name)| *name)
}

fn make_host(ip: &str, rtt: Option<u32>, self_ip: &str, gateway: Option<&str>) -> LanHost {
    LanHost {
        ip: ip.to_string(),
        mac: None,
        vendor: None,
        hostname: None,
        rtt_ms: rtt,
        is_gateway: gateway.map(|g| g == ip).unwrap_or(false),
        is_self: ip == self_ip,
    }
}

fn emit_progress(
    emit: &Emit,
    phase: &str,
    scanned: u32,
    total: u32,
    planned: u32,
    hosts: &[LanHost],
) {
    emit(LanProgress {
        phase: phase.to_string(),
        scanned,
        total,
        planned,
        alive: hosts.len() as u32,
        hosts: hosts.to_vec(),
    });
}

/// 执行局域网扫描：按网段并发 ICMP，再用 ARP 缓存补 MAC，最后反查主机名
pub async fn run(
    adapter_id: Option<String>,
    cancel: Arc<AtomicBool>,
    emit: Emit,
) -> Result<LanReport, String> {
    let started = Instant::now();
    let adapters = adapter::list_adapters().map_err(|e| format!("读取网卡失败：{e}"))?;
    let target = adapter_id
        .as_deref()
        .and_then(|id| adapters.iter().find(|a| a.id == id))
        .or_else(|| adapter::active_adapter(&adapters))
        .ok_or_else(|| "未找到可扫描的网卡，请确认已连接网络".to_string())?;

    let primary = target
        .primary_v4()
        .ok_or_else(|| format!("{} 没有可用的 IPv4 地址", target.name))?;
    let local_ip: Ipv4Addr = primary
        .address
        .parse()
        .map_err(|_| "本机地址格式异常".to_string())?;
    if primary.is_apipa {
        return Err("当前为 169.254 自动地址，未获取 DHCP IP，无法确定局域网网段".to_string());
    }
    let gateway = target.gateways.first().cloned();

    // total = 理论可用地址数；planned = 实际计划扫描数（大网段时被裁剪）
    let plan = plan_scan(local_ip, primary.prefix_len);
    let total = plan.total;
    let planned = plan.planned;
    let subnet = network_label(plan.network, plan.prefix);

    let mut hosts: Vec<LanHost> = vec![make_host(
        &local_ip.to_string(),
        Some(0),
        &local_ip.to_string(),
        gateway.as_deref(),
    )];
    if let Some(gw) = &gateway {
        if gw != &local_ip.to_string() {
            hosts.push(make_host(gw, None, &local_ip.to_string(), Some(gw)));
        }
    }
    emit_progress(&emit, "running", 0, total, planned, &hosts);

    let semaphore = Arc::new(Semaphore::new(PING_CONCURRENCY));
    let mut set: JoinSet<(u32, Result<Result<u32, String>, tokio::task::JoinError>)> =
        JoinSet::new();
    // 可用地址为 0 的退化网段不发起探测
    let planned_iter: Vec<u32> = if planned == 0 {
        Vec::new()
    } else {
        (plan.start..=plan.end).collect()
    };
    for ipn in planned_iter {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if Ipv4Addr::from(ipn) == local_ip {
            continue;
        }
        let permit = match semaphore.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => break,
        };
        set.spawn(async move {
            let ip = Ipv4Addr::from(ipn);
            let res =
                tokio::task::spawn_blocking(move || probe::icmp_ping(ip, PING_TIMEOUT_MS)).await;
            drop(permit);
            (ipn, res)
        });
    }

    let mut scanned: u32 = 0;
    let mut last_emit = Instant::now();
    let mut cancelled = false;
    while let Some(joined) = set.join_next().await {
        scanned += 1;
        if let Ok((ipn, Ok(Ok(ms)))) = joined {
            let ip = Ipv4Addr::from(ipn);
            if !hosts.iter().any(|h| h.ip == ip.to_string()) {
                hosts.push(make_host(
                    &ip.to_string(),
                    Some(ms),
                    &local_ip.to_string(),
                    gateway.as_deref(),
                ));
            }
        }
        let interval_ok = last_emit.elapsed() >= Duration::from_millis(120);
        if interval_ok || scanned == planned {
            let snapshot = sort_hosts(hosts.clone());
            emit_progress(&emit, "running", scanned, total, planned, &snapshot);
            last_emit = Instant::now();
        }
        if cancel.load(Ordering::SeqCst) {
            cancelled = true;
            set.abort_all();
            break;
        }
    }

    // ARP 缓存补全 MAC 与厂商
    let arp = tokio::task::spawn_blocking(read_arp)
        .await
        .unwrap_or_default();
    for host in hosts.iter_mut() {
        if host.is_self && !target.mac.is_empty() {
            host.mac = Some(target.mac.clone());
        } else if let Some(mac) = arp.get(&host.ip) {
            host.mac = Some(mac.clone());
        }
        if let Some(mac) = &host.mac {
            host.vendor = vendor_of(mac).map(|v| v.to_string());
        }
    }

    // 反向解析主机名（限量，避免拖长扫描时延）
    let indices: Vec<usize> = hosts
        .iter()
        .enumerate()
        .filter(|(_, h)| !h.is_self)
        .map(|(i, _)| i)
        .take(REVERSE_LIMIT)
        .collect();
    if !indices.is_empty() && !cancelled {
        emit_progress(
            &emit,
            "resolving",
            scanned,
            total,
            planned,
            &sort_hosts(hosts.clone()),
        );
        for chunk in indices.chunks(8) {
            let mut set = JoinSet::new();
            for &i in chunk {
                let ip = hosts[i].ip.parse::<Ipv4Addr>().ok();
                let Some(ip) = ip else { continue };
                set.spawn(async move {
                    let name = tokio::time::timeout(
                        Duration::from_millis(REVERSE_TIMEOUT_MS),
                        tokio::task::spawn_blocking(move || reverse_name(ip)),
                    )
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .flatten();
                    (i, name)
                });
            }
            while let Some(joined) = set.join_next().await {
                if let Ok((i, Some(name))) = joined {
                    hosts[i].hostname = Some(name);
                }
            }
        }
    }

    let hosts = sort_hosts(hosts);
    emit_progress(
        &emit,
        if cancelled { "cancelled" } else { "done" },
        scanned,
        total,
        planned,
        &hosts,
    );

    let gateway_alive = hosts.iter().any(|h| h.is_gateway);
    let isolation = judge_ap_isolation(
        target.kind == "wifi",
        hosts.len(),
        gateway_alive,
        scanned,
        cancelled,
    );

    Ok(LanReport {
        subnet,
        prefix: plan.prefix,
        local_ip: local_ip.to_string(),
        gateway,
        alive_count: hosts.len(),
        hosts,
        scanned,
        total,
        planned,
        scan_start: if planned == 0 {
            String::new()
        } else {
            Ipv4Addr::from(plan.start).to_string()
        },
        scan_end: if planned == 0 {
            String::new()
        } else {
            Ipv4Addr::from(plan.end).to_string()
        },
        truncated: plan.truncated,
        cancelled,
        ap_isolation_suspected: isolation.suspected,
        ap_isolation_reason: isolation.reason,
        duration_ms: started.elapsed().as_millis() as u64,
        ts_ms: now_ms(),
    })
}

fn sort_hosts(mut hosts: Vec<LanHost>) -> Vec<LanHost> {
    hosts.sort_by(|a, b| {
        b.is_self
            .cmp(&a.is_self)
            .then_with(|| b.is_gateway.cmp(&a.is_gateway))
            .then_with(|| {
                let pa = a.ip.parse::<Ipv4Addr>().ok().map(|i| u32::from(i));
                let pb = b.ip.parse::<Ipv4Addr>().ok().map(|i| u32::from(i));
                pa.cmp(&pb)
            })
    });
    hosts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().expect("测试地址应合法")
    }

    /// /24：理论 254 个可用地址，未超上限，全量扫描
    #[test]
    fn plan_slash24_scans_everything() {
        let plan = plan_scan(ip("192.168.31.37"), 24);
        assert_eq!(plan.prefix, 24);
        assert_eq!(plan.total, 254);
        assert_eq!(plan.planned, 254);
        assert!(!plan.truncated);
        assert_eq!(plan.start, u32::from(ip("192.168.31.1")));
        assert_eq!(plan.end, u32::from(ip("192.168.31.254")));
    }

    /// /22：可用 1022 个，仍在 1024 上限内，不裁剪
    #[test]
    fn plan_slash22_is_within_limit() {
        let plan = plan_scan(ip("192.168.5.37"), 22);
        assert_eq!(plan.total, 1022);
        assert_eq!(plan.planned, 1022);
        assert!(!plan.truncated);
        assert_eq!(plan.start, u32::from(ip("192.168.4.1")));
        assert_eq!(plan.end, u32::from(ip("192.168.7.254")));
    }

    /// /16（65534 个可用地址）：裁剪到本机地址所在的 1024 地址块
    #[test]
    fn plan_slash16_truncates_to_local_block() {
        let local = u32::from(ip("10.0.5.7"));
        let plan = plan_scan(ip("10.0.5.7"), 16);
        assert!(plan.truncated);
        assert_eq!(plan.total, 65534);
        assert_eq!(plan.planned, MAX_SCAN_HOSTS);
        assert_eq!(plan.planned, plan.end - plan.start + 1);
        assert!(plan.start <= local && local <= plan.end);
        assert_eq!(plan.start, u32::from(ip("10.0.4.0")));
        assert_eq!(plan.end, u32::from(ip("10.0.7.255")));
    }

    /// /8（1677 万可用地址）：同样裁剪到 1024 个，且窗口包含本机
    #[test]
    fn plan_slash8_truncates_to_local_block() {
        let local = u32::from(ip("10.5.9.3"));
        let plan = plan_scan(ip("10.5.9.3"), 8);
        assert!(plan.truncated);
        assert_eq!(plan.total, 16_777_214);
        assert_eq!(plan.planned, MAX_SCAN_HOSTS);
        assert!(plan.start <= local && local <= plan.end);
        assert_eq!(plan.start, u32::from(ip("10.5.8.0")));
        assert_eq!(plan.end, u32::from(ip("10.5.11.255")));
    }

    /// 可用地址为 0 的退化区间：给出空计划且不越界
    #[test]
    fn plan_with_zero_usable_addresses_is_empty() {
        let plan = plan_with_bounds(
            u32::from(ip("10.0.0.3")),
            u32::from(ip("10.0.0.2")),
            24,
            u32::from(ip("10.0.0.3")),
        );
        assert_eq!(plan.total, 0);
        assert_eq!(plan.planned, 0);
        assert!(!plan.truncated);
    }

    /// 前缀越界与 /32 单地址网段：前缀夹紧到 32，可用地址 1 个
    #[test]
    fn plan_clamps_prefix_and_handles_single_host() {
        let plan = plan_scan(ip("192.168.1.9"), 40);
        assert_eq!(plan.prefix, 32);
        assert_eq!(plan.total, 1);
        assert_eq!(plan.planned, 1);
        assert_eq!(plan.start, plan.end);
        assert!(!plan.truncated);
    }

    /// 存活 0（异常样本）：不推测 AP 隔离
    #[test]
    fn ap_isolation_ignores_empty_sample() {
        let verdict = judge_ap_isolation(true, 0, false, 254, false);
        assert!(!verdict.suspected);
        assert!(verdict.reason.is_none());
    }

    /// 仅自身存活且为 Wi-Fi：推测 AP 隔离
    #[test]
    fn ap_isolation_suspected_when_only_self() {
        let verdict = judge_ap_isolation(true, 1, false, 254, false);
        assert!(verdict.suspected);
        assert!(verdict
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("未发现任何存活设备"));
    }

    /// 仅网关 + 自身且为 Wi-Fi：同样推测（网关可达但看不到其他客户端）
    #[test]
    fn ap_isolation_suspected_when_only_gateway_and_self() {
        let verdict = judge_ap_isolation(true, 2, true, 254, false);
        assert!(verdict.suspected);
        assert!(verdict
            .reason
            .as_deref()
            .unwrap_or("")
            .contains("仅网关与本机可达"));
    }

    /// 存在其他同网段主机：二层互通正常，不提示
    #[test]
    fn ap_isolation_not_suspected_with_peers() {
        let verdict = judge_ap_isolation(true, 3, true, 254, false);
        assert!(!verdict.suspected);
        assert!(verdict.reason.is_none());
    }

    /// 有线接入或扫描被取消：不推测 AP 隔离
    #[test]
    fn ap_isolation_skipped_for_ethernet_and_cancel() {
        assert!(!judge_ap_isolation(false, 1, false, 254, false).suspected);
        assert!(!judge_ap_isolation(true, 1, false, 12, true).suspected);
        assert!(!judge_ap_isolation(true, 1, false, 0, false).suspected);
    }
}
