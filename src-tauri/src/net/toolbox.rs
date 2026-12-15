//! 工具箱：Windows 网络排障命令的执行与结构化解析。
//!
//! 设计原则：
//! - 纯解析函数（parse_* / detect_* / count_*）跨平台编译，便于单测覆盖异常分支。
//! - 命令执行与系统封装仅在 Windows 下实现；非 Windows 提供 stub，保证 diagnose 优雅 skip。
//! - 命令输出先按系统 OEM 代码页解码（GBK/936），解析只依赖语言无关的结构字段
//!   （IP / MAC / 数字 / 状态关键字），单位与标题同时兼容中英文（ms / 毫秒）。

use serde::Serialize;
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const EVENT_PING: &str = "toolbox://ping";

/// 超过该数量的 SYN_SENT 视为异常（疑似中病毒）
pub const SYN_SENT_THRESHOLD: usize = 50;

// ===================== 共享数据结构 =====================

#[derive(Debug, Clone, Serialize)]
pub struct ArpEntry {
    pub ip: String,
    pub mac: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArpConflict {
    pub ip: String,
    pub macs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArpReport {
    pub entries: Vec<ArpEntry>,
    pub conflicts: Vec<ArpConflict>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteEntry {
    pub destination: String,
    pub mask: String,
    pub gateway: String,
    pub interface: String,
    pub metric: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteReport {
    pub entries: Vec<RouteEntry>,
    pub has_default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetstatEntry {
    pub proto: String,
    pub local: String,
    pub foreign: String,
    pub state: String,
    pub pid: u32,
    pub process: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetstatReport {
    pub entries: Vec<NetstatEntry>,
    pub syn_sent: usize,
    pub syn_sent_warn: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TraceHop {
    pub hop: u32,
    pub rtts: Vec<Option<u32>>,
    pub ip: Option<String>,
    pub timed_out: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct TraceReport {
    pub target: String,
    pub hops: Vec<TraceHop>,
    /// 首个全部超时的跳号（疑似故障点），从 1 开始；None 表示未发现
    pub fault_hop: Option<u32>,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PingProgress {
    pub phase: String,
    pub seq: u32,
    pub sent: u32,
    pub received: u32,
    pub loss: f64,
    pub last_rtt_ms: Option<u32>,
    pub min_ms: Option<u32>,
    pub max_ms: Option<u32>,
    pub avg_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub target_ip: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PingReport {
    pub target: String,
    pub target_ip: String,
    pub sent: u32,
    pub received: u32,
    pub loss: f64,
    pub min_ms: Option<u32>,
    pub max_ms: Option<u32>,
    pub avg_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub samples: Vec<PingSample>,
    pub duration_ms: u64,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PingSample {
    pub seq: u32,
    pub rtt_ms: Option<u32>,
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PortCheckResult {
    pub host: String,
    pub port: u16,
    pub resolved_ip: Option<String>,
    pub reachable: bool,
    pub rtt_ms: Option<u64>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NslookupResult {
    pub domain: String,
    pub server: Option<String>,
    pub addresses: Vec<String>,
    pub rtt_ms: Option<f64>,
    pub ok: bool,
    pub error: Option<String>,
}

pub type PingEmit = Arc<dyn Fn(PingProgress) + Send + Sync>;

// ===================== 纯解析函数（跨平台，便于单测） =====================

fn is_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok())
}

fn is_mac(s: &str) -> bool {
    (s.len() == 17 || s.len() == 14)
        && (s.contains('-') || s.contains(':'))
        && s.chars().filter(|c| c.is_ascii_hexdigit()).count() == 12
}

fn mac_key(mac: &str) -> String {
    mac.chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_lowercase()
}

/// tracert 的延迟单位：英文系统为 `ms`，中文系统为「毫秒」。
fn is_ms_unit(token: &str) -> bool {
    token.eq_ignore_ascii_case("ms") || token == "毫秒"
}

/// 解析 `arp -a` 输出。中文 Windows 表头为中文，但数据行字段均为 ASCII。
pub fn parse_arp(stdout: &str) -> Vec<ArpEntry> {
    let mut entries = Vec::new();
    for raw in stdout.lines() {
        let tokens: Vec<&str> = raw.split_whitespace().collect();
        if tokens.len() >= 3 && is_ipv4(tokens[0]) && is_mac(tokens[1]) {
            entries.push(ArpEntry {
                ip: tokens[0].to_string(),
                mac: tokens[1].to_string(),
                kind: tokens[2].to_string(),
            });
        }
    }
    entries
}

/// 检测同一 IP 对应多个不同 MAC 的冲突。
pub fn detect_arp_conflicts(entries: &[ArpEntry]) -> Vec<ArpConflict> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for e in entries {
        map.entry(e.ip.clone())
            .or_default()
            .push(mac_key(&e.mac));
    }
    let mut conflicts: Vec<ArpConflict> = map
        .into_iter()
        .filter_map(|(ip, mut macs)| {
            macs.sort();
            macs.dedup();
            if macs.len() > 1 {
                Some(ArpConflict { ip, macs })
            } else {
                None
            }
        })
        .collect();
    conflicts.sort_by(|a, b| a.ip.cmp(&b.ip));
    conflicts
}

/// 解析 `route print -4` 的路由行。与语言无关：不依赖 “Active Routes” 等
/// 本地化标题，只取前两列为合法 IPv4（目标地址 / 掩码）的行，兼容中英文 Windows。
pub fn parse_route_print(stdout: &str) -> Vec<RouteEntry> {
    let mut entries = Vec::new();
    for raw in stdout.lines() {
        let tokens: Vec<&str> = raw.split_whitespace().collect();
        if tokens.len() >= 5 && is_ipv4(tokens[0]) && is_ipv4(tokens[1]) {
            let destination = tokens[0].to_string();
            let mask = tokens[1].to_string();
            entries.push(RouteEntry {
                is_default: destination == "0.0.0.0" && mask == "0.0.0.0",
                destination,
                mask,
                gateway: tokens[2].to_string(),
                interface: tokens[3].to_string(),
                metric: tokens[4].to_string(),
            });
        }
    }
    entries
}

pub fn has_default_route(entries: &[RouteEntry]) -> bool {
    entries.iter().any(|e| e.is_default)
}

/// 解析 `netstat -ano` 输出（不解析进程名，进程名由 resolve 单独补充）。
pub fn parse_netstat(stdout: &str) -> Vec<NetstatEntry> {
    let mut entries = Vec::new();
    for raw in stdout.lines() {
        let tokens: Vec<&str> = raw.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let proto = tokens[0].to_uppercase();
        if proto != "TCP" && proto != "UDP" {
            continue;
        }
        let (state, pid_token) = if proto == "TCP" && tokens.len() >= 5 {
            (tokens[3].to_string(), tokens[4])
        } else if proto == "UDP" && tokens.len() >= 4 {
            (String::new(), tokens[3])
        } else {
            continue;
        };
        let pid: u32 = match pid_token.parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        entries.push(NetstatEntry {
            proto,
            local: tokens[1].to_string(),
            foreign: tokens[2].to_string(),
            state,
            pid,
            process: String::new(),
        });
    }
    entries
}

pub fn count_syn_sent(entries: &[NetstatEntry]) -> usize {
    entries.iter().filter(|e| e.state == "SYN_SENT").count()
}

/// 解析 `tracert -d` 输出。每跳取 3 次 RTT 样本（None 表示该次超时），
/// 三次全部超时则 `timed_out = true`。
pub fn parse_tracert(stdout: &str) -> Vec<TraceHop> {
    let mut hops = Vec::new();
    for raw in stdout.lines() {
        let line = raw.trim();
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let hop: u32 = match tokens[0].parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        // 取最后一个 IPv4 token 作为该跳 IP
        let ip_idx = tokens.iter().rposition(|t| is_ipv4(t));
        let ip = ip_idx.map(|i| tokens[i].to_string());
        let scan_end = ip_idx.unwrap_or(tokens.len());
        let mut rtts: Vec<Option<u32>> = Vec::with_capacity(3);
        let mut i = 1;
        while i < scan_end && rtts.len() < 3 {
            let t = tokens[i];
            if t == "*" {
                rtts.push(None);
                i += 1;
            } else if is_ms_unit(t) {
                i += 1;
            } else if i + 1 < scan_end && is_ms_unit(tokens[i + 1]) {
                // "<1 ms" / "12 ms"：数字部分可能带前导 '<'
                let num: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
                let v: u32 = num.parse().unwrap_or(0);
                rtts.push(Some(v));
                i += 2;
            } else {
                i += 1;
            }
        }
        while rtts.len() < 3 {
            rtts.push(None);
        }
        let timed_out = ip.is_none() && rtts.iter().all(|r| r.is_none());
        hops.push(TraceHop {
            hop,
            rtts,
            ip,
            timed_out,
        });
    }
    hops
}

pub fn first_timed_out_hop(hops: &[TraceHop]) -> Option<u32> {
    hops.iter().find(|h| h.timed_out).map(|h| h.hop)
}

// ===================== Windows 命令执行 =====================

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 按系统 OEM 代码页（中文 Windows 为 GBK/936）解码控制台原始字节，
/// 避免 `route`/`arp` 等命令的中文输出（“活动路由”“动态”等）变成乱码。
#[cfg(windows)]
fn decode_oem(bytes: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP};
    if bytes.is_empty() {
        return String::new();
    }
    let needed = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            0,
            bytes.as_ptr(),
            bytes.len() as i32,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return String::from_utf8_lossy(bytes).to_string();
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            0,
            bytes.as_ptr(),
            bytes.len() as i32,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return String::from_utf8_lossy(bytes).to_string();
    }
    String::from_utf16_lossy(&wide[..written as usize])
}

#[cfg(windows)]
struct CmdOutput {
    text: String,
    success: bool,
    cancelled: bool,
}

#[cfg(windows)]
fn run_hidden_raw(
    prog: &str,
    args: &[&str],
    timeout_ms: u64,
    cancel: Option<&AtomicBool>,
) -> Result<CmdOutput, String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    let mut child = std::process::Command::new(prog)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 {prog}: {e}"))?;

    // 必须并发读取管道：netstat/tasklist 输出可能超过管道缓冲（约 64KB），
    // 子进程会阻塞在 write 上永不退出，表现为“执行超时”且输出全部丢失。
    let mut out_pipe = child
        .stdout
        .take()
        .ok_or_else(|| format!("无法读取 {prog} 输出"))?;
    let mut err_pipe = child
        .stderr
        .take()
        .ok_or_else(|| format!("无法读取 {prog} 输出"))?;
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out_pipe.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err_pipe.read_to_end(&mut buf);
        buf
    });

    enum Outcome {
        Done(bool),
        Cancelled,
        Timeout,
        WaitError(String),
    }

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let outcome = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Outcome::Done(status.success()),
            Ok(None) => {
                if cancel.map(|c| c.load(Ordering::SeqCst)).unwrap_or(false) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Outcome::Cancelled;
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Outcome::Timeout;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break Outcome::WaitError(format!("等待 {prog} 失败: {e}"));
            }
        }
    };

    let mut buf = out_reader.join().unwrap_or_default();
    buf.extend_from_slice(&err_reader.join().unwrap_or_default());
    match outcome {
        Outcome::Timeout => Err(format!("{prog} 执行超时（{timeout_ms} ms）")),
        Outcome::WaitError(e) => Err(e),
        Outcome::Cancelled => Ok(CmdOutput {
            text: decode_oem(&buf),
            success: false,
            cancelled: true,
        }),
        Outcome::Done(success) => Ok(CmdOutput {
            text: decode_oem(&buf),
            success,
            cancelled: false,
        }),
    }
}

#[cfg(windows)]
pub fn run_hidden(prog: &str, args: &[&str], timeout_ms: u64) -> Result<String, String> {
    run_hidden_raw(prog, args, timeout_ms, None).map(|out| out.text)
}

#[cfg(not(windows))]
pub fn run_hidden(_prog: &str, _args: &[&str], _timeout_ms: u64) -> Result<String, String> {
    Err("当前平台不支持工具箱命令（仅 Windows）".to_string())
}

// ===================== 诊断用快捷检查（Windows 实现） =====================

#[cfg(windows)]
pub fn check_loopback() -> Result<u32, String> {
    crate::net::probe::icmp_ping(Ipv4Addr::LOCALHOST, 1500)
}

#[cfg(windows)]
pub fn check_default_route() -> Result<bool, String> {
    let out = run_hidden("route", &["print", "-4"], 4000)?;
    Ok(has_default_route(&parse_route_print(&out)))
}

#[cfg(windows)]
pub fn check_arp_conflicts() -> Result<Vec<ArpConflict>, String> {
    let out = run_hidden("arp", &["-a"], 4000)?;
    let entries = parse_arp(&out);
    Ok(detect_arp_conflicts(&entries))
}

#[cfg(windows)]
pub fn count_syn_sent_live() -> Result<usize, String> {
    let out = run_hidden("netstat", &["-ano"], 4000)?;
    Ok(count_syn_sent(&parse_netstat(&out)))
}

#[cfg(windows)]
pub fn ping_public() -> Result<u32, String> {
    crate::net::probe::icmp_ping(Ipv4Addr::new(8, 8, 8, 8), 2000)
}

#[cfg(windows)]
pub fn run_tracert(target: &str, max_hops: u32, timeout_ms: u64) -> Result<Vec<TraceHop>, String> {
    run_tracert_with_cancel(target, max_hops, timeout_ms, None).map(|(hops, _)| hops)
}

#[cfg(windows)]
pub fn run_tracert_with_cancel(
    target: &str,
    max_hops: u32,
    timeout_ms: u64,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<(Vec<TraceHop>, bool), String> {
    let hops_arg = max_hops.to_string();
    let w_arg = timeout_ms.to_string();
    let out = run_hidden_raw(
        "tracert",
        &["-d", "-h", &hops_arg, "-w", &w_arg, target],
        // 每跳最多 3 次探测，每次最多 timeout_ms；留足缓冲，避免提前掐断导致“执行超时”。
        (max_hops as u64 * (timeout_ms * 3 + 1500) + 8000).min(180_000),
        cancel.as_deref(),
    )?;
    Ok((parse_tracert(&out.text), out.cancelled))
}

// 非 Windows stub：诊断步骤将据此标记 skip
#[cfg(not(windows))]
pub fn check_loopback() -> Result<u32, String> {
    Err("skip".to_string())
}
#[cfg(not(windows))]
pub fn check_default_route() -> Result<bool, String> {
    Err("skip".to_string())
}
#[cfg(not(windows))]
pub fn check_arp_conflicts() -> Result<Vec<ArpConflict>, String> {
    Err("skip".to_string())
}
#[cfg(not(windows))]
pub fn count_syn_sent_live() -> Result<usize, String> {
    Err("skip".to_string())
}
#[cfg(not(windows))]
pub fn ping_public() -> Result<u32, String> {
    Err("skip".to_string())
}
#[cfg(not(windows))]
pub fn run_tracert(_target: &str, _max_hops: u32, _timeout_ms: u64) -> Result<Vec<TraceHop>, String> {
    Err("skip".to_string())
}
#[cfg(not(windows))]
pub fn run_tracert_with_cancel(
    _target: &str,
    _max_hops: u32,
    _timeout_ms: u64,
    _cancel: Option<Arc<AtomicBool>>,
) -> Result<(Vec<TraceHop>, bool), String> {
    Err("skip".to_string())
}

// ===================== 工具箱命令实现 =====================

/// 解析域名/IP 为首个 IPv4（用于长 Ping 与端口检测）。
async fn resolve_first_ipv4(host: &str) -> Result<Ipv4Addr, String> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(ip);
    }
    let addrs = tokio::net::lookup_host(format!("{host}:0"))
        .await
        .map_err(|e| format!("无法解析 {host}: {e}"))?;
    for addr in addrs {
        if let std::net::IpAddr::V4(v4) = addr.ip() {
            return Ok(v4);
        }
    }
    Err(format!("{host} 没有解析到 IPv4 地址"))
}

/// 持续长 Ping：用 IcmpSendEcho 逐秒探测，实时 emit 进度。
pub async fn long_ping(
    target: &str,
    duration_s: u64,
    cancel: Arc<AtomicBool>,
    emit: PingEmit,
) -> Result<PingReport, String> {
    let target_ip = resolve_first_ipv4(target).await?;
    let ip = target_ip;
    let started = Instant::now();
    let deadline = started + Duration::from_secs(duration_s);
    let mut samples: Vec<PingSample> = Vec::new();
    let mut sent: u32 = 0;
    let mut received: u32 = 0;
    let mut rtts: Vec<u32> = Vec::new();
    let mut last_rtt: Option<u32> = None;
    let mut min_ms: Option<u32> = None;
    let mut max_ms: Option<u32> = None;
    let mut diffs: Vec<u64> = Vec::new();
    let mut prev_rtt: Option<u32> = None;

    let mut seq: u32 = 0;
    while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
        seq += 1;
        sent += 1;
        let ip_for_ping = ip;
        let result = tokio::task::spawn_blocking(move || {
            crate::net::probe::icmp_ping(ip_for_ping, 1500)
        })
        .await;
        let rtt = match result {
            Ok(Ok(ms)) => {
                received += 1;
                rtts.push(ms);
                last_rtt = Some(ms);
                min_ms = Some(min_ms.map_or(ms, |m| m.min(ms)));
                max_ms = Some(max_ms.map_or(ms, |m| m.max(ms)));
                if let Some(prev) = prev_rtt {
                    diffs.push(ms.abs_diff(prev) as u64);
                }
                prev_rtt = Some(ms);
                Some(ms)
            }
            _ => {
                prev_rtt = None;
                None
            }
        };
        samples.push(PingSample {
            seq,
            rtt_ms: rtt,
            ok: rtt.is_some(),
        });
        let loss = if sent == 0 {
            0.0
        } else {
            (sent - received) as f64 / sent as f64 * 100.0
        };
        let avg = if rtts.is_empty() {
            None
        } else {
            Some(rtts.iter().sum::<u32>() as f64 / rtts.len() as f64)
        };
        let jitter = if diffs.is_empty() {
            None
        } else {
            Some(diffs.iter().sum::<u64>() as f64 / diffs.len() as f64)
        };
        emit(PingProgress {
            phase: "running".to_string(),
            seq,
            sent,
            received,
            loss: (loss * 10.0).round() / 10.0,
            last_rtt_ms: last_rtt,
            min_ms,
            max_ms,
            avg_ms: avg.map(|v| (v * 10.0).round() / 10.0),
            jitter_ms: jitter.map(|v| (v * 10.0).round() / 10.0),
            target_ip: ip.to_string(),
        });
        // 睡满 1 秒，或到截止时间；期间响应取消
        let sleep_end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < sleep_end && Instant::now() < deadline {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    let cancelled = cancel.load(Ordering::Relaxed);
    let loss = if sent == 0 {
        0.0
    } else {
        (sent - received) as f64 / sent as f64 * 100.0
    };
    let avg = if rtts.is_empty() {
        None
    } else {
        Some(rtts.iter().sum::<u32>() as f64 / rtts.len() as f64)
    };
    let jitter = if diffs.is_empty() {
        None
    } else {
        Some(diffs.iter().sum::<u64>() as f64 / diffs.len() as f64)
    };
    // 仅保留最近 200 条样本，避免报告过大
    let tail: Vec<PingSample> = if samples.len() > 200 {
        samples[samples.len() - 200..].to_vec()
    } else {
        samples.clone()
    };
    emit(PingProgress {
        phase: if cancelled { "cancelled" } else { "done" }.to_string(),
        seq,
        sent,
        received,
        loss: (loss * 10.0).round() / 10.0,
        last_rtt_ms: last_rtt,
        min_ms,
        max_ms,
        avg_ms: avg.map(|v| (v * 10.0).round() / 10.0),
        jitter_ms: jitter.map(|v| (v * 10.0).round() / 10.0),
        target_ip: ip.to_string(),
    });
    Ok(PingReport {
        target: target.to_string(),
        target_ip: ip.to_string(),
        sent,
        received,
        loss: (loss * 10.0).round() / 10.0,
        min_ms,
        max_ms,
        avg_ms: avg.map(|v| (v * 10.0).round() / 10.0),
        jitter_ms: jitter.map(|v| (v * 10.0).round() / 10.0),
        samples: tail,
        duration_ms: started.elapsed().as_millis() as u64,
        cancelled,
    })
}

/// 端口连通检测（等价 telnet）：先解析主机，再 TCP 连接，分类失败原因。
pub async fn port_check(host: &str, port: u16) -> Result<PortCheckResult, String> {
    use std::net::SocketAddr;
    let resolved = match resolve_first_ipv4(host).await {
        Ok(ip) => Some(ip.to_string()),
        Err(e) => {
            return Ok(PortCheckResult {
                host: host.to_string(),
                port,
                resolved_ip: None,
                reachable: false,
                rtt_ms: None,
                reason: format!("无法解析主机：{e}"),
            });
        }
    };
    let ip = resolved.as_deref().unwrap().parse::<Ipv4Addr>().map_err(|e| e.to_string())?;
    let addr = SocketAddr::new(std::net::IpAddr::V4(ip), port);
    let started = Instant::now();
    match tokio::time::timeout(Duration::from_millis(4000), tokio::net::TcpStream::connect(addr)).await {
        Ok(Ok(stream)) => {
            drop(stream);
            Ok(PortCheckResult {
                host: host.to_string(),
                port,
                resolved_ip: resolved,
                reachable: true,
                rtt_ms: Some(started.elapsed().as_millis() as u64),
                reason: String::new(),
            })
        }
        Ok(Err(e)) => {
            let raw = e.to_string().to_lowercase();
            let reason = if raw.contains("refused") || raw.contains("10061") {
                "端口未开放或被拒绝连接"
            } else if raw.contains("reset") || raw.contains("10054") {
                "连接被对端重置"
            } else {
                "连接失败"
            };
            Ok(PortCheckResult {
                host: host.to_string(),
                port,
                resolved_ip: resolved,
                reachable: false,
                rtt_ms: None,
                reason: format!("{reason}：{e}"),
            })
        }
        Err(_) => Ok(PortCheckResult {
            host: host.to_string(),
            port,
            resolved_ip: resolved,
            reachable: false,
            rtt_ms: None,
            reason: "连接超时（端口可能被防火墙拦截）".to_string(),
        }),
    }
}

/// DNS 查询（等价 nslookup）：指定服务器则直查，否则用系统解析器。
pub async fn nslookup(domain: &str, server: Option<&str>) -> Result<NslookupResult, String> {
    if let Some(s) = server {
        let srv: Ipv4Addr = s
            .parse()
            .map_err(|_| format!("DNS 服务器地址不合法：{s}"))?;
        let started = Instant::now();
        match tokio::time::timeout(Duration::from_millis(3000), crate::net::dns::query_once(srv, domain, 1500)).await {
            Ok(Ok((rtt, Some(answer)))) => Ok(NslookupResult {
                domain: domain.to_string(),
                server: Some(s.to_string()),
                addresses: answer.split(' ').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect(),
                rtt_ms: Some(rtt),
                ok: true,
                error: None,
            }),
            Ok(Ok((_, None))) => Ok(NslookupResult {
                domain: domain.to_string(),
                server: Some(s.to_string()),
                addresses: Vec::new(),
                rtt_ms: None,
                ok: false,
                error: Some("DNS 返回空答案，域名可能被拦截".to_string()),
            }),
            Ok(Err(e)) => {
                let elapsed = started.elapsed().as_millis() as u64;
                Ok(NslookupResult {
                    domain: domain.to_string(),
                    server: Some(s.to_string()),
                    addresses: Vec::new(),
                    rtt_ms: Some(elapsed as f64),
                    ok: false,
                    error: Some(e),
                })
            }
            Err(_) => Ok(NslookupResult {
                domain: domain.to_string(),
                server: Some(s.to_string()),
                addresses: Vec::new(),
                rtt_ms: None,
                ok: false,
                error: Some("查询超时".to_string()),
            }),
        }
    } else {
        // 系统解析器
        let started = Instant::now();
        match tokio::time::timeout(Duration::from_millis(3000), tokio::net::lookup_host(format!("{domain}:0"))).await {
            Ok(Ok(addrs)) => {
                let addresses: Vec<String> = addrs.map(|a| a.ip().to_string()).collect();
                if addresses.is_empty() {
                    Ok(NslookupResult {
                        domain: domain.to_string(),
                        server: None,
                        addresses: Vec::new(),
                        rtt_ms: None,
                        ok: false,
                        error: Some("未解析到任何地址".to_string()),
                    })
                } else {
                    Ok(NslookupResult {
                        domain: domain.to_string(),
                        server: None,
                        addresses,
                        rtt_ms: Some(started.elapsed().as_millis() as f64),
                        ok: true,
                        error: None,
                    })
                }
            }
            Ok(Err(e)) => Ok(NslookupResult {
                domain: domain.to_string(),
                server: None,
                addresses: Vec::new(),
                rtt_ms: None,
                ok: false,
                error: Some(format!("解析失败：{e}")),
            }),
            Err(_) => Ok(NslookupResult {
                domain: domain.to_string(),
                server: None,
                addresses: Vec::new(),
                rtt_ms: None,
                ok: false,
                error: Some("解析超时".to_string()),
            }),
        }
    }
}

// ---- Windows 数据采集 / 操作 ----

#[cfg(windows)]
pub fn arp_list() -> Result<ArpReport, String> {
    let out = run_hidden("arp", &["-a"], 4000)?;
    let entries = parse_arp(&out);
    let conflicts = detect_arp_conflicts(&entries);
    Ok(ArpReport { entries, conflicts })
}

#[cfg(windows)]
pub fn arp_flush() -> Result<(), String> {
    let out = run_hidden_raw("arp", &["-d", "*"], 4000, None)?;
    if out.success {
        return Ok(());
    }
    let lower = out.text.to_lowercase();
    if lower.contains("提升")
        || lower.contains("拒绝")
        || lower.contains("denied")
        || lower.contains("requires")
        || lower.contains("elevat")
    {
        return Err("清空 ARP 缓存需要管理员权限，请以管理员身份重启 NETVORO".to_string());
    }
    let detail = out.text.trim();
    Err(if detail.is_empty() {
        "清空 ARP 缓存失败（arp -d * 返回非零退出码）".to_string()
    } else {
        format!("清空 ARP 缓存失败：{detail}")
    })
}

#[cfg(windows)]
pub fn route_list() -> Result<RouteReport, String> {
    let out = run_hidden("route", &["print", "-4"], 4000)?;
    let entries = parse_route_print(&out);
    Ok(RouteReport {
        has_default: has_default_route(&entries),
        entries,
    })
}

#[cfg(windows)]
fn process_map() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Ok(out) = run_hidden("tasklist", &["/FO", "CSV", "/NH"], 5000) {
        for line in out.lines() {
            // CSV 行："name","pid","...","...","..."
            let fields: Vec<&str> = line.split("\",\"").collect();
            if fields.len() >= 2 {
                let name = fields[0].trim_start_matches('"').trim();
                let pid_str = fields[1].trim_end_matches('"').trim();
                if let Ok(pid) = pid_str.parse::<u32>() {
                    map.entry(pid).or_insert_with(|| name.to_string());
                }
            }
        }
    }
    map
}

#[cfg(windows)]
pub fn netstat_list(port_filter: Option<u16>, state_filter: Option<String>) -> Result<NetstatReport, String> {
    let out = run_hidden("netstat", &["-ano"], 5000)?;
    let entries = parse_netstat(&out);
    let pmap = process_map();
    let mut filtered: Vec<NetstatEntry> = entries
        .into_iter()
        .filter(|e| {
            if let Some(port) = port_filter {
                let has_port = e.local.ends_with(&format!(":{port}"))
                    || e.foreign.ends_with(&format!(":{port}"));
                if !has_port {
                    return false;
                }
            }
            if let Some(sf) = &state_filter {
                if !sf.is_empty() && e.state != *sf {
                    return false;
                }
            }
            true
        })
        .map(|mut e| {
            e.process = pmap.get(&e.pid).cloned().unwrap_or_else(|| "未知".to_string());
            e
        })
        .collect();
    // 限制条数，避免前端渲染过多
    if filtered.len() > 500 {
        filtered.truncate(500);
    }
    let syn_sent = count_syn_sent(&parse_netstat(&out));
    Ok(NetstatReport {
        entries: filtered,
        syn_sent,
        syn_sent_warn: syn_sent > SYN_SENT_THRESHOLD,
    })
}

#[cfg(windows)]
pub fn kill_process(pid: u32) -> Result<(), String> {
    let pid_s = pid.to_string();
    let out = run_hidden_raw("taskkill", &["/PID", &pid_s, "/F"], 4000, None)?;
    if out.success {
        return Ok(());
    }
    let lower = out.text.to_lowercase();
    let detail = out.text.trim();
    if lower.contains("提升")
        || lower.contains("拒绝")
        || lower.contains("denied")
        || lower.contains("elevat")
    {
        Err(format!("结束进程失败，需要管理员权限：{detail}"))
    } else if detail.is_empty() {
        Err("结束进程失败（taskkill 返回非零退出码）".to_string())
    } else {
        Err(format!("结束进程失败：{detail}"))
    }
}

#[cfg(windows)]
pub fn flush_dns() -> Result<(), String> {
    crate::sys::dns_apply::flush_cache()
}

// 非 Windows stub
#[cfg(not(windows))]
pub fn arp_list() -> Result<ArpReport, String> {
    Err("当前平台不支持（仅 Windows）".to_string())
}
#[cfg(not(windows))]
pub fn arp_flush() -> Result<(), String> {
    Err("当前平台不支持（仅 Windows）".to_string())
}
#[cfg(not(windows))]
pub fn route_list() -> Result<RouteReport, String> {
    Err("当前平台不支持（仅 Windows）".to_string())
}
#[cfg(not(windows))]
pub fn netstat_list(_port: Option<u16>, _state: Option<String>) -> Result<NetstatReport, String> {
    Err("当前平台不支持（仅 Windows）".to_string())
}
#[cfg(not(windows))]
pub fn kill_process(_pid: u32) -> Result<(), String> {
    Err("当前平台不支持（仅 Windows）".to_string())
}
#[cfg(not(windows))]
pub fn flush_dns() -> Result<(), String> {
    Err("当前平台不支持（仅 Windows）".to_string())
}

// ===================== 单测（纯解析逻辑，跨平台运行） =====================

#[cfg(test)]
mod tests {
    use super::*;

    fn arp(ip: &str, mac: &str) -> ArpEntry {
        ArpEntry {
            ip: ip.to_string(),
            mac: mac.to_string(),
            kind: "动态".to_string(),
        }
    }

    #[test]
    fn parse_arp_extracts_entries() {
        let text = "Interface: 192.168.1.10 --- 0xb\n  Internet Address      Physical Address      Type\n  192.168.1.1          3c-46-d8-1a-2b-3c     dynamic\n  192.168.1.255        ff-ff-ff-ff-ff-ff     static\n";
        let entries = parse_arp(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].ip, "192.168.1.1");
        assert_eq!(entries[0].mac, "3c-46-d8-1a-2b-3c");
    }

    #[test]
    fn detect_arp_conflict_finds_same_ip_two_macs() {
        let entries = vec![
            arp("192.168.1.1", "3c-46-d8-1a-2b-3c"),
            arp("192.168.1.1", "00-11-22-33-44-55"),
            arp("192.168.1.2", "aa-bb-cc-dd-ee-ff"),
        ];
        let conflicts = detect_arp_conflicts(&entries);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].ip, "192.168.1.1");
        assert_eq!(conflicts[0].macs.len(), 2);
    }

    #[test]
    fn detect_arp_conflict_duplicate_same_mac_is_not_conflict() {
        let entries = vec![
            arp("192.168.1.1", "3c-46-d8-1a-2b-3c"),
            arp("192.168.1.1", "3c-46-d8-1a-2b-3c"),
        ];
        assert!(detect_arp_conflicts(&entries).is_empty());
    }

    #[test]
    fn route_default_detection() {
        let text = "IPv4 Route Table\n===========================================================================\nActive Routes:\nNetwork Destination        Netmask          Gateway       Interface  Metric\n          0.0.0.0          0.0.0.0      192.168.1.1    192.168.1.10     35\n        127.0.0.0        255.0.0.0         On-link         127.0.0.1    331\n";
        let entries = parse_route_print(text);
        assert!(has_default_route(&entries));
        assert!(entries.iter().any(|e| e.is_default));
    }

    #[test]
    fn route_missing_default() {
        let text = "Active Routes:\nNetwork Destination        Netmask          Gateway       Interface  Metric\n        127.0.0.0        255.0.0.0         On-link         127.0.0.1    331\n";
        let entries = parse_route_print(text);
        assert!(!has_default_route(&entries));
    }

    #[test]
    fn route_parse_handles_chinese_locale_without_english_anchors() {
        // 中文 Windows 的 route print：没有 “Active Routes”，表头也是中文，
        // 解析必须与语言无关，只认前两列 IPv4。
        let text = "IPv4 路由表\n===========================================================================\n活动路由:\n网络目标        网络掩码          网关       接口   跃点数\n          0.0.0.0          0.0.0.0     192.168.31.1   192.168.31.126     25\n        127.0.0.0        255.0.0.0            在链路上         127.0.0.1    331\n";
        let entries = parse_route_print(text);
        assert!(has_default_route(&entries));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].gateway, "192.168.31.1");
    }

    #[cfg(windows)]
    #[test]
    fn decode_oem_gbk_chinese_roundtrip() {
        // “动态” 的 GBK 字节：动 = B6 AF，态 = CC AC
        let gbk = [0xB6u8, 0xAF, 0xCC, 0xAC];
        assert_eq!(decode_oem(&gbk), "动态");
        assert_eq!(decode_oem(b"0.0.0.0"), "0.0.0.0");
        assert_eq!(decode_oem(b""), "");
    }

    #[test]
    fn netstat_counts_syn_sent() {
        let text = "  Proto  Local Address          Foreign Address        State           PID\n  TCP    10.0.0.2:49671         140.82.121.4:443       ESTABLISHED     1234\n  TCP    10.0.0.2:50000         1.2.3.4:80            SYN_SENT        5555\n  TCP    10.0.0.2:50001         1.2.3.4:80            SYN_SENT        5555\n  UDP    0.0.0.0:68             *:*                                    1234\n";
        let entries = parse_netstat(text);
        assert_eq!(entries.len(), 4);
        assert_eq!(count_syn_sent(&entries), 2);
    }

    #[test]
    fn parse_tracert_detects_timeout_hop() {
        let text = "Tracing route to 8.8.8.8 over a maximum of 8 hops:\n\n  1    <1 ms    <1 ms    <1 ms  192.168.1.1\n  2     1 ms    <1 ms    <1 ms  10.0.0.1\n  3     *        *        *     Request timed out.\n  4    10 ms    11 ms    12 ms  8.8.8.8\n";
        let hops = parse_tracert(text);
        assert_eq!(hops.len(), 4);
        assert_eq!(hops[0].hop, 1);
        assert_eq!(hops[0].ip.as_deref(), Some("192.168.1.1"));
        assert_eq!(hops[0].rtts.len(), 3);
        assert!(hops[0].rtts[0].is_some());
        assert!(hops[2].timed_out);
        assert_eq!(first_timed_out_hop(&hops), Some(3));
    }

    #[test]
    fn parse_tracert_chinese_timeout_text_still_works() {
        let text = "  1    <1 ms    <1 ms    <1 ms  192.168.1.1\n  2     *        *        *     请求超时。\n";
        let hops = parse_tracert(text);
        assert_eq!(hops.len(), 2);
        assert!(hops[1].timed_out);
        assert_eq!(first_timed_out_hop(&hops), Some(2));
    }

    #[test]
    fn parse_tracert_handles_chinese_ms_unit() {
        // 中文 Windows 的实际输出使用“毫秒”而不是 “ms”
        let text = "  1    <1 毫秒   <1 毫秒   <1 毫秒 127.0.0.1 \n  2    12 毫秒    11 毫秒    13 毫秒 192.168.1.1\n  3     *         *         *     请求超时。\n";
        let hops = parse_tracert(text);
        assert_eq!(hops.len(), 3);
        assert_eq!(hops[0].ip.as_deref(), Some("127.0.0.1"));
        assert_eq!(hops[0].rtts, vec![Some(1), Some(1), Some(1)]);
        assert_eq!(hops[1].rtts, vec![Some(12), Some(11), Some(13)]);
        assert!(!hops[0].timed_out);
        assert!(hops[2].timed_out);
        assert_eq!(first_timed_out_hop(&hops), Some(3));
    }

    #[test]
    fn is_mac_and_ip_helpers() {
        assert!(is_ipv4("192.168.1.1"));
        assert!(!is_ipv4("192.168.1"));
        assert!(is_mac("3c-46-d8-1a-2b-3c"));
        assert!(is_mac("3c:46:d8:1a:2b:3c"));
        assert!(!is_mac("not-a-mac"));
    }

}
