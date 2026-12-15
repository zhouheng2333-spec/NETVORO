use crate::net::adapter::{self, AdapterInfo};
use crate::net::dns;
use crate::net::probe;
use crate::net::toolbox;
use serde::Serialize;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 分层诊断进度事件
pub const EVENT_DIAG: &str = "diagnose://progress";

const DNS_PROBE_DOMAIN: &str = "www.baidu.com";
/// 公网 TCP 直连探测目标（国内公共 DNS 的 443 端口，通常不会被 ICMP 策略影响）
const PUBLIC_PROBES: [(&str, u16); 2] = [("223.5.5.5", 443), ("119.29.29.29", 443)];

const STEP_DEFS: [(&str, &str); 12] = [
    ("link", "物理链路"),
    ("loopback", "本机回环"),
    ("ip", "IP 配置"),
    ("dhcp", "DHCP 分配"),
    ("gateway", "网关与网段"),
    ("route", "默认路由"),
    ("arp", "ARP 冲突"),
    ("dns_config", "DNS 配置"),
    ("dns_resolve", "DNS 解析"),
    ("internet", "上游连通"),
    ("tracert", "路由跟踪"),
    ("anomy", "异常连接"),
];

pub type Emit = Arc<dyn Fn(DiagnoseProgress) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct DiagnoseStep {
    pub key: String,
    pub label: String,
    /// ok / warn / fail / skip
    pub state: String,
    pub detail: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FixAction {
    /// renew_ip / flush_dns / open_dns / rerun
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RootCause {
    pub code: String,
    pub title: String,
    pub detail: String,
    pub suggestion: String,
    /// ok / warn / error
    pub severity: String,
    pub fixes: Vec<FixAction>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnoseProgress {
    /// running / done / cancelled
    pub phase: String,
    pub steps: Vec<DiagnoseStep>,
    pub completed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnoseReport {
    pub steps: Vec<DiagnoseStep>,
    pub root_cause: RootCause,
    pub evidence: Vec<String>,
    pub adapter_id: Option<String>,
    pub adapter_name: Option<String>,
    pub duration_ms: u64,
    pub cancelled: bool,
    pub ts_ms: u64,
}

fn fix(id: &str, label: &str) -> FixAction {
    FixAction {
        id: id.to_string(),
        label: label.to_string(),
    }
}

fn cause_of(code: &str) -> RootCause {
    let (title, detail, suggestion, severity, fixes): (&str, &str, &str, &str, Vec<FixAction>) =
        match code {
            "NO_ADAPTER" => (
                "未检测到可用网卡",
                "系统没有处于启用状态的以太网或 Wi-Fi 适配器。",
                "在设备管理器中确认网卡未被禁用，或检查 USB/PCIe 网卡是否插好。",
                "error",
                vec![fix("rerun", "重新诊断")],
            ),
            "LINK_DOWN" => (
                "物理链路已断开",
                "网卡已启用，但网线未连接，或无线未关联到任何网络。",
                "插好网线或在系统 Wi-Fi 列表中选择可用的无线网络。",
                "error",
                vec![fix("rerun", "重新诊断")],
            ),
            "NO_IP" => (
                "未获取到 IPv4 地址",
                "网卡已连接，但没有分配到任何 IPv4 地址。",
                "先尝试重新获取 IP；若仍失败，检查路由器 DHCP 是否开启。",
                "error",
                vec![fix("renew_ip", "重新获取 IP"), fix("rerun", "重新诊断")],
            ),
            "DHCP_FAILED" => (
                "未从 DHCP 获取地址（APIPA 自动地址）",
                "网卡已连接，但只拿到 169.254 开头的自动地址，说明 DHCP 请求没有得到响应：常见原因是路由器 DHCP 未开启或地址池耗尽、DHCP 服务器不可达，无线场景也可能是刚连上尚未完成关联。",
                "先点「重新获取 IP」重新续租；仍失败时登录路由器确认 DHCP 服务已开启且地址池未满，有线检查网线与交换机端口，无线断开重连一次。",
                "error",
                vec![fix("renew_ip", "重新获取 IP"), fix("rerun", "重新诊断")],
            ),
            "STATIC_CONFIG_INVALID" => (
                "静态 IP 配置与网关/掩码不匹配",
                "网卡为手工静态配置，但掩码无法容纳网关，或默认网关不在本机 IP 与掩码推导出的网段内，链路因此不通。",
                "按路由器所在网段重新填写：IP 与网关前三段保持一致，掩码填 255.255.255.0（/24），网关填路由器局域网地址；不确定时改回自动获取。",
                "error",
                vec![fix("rerun", "重新诊断")],
            ),
            "BAD_MASK" => (
                "子网掩码异常",
                "当前掩码长度无法容纳默认网关，会导致网关不可达。",
                "把掩码改为与局域网一致的 /24 或路由器下发的值。",
                "error",
                vec![fix("renew_ip", "重新获取 IP"), fix("rerun", "重新诊断")],
            ),
            "NO_GATEWAY" => (
                "未配置默认网关",
                "静态配置下没有填写默认网关，设备只能访问同网段主机。",
                "补全默认网关（通常是路由器的局域网地址）。",
                "error",
                vec![fix("rerun", "重新诊断")],
            ),
            "SUBNET_MISMATCH" => (
                "网关与本机不在同一网段",
                "默认网关不在本机 IP 与掩码推导出的子网内，可能是手工改错了 IP 或掩码。",
                "将 IP 与掩码改回路由器所在网段，或改为自动获取。",
                "error",
                vec![fix("renew_ip", "改为自动获取"), fix("rerun", "重新诊断")],
            ),
            "GATEWAY_UNREACHABLE" => (
                "无法访问网关",
                "网关 ICMP 无响应，公网直连探测也全部失败，链路可能中断，或无线场景存在 AP 隔离。",
                "检查网线/交换机端口指示灯；无线场景确认路由器未开启 AP 隔离，必要时重启路由器。",
                "error",
                vec![fix("rerun", "重新诊断")],
            ),
            "UPSTREAM_BLOCKED" => (
                "上游网络不可达",
                "本机网关可达，但到公网目标的直连探测全部失败，问题在路由器 WAN 口、PPPoE 拨号或运营商链路上，与本机 DNS 配置无关。",
                "登录路由器查看 WAN 口连接状态与 PPPoE 拨号/认证是否成功，重启光猫和路由器；多台设备同样无法上网时联系运营商确认线路。",
                "error",
                vec![fix("rerun", "重新诊断")],
            ),
            "DNS_NOT_CONFIGURED" => (
                "未配置 DNS 服务器",
                "系统没有可用的 DNS 服务器，能连 IP 但无法解析域名。",
                "使用 DNS 优选写入一组低延迟的公共 DNS，并刷新解析缓存。",
                "warn",
                vec![fix("open_dns", "去 DNS 优选"), fix("flush_dns", "刷新 DNS 缓存")],
            ),
            "DNS_UNREACHABLE" => (
                "DNS 服务器不可达",
                "已配置 DNS 服务器，但它的 53 端口没有任何应答，域名解析请求会被直接丢弃。",
                "确认 DNS 地址填写正确且与本机网络互通；家用网络建议改用路由器地址或公共 DNS（223.5.5.5 / 119.29.29.29）。",
                "warn",
                vec![fix("open_dns", "去 DNS 优选"), fix("flush_dns", "刷新 DNS 缓存")],
            ),
            "DNS_BROKEN" | "DNS_RESOLVE_FAILED" => (
                "DNS 解析失败",
                "DNS 服务器可以连通，但查询探测域名超时或返回错误，域名无法解析成地址。",
                "先刷新 DNS 缓存；仍失败时改用更稳定的公共 DNS（223.5.5.5 / 119.29.29.29），并检查安全软件是否劫持了解析。",
                "warn",
                vec![fix("open_dns", "去 DNS 优选"), fix("flush_dns", "刷新 DNS 缓存")],
            ),
            "CANCELLED" => (
                "诊断已取消",
                "本次诊断被手动取消，结论不完整。",
                "需要完整结论时请重新运行诊断。",
                "warn",
                vec![fix("rerun", "重新诊断")],
            ),
            "LOOPBACK_FAIL" => (
                "本机回环自检失败",
                "ping 127.0.0.1 无响应。本机回环不通通常意味着网卡驱动异常或 TCP/IP 协议栈损坏，与外部网络无关。",
                "在设备管理器中卸载并重装网卡驱动；或以管理员身份执行 netsh winsock reset 与 netsh int ip reset，重启后再试。",
                "error",
                vec![fix("rerun", "重新诊断")],
            ),
            "NO_DEFAULT_ROUTE" => (
                "缺少默认路由",
                "路由表中没有 0.0.0.0/0 的默认路由，设备无法把发往外网的数据包交给网关，因此只能访问同网段主机。",
                "以管理员身份执行 route add 0.0.0.0 mask 0.0.0.0 <网关IP> 临时补回；长期建议检查网卡是否被错误配置了静态路由，或重启网卡/路由器重新获取。",
                "error",
                vec![fix("rerun", "重新诊断")],
            ),
            "ARP_CONFLICT" => (
                "检测到 IP 地址冲突",
                "ARP 表中同一 IP 对应了多个不同的 MAC 地址，说明局域网内有另一台设备占用了相同 IP，会导致本机访问该 IP 时通时断。",
                "先在工具箱执行「清空 ARP 缓存（arp -d *）」；仍冲突时登录交换机查看该 IP/MAC 所在端口，定位并修改冲突设备的 IP。",
                "warn",
                vec![fix("open_toolbox", "去工具箱"), fix("rerun", "重新诊断")],
            ),
            "SYN_FLOOD_SUSPECT" => (
                "检测到大量向外发起的连接",
                "netstat 中 SYN_SENT 状态的连接数异常偏多，这通常是本机有程序在频繁向外发起连接，疑似中病毒或被植入恶意程序。",
                "尽快用杀毒软件全盘查杀；在工具箱「网络连接」中查看是哪个进程（PID）发起的连接，必要时结束进程；断网后再处理以防扩散。",
                "warn",
                vec![fix("open_toolbox", "去工具箱"), fix("rerun", "重新诊断")],
            ),
            _ => (
                "网络连接正常",
                "链路、IP 配置、网关、DNS 与上游连通性均正常。",
                "如需更低延迟的解析，可运行 DNS 优选。",
                "ok",
                vec![fix("open_dns", "DNS 优选")],
            ),
        };

    let cause = RootCause {
        code: code.to_string(),
        title: title.to_string(),
        detail: detail.to_string(),
        suggestion: suggestion.to_string(),
        severity: severity.to_string(),
        fixes,
    };
    #[cfg(target_os = "android")]
    let cause = {
        let mut cause = cause;
        cause.fixes.retain(|action| action.id == "rerun");
        match code {
            "DNS_NOT_CONFIGURED" | "DNS_UNREACHABLE" | "DNS_BROKEN" | "DNS_RESOLVE_FAILED" => {
                cause.suggestion = "请在 Android 系统设置中检查当前网络的 DNS/私人 DNS 配置，或切换网络后重试；NETVORO Android 版不会修改系统 DNS。".to_string();
            }
            "NO_IP" | "DHCP_FAILED" | "BAD_MASK" | "SUBNET_MISMATCH" => {
                cause.suggestion = "请在 Android 系统设置中断开并重新连接当前网络，检查路由器 DHCP；应用不提供系统级 DHCP 续租。".to_string();
            }
            "HEALTHY" => {
                cause.suggestion =
                    "当前链路正常；DNS 测速与系统 DNS 修改仅在 Windows 版提供。".to_string();
                cause.fixes.clear();
            }
            _ => {}
        }
        cause
    };
    cause
}

fn emit_progress(emit: &Emit, steps: &[DiagnoseStep], phase: &str) {
    emit(DiagnoseProgress {
        phase: phase.to_string(),
        steps: steps.to_vec(),
        completed: steps.len(),
        total: STEP_DEFS.len(),
    });
}

fn push_step(
    steps: &mut Vec<DiagnoseStep>,
    emit: &Emit,
    key: &str,
    state: &str,
    detail: String,
    elapsed_ms: u64,
) {
    let label = STEP_DEFS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| label.to_string())
        .unwrap_or_default();
    steps.push(DiagnoseStep {
        key: key.to_string(),
        label,
        state: state.to_string(),
        detail,
        elapsed_ms,
    });
    emit_progress(emit, steps, "running");
}

fn fill_skipped(steps: &mut Vec<DiagnoseStep>, emit: &Emit, detail: &str) {
    while steps.len() < STEP_DEFS.len() {
        let (key, label) = STEP_DEFS[steps.len()];
        steps.push(DiagnoseStep {
            key: key.to_string(),
            label: label.to_string(),
            state: "skip".to_string(),
            detail: detail.to_string(),
            elapsed_ms: 0,
        });
    }
    emit_progress(emit, steps, "running");
}

fn finish(
    steps: Vec<DiagnoseStep>,
    emit: &Emit,
    started: Instant,
    target: Option<&AdapterInfo>,
    evidence: Vec<String>,
    code: &str,
    cancelled: bool,
) -> DiagnoseReport {
    emit_progress(emit, &steps, if cancelled { "cancelled" } else { "done" });
    DiagnoseReport {
        steps,
        root_cause: cause_of(code),
        evidence,
        adapter_id: target.map(|a| a.id.clone()),
        adapter_name: target.map(|a| a.name.clone()),
        duration_ms: started.elapsed().as_millis() as u64,
        cancelled,
        ts_ms: now_ms(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn fmt_speed(bps: u64) -> String {
    if bps == 0 {
        return "速率未知".to_string();
    }
    let mbps = bps / 1_000_000;
    if mbps >= 1000 {
        format!("{:.1} Gbps", mbps as f64 / 1000.0)
    } else {
        format!("{mbps} Mbps")
    }
}

fn mask_str(prefix: u8) -> String {
    if prefix == 0 {
        return "0.0.0.0".to_string();
    }
    let bits = u32::MAX << (32 - prefix as u32).min(31);
    [24, 16, 8, 0]
        .map(|shift| ((bits >> shift) & 255).to_string())
        .join(".")
}

fn in_same_subnet(ip: Ipv4Addr, gateway: Ipv4Addr, prefix: u8) -> bool {
    if prefix == 0 || prefix > 32 {
        return false;
    }
    let mask = if prefix == 32 {
        u32::MAX
    } else {
        u32::MAX << (32 - prefix as u32)
    };
    let ip = u32::from_be_bytes(ip.octets());
    let gateway = u32::from_be_bytes(gateway.octets());
    ip & mask == gateway & mask
}

// ---------------- 纯判定逻辑（不依赖网络与 Windows API，便于单测） ----------------

/// 单个公网目标的探测记录
#[derive(Debug, Clone)]
struct PublicProbe {
    target: String,
    result: Result<u64, String>,
}

/// DNS 解析探测结果
#[derive(Debug, Clone, Default)]
enum DnsResolve {
    /// 未执行解析探测
    #[default]
    NotAttempted,
    /// 服务器有响应：Some 为解析到的地址，None 为空答案
    Answered { answer: Option<String> },
    /// 查询失败（超时或错误码）
    Failed(String),
}

/// 各层探测结果快照，由 `run` 填充，`judge` 只读取它
#[derive(Debug, Clone, Default)]
struct ProbeResults {
    /// 网关 ICMP：None 表示未探测
    gateway_ping: Option<Result<u32, String>>,
    /// 公网 TCP 直连探测记录（按尝试顺序）
    public: Vec<PublicProbe>,
    /// 公网 ICMP 补充探测（仅在 TCP 全失败时执行）
    public_icmp: Option<Result<u32, String>>,
    /// 首个 DNS 服务器的 UDP 53 可达性
    dns_udp: Option<Result<u64, String>>,
    /// DNS 解析结果
    dns_resolve: DnsResolve,
    /// 本机回环 127.0.0.1 ICMP：None 表示未探测
    loopback: Option<Result<u32, String>>,
    /// 是否存在 0.0.0.0 默认路由：None 表示未检测
    has_default_route: Option<bool>,
    /// ARP 冲突列表
    arp_conflicts: Vec<toolbox::ArpConflict>,
    /// SYN_SENT 连接数：None 表示未检测
    syn_sent: Option<usize>,
    /// 路由跟踪跳列表
    tracert_hops: Vec<toolbox::TraceHop>,
    /// 首个全部超时的跳号（疑似故障点）
    tracert_fault_hop: Option<u32>,
    /// 外网出口 8.8.8.8 ICMP：None 表示未探测
    public_icmp_8888: Option<Result<u32, String>>,
}

/// 从适配器快照推导出的 IP 事实
#[derive(Debug, Clone, Copy)]
struct IpFacts {
    has_ip: bool,
    /// 适配器只有 169.254/16 自动地址
    all_apipa: bool,
    bad_mask: bool,
    has_gateway: bool,
    subnet_mismatch: bool,
}

fn ip_facts(a: &AdapterInfo) -> IpFacts {
    let has_ip = !a.ipv4.is_empty();
    let all_apipa = has_ip && a.ipv4.iter().all(|e| e.is_apipa);
    let primary = a.primary_v4();
    let bad_mask = primary
        .map(|e| e.prefix_len == 0 || e.prefix_len >= 31)
        .unwrap_or(false);
    let gateway = a.gateways.first().and_then(|s| s.parse::<Ipv4Addr>().ok());
    // 掩码本身非法时不重复计算网段不匹配，避免证据里出现两条互相矛盾的结论
    let subnet_mismatch = match (primary, gateway) {
        (Some(entry), Some(gw)) if !bad_mask => entry
            .address
            .parse::<Ipv4Addr>()
            .map(|ip| !in_same_subnet(ip, gw, entry.prefix_len))
            .unwrap_or(false),
        _ => false,
    };
    IpFacts {
        has_ip,
        all_apipa,
        bad_mask,
        has_gateway: gateway.is_some(),
        subnet_mismatch,
    }
}

/// 判定结果：根因 code + 证据要点
#[derive(Debug, Clone)]
struct Judgment {
    code: String,
    notes: Vec<String>,
}

/// 当基础连通与 DNS 均正常时，浮出 ARP 冲突 / 异常连接这类「亚健康」问题；
/// 无异常则判定为 HEALTHY。
fn finalize_anomalies(probes: &ProbeResults, mut notes: Vec<String>) -> Judgment {
    if !probes.arp_conflicts.is_empty() {
        let list = probes
            .arp_conflicts
            .iter()
            .map(|c| format!("{}（{}）", c.ip, c.macs.join(" / ")))
            .collect::<Vec<_>>()
            .join("；");
        notes.push(format!("ARP 冲突：{list}"));
        return Judgment {
            code: "ARP_CONFLICT".into(),
            notes,
        };
    }
    if let Some(n) = probes.syn_sent {
        if n > toolbox::SYN_SENT_THRESHOLD {
            notes.push(format!(
                "netstat：SYN_SENT 连接 {} 条，超过阈值 {}",
                n,
                toolbox::SYN_SENT_THRESHOLD
            ));
            return Judgment {
                code: "SYN_FLOOD_SUSPECT".into(),
                notes,
            };
        }
    }
    Judgment {
        code: "HEALTHY".into(),
        notes,
    }
}

fn judge(a: &AdapterInfo, probes: &ProbeResults) -> Judgment {
    let facts = ip_facts(a);
    let mut notes = Vec::new();

    if !a.up {
        return Judgment {
            code: "LINK_DOWN".into(),
            notes,
        };
    }

    // 本机回环：链路已起但 127.0.0.1 不通 → 网卡驱动或 TCP/IP 协议栈异常
    if let Some(Err(err)) = &probes.loopback {
        notes.push(format!("本机回环 127.0.0.1：{err}"));
        return Judgment {
            code: "LOOPBACK_FAIL".into(),
            notes,
        };
    }

    // 1. APIPA：只有 169.254/16 地址，说明 DHCP 未响应（静态配置 APIPA 属于配置错误）
    if facts.all_apipa {
        let addresses = a
            .ipv4
            .iter()
            .map(|e| e.address.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        notes.push(format!(
            "IPv4 仅 {addresses}（169.254/16 自动地址），{}",
            if a.dhcp {
                "DHCP 已启用但未收到租约"
            } else {
                "该地址为静态配置，不可用于正常通信"
            }
        ));
        return Judgment {
            code: if a.dhcp {
                "DHCP_FAILED"
            } else {
                "STATIC_CONFIG_INVALID"
            }
            .into(),
            notes,
        };
    }

    if !facts.has_ip {
        return Judgment {
            code: "NO_IP".into(),
            notes,
        };
    }

    // 2. 掩码非法或网关不在网段：静态配置独立成根因，动态获取则提示掩码/网段
    if facts.bad_mask || facts.subnet_mismatch {
        if let Some(entry) = a.primary_v4() {
            let gw = a
                .gateways
                .first()
                .cloned()
                .unwrap_or_else(|| "未配置".into());
            notes.push(format!(
                "地址配置：{}/{}（掩码 {}），默认网关 {gw}",
                entry.address,
                entry.prefix_len,
                mask_str(entry.prefix_len)
            ));
        }
        return Judgment {
            code: if !a.dhcp {
                "STATIC_CONFIG_INVALID"
            } else if facts.bad_mask {
                "BAD_MASK"
            } else {
                "SUBNET_MISMATCH"
            }
            .into(),
            notes,
        };
    }

    if !facts.has_gateway {
        return Judgment {
            code: "NO_GATEWAY".into(),
            notes,
        };
    }

    // 默认路由：有网关但路由表缺 0.0.0.0/0 → 无法把外网流量交给网关
    if probes.has_default_route == Some(false) {
        notes.push("路由表：未发现 0.0.0.0/0 默认路由".into());
        return Judgment {
            code: "NO_DEFAULT_ROUTE".into(),
            notes,
        };
    }

    // 3. 上游连通：网关可达性 + 公网探测结论
    let gateway_ok = matches!(probes.gateway_ping, Some(Ok(_)));
    let mut online: Option<(&str, u64)> = None;
    for probe in &probes.public {
        if let Ok(ms) = probe.result {
            online = Some((probe.target.as_str(), ms));
            break;
        }
    }
    let icmp_ok = matches!(probes.public_icmp, Some(Ok(_)));
    if online.is_none() && !icmp_ok {
        let targets = probes
            .public
            .iter()
            .map(|p| p.target.clone())
            .collect::<Vec<_>>();
        if !targets.is_empty() {
            notes.push(format!("公网探测：{} 全部失败", targets.join(" / ")));
        }
        if let Some(Err(err)) = &probes.public_icmp {
            notes.push(format!("公网 ICMP：{err}"));
        }
        if gateway_ok {
            if let Some(hop) = probes.tracert_fault_hop {
                notes.push(format!(
                    "路由跟踪：第 {hop} 跳起无应答，疑似故障点（第 1 跳通常是网关，第 2 跳通常是运营商）"
                ));
            }
        }
        return Judgment {
            code: if gateway_ok {
                "UPSTREAM_BLOCKED"
            } else {
                "GATEWAY_UNREACHABLE"
            }
            .into(),
            notes,
        };
    }
    if let Some((target, ms)) = online {
        notes.push(format!("公网探测：{target} 可达 · {ms} ms"));
    } else {
        notes.push("公网探测：TCP 直连失败，但 ICMP 可达（可能仅封禁了 443 出站）".into());
    }
    if let Some(Ok(ms)) = probes.public_icmp_8888 {
        notes.push(format!("外网出口 ICMP：8.8.8.8 可达 · {ms} ms"));
    } else if let Some(Err(e)) = &probes.public_icmp_8888 {
        notes.push(format!("外网出口 ICMP：8.8.8.8 不可达（{e}）"));
    }

    // 4. DNS：未配置 / 服务器不可达 / 可连但解析失败
    if a.dns.is_empty() {
        notes.push("DNS：未配置任何服务器".into());
        return Judgment {
            code: "DNS_NOT_CONFIGURED".into(),
            notes,
        };
    }
    match &probes.dns_resolve {
        DnsResolve::Answered {
            answer: Some(answer),
        } => {
            notes.push(format!("DNS 解析：{DNS_PROBE_DOMAIN} → {answer}"));
            finalize_anomalies(probes, notes)
        }
        DnsResolve::Answered { answer: None } => {
            notes.push("DNS 解析：服务器返回空答案，域名可能被拦截".into());
            Judgment {
                code: "DNS_RESOLVE_FAILED".into(),
                notes,
            }
        }
        DnsResolve::Failed(err) => {
            notes.push(format!("DNS 解析失败：{err}"));
            // UDP 53 都连不上才算服务器不可达，否则是解析层面失败
            let unreachable = !matches!(probes.dns_udp, Some(Ok(_)));
            notes.push(if unreachable {
                "DNS 服务器 53 端口无应答，判定为服务器不可达".into()
            } else {
                "DNS 服务器可连通，但解析请求失败".into()
            });
            Judgment {
                code: if unreachable {
                    "DNS_UNREACHABLE"
                } else {
                    "DNS_RESOLVE_FAILED"
                }
                .into(),
                notes,
            }
        }
        DnsResolve::NotAttempted => Judgment {
            code: "DNS_RESOLVE_FAILED".into(),
            notes,
        },
    }
}

fn is_physical(a: &AdapterInfo) -> bool {
    a.kind == "ethernet" || a.kind == "wifi"
}

fn target_score(a: &AdapterInfo) -> i32 {
    let mut score = 0;
    if is_physical(a) {
        score += 4;
    }
    if a.kind == "ethernet" {
        score += 2;
    }
    if a.ipv4.iter().any(|e| !e.is_apipa) {
        score += 4;
    }
    if !a.gateways.is_empty() {
        score += 2;
    }
    if !a.dns.is_empty() {
        score += 1;
    }
    score
}

/// 选择诊断目标：显式指定优先；否则优先物理网卡。
/// 物理网卡都拿不到有效地址时，仍选「已连接但只有 APIPA」的那块，
/// 避免被其它虚拟/隧道网卡上的地址掩盖成「一切正常」。
fn pick_target(adapters: &[AdapterInfo], id: Option<&str>) -> Option<AdapterInfo> {
    if let Some(id) = id {
        if let Some(hit) = adapters.iter().find(|a| a.id == id) {
            return Some(hit.clone());
        }
    }

    let usable: Vec<&AdapterInfo> = adapters
        .iter()
        .filter(|a| a.up && a.kind != "tunnel" && a.kind != "loopback")
        .collect();

    // 1. 已连接且拿到有效 IPv4 的物理网卡
    if let Some(a) = usable
        .iter()
        .copied()
        .filter(|a| is_physical(a) && a.ipv4.iter().any(|e| !e.is_apipa))
        .max_by_key(|a| target_score(a))
    {
        return Some(a.clone());
    }
    // 2. 已连接但只有 APIPA 的物理网卡（DHCP 失败必须被看见）
    if let Some(a) = usable
        .iter()
        .copied()
        .filter(|a| is_physical(a) && !a.ipv4.is_empty())
        .max_by_key(|a| target_score(a))
    {
        return Some(a.clone());
    }
    // 3. 其它已连接适配器
    if let Some(a) = usable.iter().copied().max_by_key(|a| target_score(a)) {
        return Some(a.clone());
    }
    // 4. 没有已连接适配器时退回物理网卡，便于报「链路断开」而不是「未检测到网卡」
    adapters
        .iter()
        .filter(|a| is_physical(a))
        .max_by_key(|a| target_score(a))
        .cloned()
}

/// 对 DNS 服务器做 UDP 53 可达性探测：只要收到该服务器发回的报文即视为可达，
/// 不关心应答内容（NXDOMAIN 等错误码同样说明服务器在线）。
async fn dns_udp_probe(server: Ipv4Addr, timeout_ms: u64) -> Result<u64, String> {
    let socket = tokio::net::UdpSocket::bind(("0.0.0.0", 0))
        .await
        .map_err(|e| format!("bind 失败: {e}"))?;
    let mut packet = Vec::with_capacity(32);
    packet.extend_from_slice(&0x4e50u16.to_be_bytes()); // 固定事务 ID，仅探测用
    packet.extend_from_slice(&0x0100u16.to_be_bytes()); // RD = 1
    packet.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    packet.extend_from_slice(&[0u8; 6]);
    for label in DNS_PROBE_DOMAIN.split('.') {
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&1u16.to_be_bytes()); // A
    packet.extend_from_slice(&1u16.to_be_bytes()); // IN

    let target = SocketAddr::new(IpAddr::V4(server), 53);
    let started = Instant::now();
    socket
        .send_to(&packet, target)
        .await
        .map_err(|e| format!("发送失败: {e}"))?;
    let mut buf = [0u8; 512];
    match tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        socket.recv_from(&mut buf),
    )
    .await
    {
        Ok(Ok((n, from))) => {
            if from.ip() != IpAddr::V4(server) {
                return Err("应答来源不匹配".to_string());
            }
            if n < 12 {
                return Err("应答过短".to_string());
            }
            Ok(started.elapsed().as_millis() as u64)
        }
        Ok(Err(e)) => Err(format!("接收失败: {e}")),
        Err(_) => Err("UDP 53 无响应".to_string()),
    }
}

/// 执行分层诊断：链路 → IP → DHCP → 网关 → DNS 配置 → DNS 解析 → 上游连通
pub async fn run(
    adapter_id: Option<String>,
    cancel: Arc<AtomicBool>,
    emit: Emit,
) -> DiagnoseReport {
    let started = Instant::now();
    let mut steps: Vec<DiagnoseStep> = Vec::new();
    let mut evidence: Vec<String> = Vec::new();
    let mut probes = ProbeResults::default();

    let adapters = adapter::list_adapters().unwrap_or_default();
    let target = pick_target(&adapters, adapter_id.as_deref());

    // ---- 1. 物理链路 ----
    let t = Instant::now();
    match &target {
        None => {
            push_step(
                &mut steps,
                &emit,
                "link",
                "fail",
                "未检测到启用的以太网或 Wi-Fi 网卡".to_string(),
                0,
            );
            fill_skipped(&mut steps, &emit, "链路未就绪，未执行");
            return finish(steps, &emit, started, None, evidence, "NO_ADAPTER", false);
        }
        Some(a) if !a.up => {
            push_step(
                &mut steps,
                &emit,
                "link",
                "fail",
                format!("{} 已启用，但未连接任何网络", a.name),
                t.elapsed().as_millis() as u64,
            );
            fill_skipped(&mut steps, &emit, "链路未就绪，未执行");
            return finish(
                steps,
                &emit,
                started,
                target.as_ref(),
                evidence,
                "LINK_DOWN",
                false,
            );
        }
        Some(a) => {
            let kind = if a.kind == "wifi" {
                "Wi-Fi"
            } else {
                "以太网"
            };
            let label = if a.name == kind {
                a.name.clone()
            } else {
                format!("{}（{}）", a.name, kind)
            };
            let detail = match &a.wifi {
                Some(w) => format!("{} 已连接 · {} · 信号 {}%", label, w.ssid, w.signal),
                None => format!("{} 已连接 · {}", label, fmt_speed(a.link_speed_bps)),
            };
            evidence.push(format!("链路：{detail}"));
            push_step(
                &mut steps,
                &emit,
                "link",
                "ok",
                detail,
                t.elapsed().as_millis() as u64,
            );
        }
    }
    let a = target.as_ref().expect("链路检查通过后必定存在适配器");

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 本机回环 ----
    let t = Instant::now();
    match tokio::task::spawn_blocking(toolbox::check_loopback).await {
        Ok(Ok(ms)) => {
            probes.loopback = Some(Ok(ms));
            evidence.push(format!("本机回环：127.0.0.1 可达 · {ms} ms"));
            push_step(
                &mut steps,
                &emit,
                "loopback",
                "ok",
                format!("127.0.0.1 可达 · {ms} ms"),
                t.elapsed().as_millis() as u64,
            );
        }
        Ok(Err(e)) if e == "skip" => {
            push_step(
                &mut steps,
                &emit,
                "loopback",
                "skip",
                "仅 Windows 支持".to_string(),
                0,
            );
        }
        Ok(Err(e)) => {
            probes.loopback = Some(Err(e.clone()));
            evidence.push(format!("本机回环：127.0.0.1 不可达（{e}）"));
            push_step(
                &mut steps,
                &emit,
                "loopback",
                "fail",
                format!("127.0.0.1 无响应：{e}"),
                t.elapsed().as_millis() as u64,
            );
            fill_skipped(&mut steps, &emit, "本机回环失败，后续步骤跳过");
            return finish(steps, &emit, started, Some(a), evidence, "LOOPBACK_FAIL", false);
        }
        Err(_) => {
            push_step(
                &mut steps,
                &emit,
                "loopback",
                "warn",
                "本机回环探测线程异常".to_string(),
                0,
            );
        }
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 2. IP 配置 ----
    let facts = ip_facts(a);
    let primary = a.primary_v4().cloned();
    let gateway = a.gateways.first().and_then(|s| s.parse::<Ipv4Addr>().ok());
    let t = Instant::now();
    match &primary {
        None => {
            push_step(
                &mut steps,
                &emit,
                "ip",
                "fail",
                "未获取到 IPv4 地址".to_string(),
                t.elapsed().as_millis() as u64,
            );
        }
        Some(entry) if facts.all_apipa => {
            let detail = format!(
                "仅获得 {}（169.254/16 自动地址），未从 DHCP 获取有效 IP",
                entry.address
            );
            evidence.push(format!(
                "IPv4：{}/{} · 掩码 {} · APIPA 自动地址",
                entry.address,
                entry.prefix_len,
                mask_str(entry.prefix_len)
            ));
            push_step(
                &mut steps,
                &emit,
                "ip",
                "fail",
                detail,
                t.elapsed().as_millis() as u64,
            );
        }
        Some(entry) if facts.bad_mask => {
            let detail = format!(
                "{}/{} · 掩码 {} 非法，无法容纳默认网关",
                entry.address,
                entry.prefix_len,
                mask_str(entry.prefix_len)
            );
            evidence.push(format!(
                "IPv4：{}/{} · 掩码 {} · 掩码异常",
                entry.address,
                entry.prefix_len,
                mask_str(entry.prefix_len)
            ));
            // 静态配置属于配置错误，动态获取则先警告并继续探测
            let state = if a.dhcp { "warn" } else { "fail" };
            push_step(
                &mut steps,
                &emit,
                "ip",
                state,
                detail,
                t.elapsed().as_millis() as u64,
            );
        }
        Some(entry) => {
            evidence.push(format!(
                "IPv4：{}/{} · 掩码 {}",
                entry.address,
                entry.prefix_len,
                mask_str(entry.prefix_len)
            ));
            push_step(
                &mut steps,
                &emit,
                "ip",
                "ok",
                format!("{}/{}", entry.address, entry.prefix_len),
                t.elapsed().as_millis() as u64,
            );
        }
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 3. DHCP 分配 ----
    let t = Instant::now();
    if !a.dhcp {
        evidence.push("地址来源：静态配置".to_string());
        push_step(
            &mut steps,
            &emit,
            "dhcp",
            "skip",
            "静态 IP 配置，不依赖 DHCP".to_string(),
            0,
        );
    } else if facts.all_apipa {
        push_step(
            &mut steps,
            &emit,
            "dhcp",
            "fail",
            "DHCP 已启用，但没有获得租约（地址为 169.254 自动地址）".to_string(),
            t.elapsed().as_millis() as u64,
        );
    } else if !facts.has_ip {
        push_step(
            &mut steps,
            &emit,
            "dhcp",
            "fail",
            "DHCP 已启用，但没有获得租约".to_string(),
            t.elapsed().as_millis() as u64,
        );
    } else {
        let detail = if !facts.has_gateway {
            "已获取地址，但未收到默认网关".to_string()
        } else {
            "已从 DHCP 服务器获取地址与网关".to_string()
        };
        push_step(
            &mut steps,
            &emit,
            "dhcp",
            if facts.has_gateway { "ok" } else { "warn" },
            detail,
            t.elapsed().as_millis() as u64,
        );
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 4. 网关与网段 ----
    let t = Instant::now();

    if !facts.has_ip || facts.all_apipa {
        push_step(
            &mut steps,
            &emit,
            "gateway",
            "skip",
            "IP 配置异常，跳过网关探测".to_string(),
            0,
        );
    } else {
        match (primary.as_ref(), gateway) {
            (_, None) => {
                push_step(
                    &mut steps,
                    &emit,
                    "gateway",
                    "fail",
                    "未配置默认网关".to_string(),
                    t.elapsed().as_millis() as u64,
                );
            }
            (Some(entry), Some(gw)) if facts.bad_mask || facts.subnet_mismatch => {
                let detail = if facts.bad_mask {
                    format!(
                        "{}/{} 掩码 {} 异常，网关 {gw} 不在可容纳的网段内",
                        entry.address,
                        entry.prefix_len,
                        mask_str(entry.prefix_len)
                    )
                } else {
                    format!(
                        "网关 {gw} 与 {}/{} 不在同一子网",
                        entry.address, entry.prefix_len
                    )
                };
                evidence.push(detail.clone());
                push_step(
                    &mut steps,
                    &emit,
                    "gateway",
                    "fail",
                    detail,
                    t.elapsed().as_millis() as u64,
                );
            }
            (Some(_), Some(gw)) => {
                let probe = tokio::task::spawn_blocking(move || probe::icmp_ping(gw, 900)).await;
                match probe {
                    Ok(Ok(ms)) => {
                        probes.gateway_ping = Some(Ok(ms));
                        let detail = format!("网关 {gw} 可达 · {ms} ms");
                        evidence.push(detail.clone());
                        push_step(
                            &mut steps,
                            &emit,
                            "gateway",
                            "ok",
                            detail,
                            t.elapsed().as_millis() as u64,
                        );
                    }
                    Ok(Err(err)) => {
                        probes.gateway_ping = Some(Err(err.clone()));
                        let detail =
                            format!("网关 {gw} 未响应 ICMP（{err}），可能被防火墙或 AP 隔离拦截");
                        evidence.push(detail.clone());
                        push_step(
                            &mut steps,
                            &emit,
                            "gateway",
                            "warn",
                            detail,
                            t.elapsed().as_millis() as u64,
                        );
                    }
                    Err(e) => {
                        probes.gateway_ping = Some(Err(format!("探测线程异常: {e}")));
                        push_step(
                            &mut steps,
                            &emit,
                            "gateway",
                            "warn",
                            "网关探测线程异常，继续检查上游".to_string(),
                            t.elapsed().as_millis() as u64,
                        );
                    }
                }
            }
            (None, Some(_)) => {
                push_step(
                    &mut steps,
                    &emit,
                    "gateway",
                    "skip",
                    "没有可用的 IPv4 地址".to_string(),
                    0,
                );
            }
        }
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 默认路由 ----
    let t = Instant::now();
    match tokio::task::spawn_blocking(toolbox::check_default_route).await {
        Ok(Ok(true)) => {
            probes.has_default_route = Some(true);
            evidence.push("路由表：存在 0.0.0.0/0 默认路由".to_string());
            push_step(
                &mut steps,
                &emit,
                "route",
                "ok",
                "存在 0.0.0.0/0 默认路由".to_string(),
                t.elapsed().as_millis() as u64,
            );
        }
        Ok(Ok(false)) => {
            probes.has_default_route = Some(false);
            evidence.push("路由表：未发现 0.0.0.0/0 默认路由".to_string());
            push_step(
                &mut steps,
                &emit,
                "route",
                "fail",
                "缺少 0.0.0.0/0 默认路由".to_string(),
                t.elapsed().as_millis() as u64,
            );
        }
        Ok(Err(e)) if e == "skip" => {
            push_step(
                &mut steps,
                &emit,
                "route",
                "skip",
                "仅 Windows 支持".to_string(),
                0,
            );
        }
        Ok(Err(e)) => {
            push_step(
                &mut steps,
                &emit,
                "route",
                "warn",
                format!("读取路由表失败：{e}"),
                0,
            );
        }
        Err(_) => {
            push_step(
                &mut steps,
                &emit,
                "route",
                "warn",
                "读取路由表线程异常".to_string(),
                0,
            );
        }
    }

    // ---- ARP 冲突 ----
    let t = Instant::now();
    match tokio::task::spawn_blocking(toolbox::check_arp_conflicts).await {
        Ok(Ok(conflicts)) => {
            let n = conflicts.len();
            probes.arp_conflicts = conflicts.clone();
            if conflicts.is_empty() {
                evidence.push("ARP：未发现同一 IP 对应多个 MAC 的冲突".to_string());
                push_step(
                    &mut steps,
                    &emit,
                    "arp",
                    "ok",
                    "未发现 IP 冲突".to_string(),
                    t.elapsed().as_millis() as u64,
                );
            } else {
                let list = conflicts
                    .iter()
                    .map(|c| format!("{}（{}）", c.ip, c.macs.join(" / ")))
                    .collect::<Vec<_>>()
                    .join("；");
                evidence.push(format!("ARP 冲突：{list}"));
                push_step(
                    &mut steps,
                    &emit,
                    "arp",
                    "warn",
                    format!("发现 {n} 处 IP 冲突：{list}"),
                    t.elapsed().as_millis() as u64,
                );
            }
        }
        Ok(Err(e)) if e == "skip" => {
            push_step(
                &mut steps,
                &emit,
                "arp",
                "skip",
                "仅 Windows 支持".to_string(),
                0,
            );
        }
        Ok(Err(e)) => {
            push_step(
                &mut steps,
                &emit,
                "arp",
                "warn",
                format!("读取 ARP 表失败：{e}"),
                0,
            );
        }
        Err(_) => {
            push_step(
                &mut steps,
                &emit,
                "arp",
                "warn",
                "读取 ARP 表线程异常".to_string(),
                0,
            );
        }
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 5. DNS 配置 ----
    let dns_servers = a.dns.clone();
    let dns_missing = dns_servers.is_empty();
    if dns_missing {
        push_step(
            &mut steps,
            &emit,
            "dns_config",
            "fail",
            "系统未配置任何 DNS 服务器".to_string(),
            0,
        );
    } else {
        let source = if a.dns_static {
            "手动配置"
        } else {
            "DHCP 下发"
        };
        let detail = format!("{}（{source}）", dns_servers.join(" / "));
        evidence.push(format!("DNS：{detail}"));
        push_step(&mut steps, &emit, "dns_config", "ok", detail, 0);
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 6. DNS 解析 ----
    let t = Instant::now();
    let server = a.dns.first().and_then(|s| s.parse::<Ipv4Addr>().ok());
    match server {
        None if a.dns.is_empty() => push_step(
            &mut steps,
            &emit,
            "dns_resolve",
            "skip",
            "未配置 DNS 服务器，跳过解析测试".to_string(),
            0,
        ),
        None => push_step(
            &mut steps,
            &emit,
            "dns_resolve",
            "fail",
            "DNS 地址格式不合法".to_string(),
            t.elapsed().as_millis() as u64,
        ),
        Some(server) => {
            let query = tokio::time::timeout(
                Duration::from_millis(2200),
                dns::query_once(server, DNS_PROBE_DOMAIN, 1500),
            )
            .await;
            match query {
                Ok(Ok((rtt, Some(answer)))) => {
                    probes.dns_resolve = DnsResolve::Answered {
                        answer: Some(answer.clone()),
                    };
                    let detail = format!("{DNS_PROBE_DOMAIN} → {answer} · {rtt:.0} ms（{server}）");
                    evidence.push(detail.clone());
                    push_step(
                        &mut steps,
                        &emit,
                        "dns_resolve",
                        "ok",
                        detail,
                        t.elapsed().as_millis() as u64,
                    );
                }
                Ok(Ok((_, None))) => {
                    probes.dns_resolve = DnsResolve::Answered { answer: None };
                    let detail = format!("{server} 返回空答案，域名可能被拦截");
                    evidence.push(detail.clone());
                    push_step(
                        &mut steps,
                        &emit,
                        "dns_resolve",
                        "warn",
                        detail,
                        t.elapsed().as_millis() as u64,
                    );
                }
                Ok(Err(err)) => {
                    probes.dns_resolve = DnsResolve::Failed(err.clone());
                    // 解析失败后再探测 UDP 53，区分「服务器不可达」与「可连但解析失败」
                    let udp = dns_udp_probe(server, 800).await;
                    let unreachable = udp.is_err();
                    probes.dns_udp = Some(udp);
                    let detail = if unreachable {
                        format!("DNS 服务器 {server} 的 53 端口无应答（不可达）")
                    } else {
                        format!("{server} 可连通，但查询失败：{err}")
                    };
                    evidence.push(detail.clone());
                    push_step(
                        &mut steps,
                        &emit,
                        "dns_resolve",
                        "fail",
                        detail,
                        t.elapsed().as_millis() as u64,
                    );
                }
                Err(_) => {
                    probes.dns_resolve = DnsResolve::Failed("timeout".to_string());
                    let udp = dns_udp_probe(server, 800).await;
                    let unreachable = udp.is_err();
                    probes.dns_udp = Some(udp);
                    let detail = if unreachable {
                        format!("DNS 服务器 {server} 的 53 端口无应答（不可达）")
                    } else {
                        format!("{server} 可连通，但查询超时")
                    };
                    evidence.push(detail.clone());
                    push_step(
                        &mut steps,
                        &emit,
                        "dns_resolve",
                        "fail",
                        detail,
                        t.elapsed().as_millis() as u64,
                    );
                }
            }
        }
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 7. 上游连通 ----
    let t = Instant::now();
    for (ip, port) in PUBLIC_PROBES {
        let endpoint = format!("{ip}:{port}");
        let addr = match endpoint.parse::<SocketAddr>() {
            Ok(addr) => addr,
            Err(_) => continue,
        };
        let result = probe::tcp_probe(addr, 1200).await;
        let ok = result.is_ok();
        probes.public.push(PublicProbe {
            target: endpoint,
            result,
        });
        if ok {
            break;
        }
    }
    // 外网出口 ICMP 探测：8.8.8.8（与 TCP 探测互补，作为外网出口证据）
    match tokio::task::spawn_blocking(toolbox::ping_public).await {
        Ok(Ok(ms)) => probes.public_icmp_8888 = Some(Ok(ms)),
        Ok(Err(e)) => probes.public_icmp_8888 = Some(Err(e)),
        Err(_) => probes.public_icmp_8888 = Some(Err("探测线程异常".to_string())),
    }
    match probes.public.iter().find(|p| p.result.is_ok()) {
        Some(hit) => {
            let ms = hit.result.as_ref().map(|v| *v).unwrap_or(0);
            let detail = format!("公网 TCP 可达 · {} · {ms} ms", hit.target);
            evidence.push(detail.clone());
            push_step(
                &mut steps,
                &emit,
                "internet",
                "ok",
                detail,
                t.elapsed().as_millis() as u64,
            );
        }
        None => {
            // TCP 全失败时补一次 ICMP，用于区分「链路不通」与「仅 443 出站被拦」
            let mut icmp_note = String::new();
            if let Ok(ip) = PUBLIC_PROBES[0].0.parse::<Ipv4Addr>() {
                let icmp = tokio::task::spawn_blocking(move || probe::icmp_ping(ip, 600)).await;
                match icmp {
                    Ok(Ok(ms)) => {
                        probes.public_icmp = Some(Ok(ms));
                        icmp_note = format!("；ICMP {} 可达 {ms} ms", PUBLIC_PROBES[0].0);
                    }
                    Ok(Err(err)) => {
                        probes.public_icmp = Some(Err(err.clone()));
                        icmp_note = format!("；ICMP {} 无响应（{err}）", PUBLIC_PROBES[0].0);
                    }
                    Err(_) => {
                        icmp_note = "；ICMP 探测线程异常".to_string();
                    }
                }
            }
            let targets = probes
                .public
                .iter()
                .map(|p| p.target.as_str())
                .collect::<Vec<_>>()
                .join(" / ");
            let state = if matches!(probes.public_icmp, Some(Ok(_))) {
                "warn"
            } else {
                "fail"
            };
            let detail = format!("公网 TCP 直连失败：{targets}{icmp_note}");
            evidence.push(detail.clone());
            push_step(
                &mut steps,
                &emit,
                "internet",
                state,
                detail,
                t.elapsed().as_millis() as u64,
            );
        }
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    // ---- 路由跟踪（定位故障点） ----
    let t = Instant::now();
    match tokio::task::spawn_blocking(|| toolbox::run_tracert("8.8.8.8", 8, 800)).await {
        Ok(Ok(hops)) => {
            let fault = toolbox::first_timed_out_hop(&hops);
            probes.tracert_fault_hop = fault;
            probes.tracert_hops = hops;
            let reached = probes.tracert_hops.iter().filter(|h| h.ip.is_some()).count();
            let detail = match fault {
                Some(h) => format!("跟踪 {reached} 跳，第 {h} 跳起无应答，疑似故障点"),
                None => format!("跟踪 {reached} 跳，未发现全超时跳"),
            };
            evidence.push(format!("路由跟踪：{detail}"));
            push_step(
                &mut steps,
                &emit,
                "tracert",
                if fault.is_some() { "warn" } else { "ok" },
                detail,
                t.elapsed().as_millis() as u64,
            );
        }
        Ok(Err(e)) if e == "skip" => {
            push_step(
                &mut steps,
                &emit,
                "tracert",
                "skip",
                "仅 Windows 支持".to_string(),
                0,
            );
        }
        Ok(Err(e)) => {
            push_step(
                &mut steps,
                &emit,
                "tracert",
                "warn",
                format!("路由跟踪失败：{e}"),
                t.elapsed().as_millis() as u64,
            );
        }
        Err(_) => {
            push_step(
                &mut steps,
                &emit,
                "tracert",
                "warn",
                "路由跟踪线程异常".to_string(),
                0,
            );
        }
    }

    // ---- 异常连接（SYN_SENT） ----
    let t = Instant::now();
    match tokio::task::spawn_blocking(toolbox::count_syn_sent_live).await {
        Ok(Ok(n)) => {
            probes.syn_sent = Some(n);
            let warn = n > toolbox::SYN_SENT_THRESHOLD;
            let detail = if warn {
                format!(
                    "SYN_SENT 连接 {n} 条，超过阈值 {}，疑似异常",
                    toolbox::SYN_SENT_THRESHOLD
                )
            } else {
                format!("SYN_SENT 连接 {n} 条，在正常范围内")
            };
            evidence.push(format!("netstat：{detail}"));
            push_step(
                &mut steps,
                &emit,
                "anomy",
                if warn { "warn" } else { "ok" },
                detail,
                t.elapsed().as_millis() as u64,
            );
        }
        Ok(Err(e)) if e == "skip" => {
            push_step(
                &mut steps,
                &emit,
                "anomy",
                "skip",
                "仅 Windows 支持".to_string(),
                0,
            );
        }
        Ok(Err(e)) => {
            push_step(
                &mut steps,
                &emit,
                "anomy",
                "warn",
                format!("读取连接表失败：{e}"),
                t.elapsed().as_millis() as u64,
            );
        }
        Err(_) => {
            push_step(
                &mut steps,
                &emit,
                "anomy",
                "warn",
                "读取连接表线程异常".to_string(),
                0,
            );
        }
    }

    if cancel.load(Ordering::SeqCst) {
        fill_skipped(&mut steps, &emit, "已取消");
        return finish(steps, &emit, started, Some(a), evidence, "CANCELLED", true);
    }

    let Judgment { code, notes } = judge(a, &probes);
    evidence.extend(notes);

    finish(steps, &emit, started, Some(a), evidence, &code, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::adapter::Ipv4Entry;

    fn adapter(kind: &str, name: &str, up: bool, dhcp: bool) -> AdapterInfo {
        AdapterInfo {
            id: format!("{name}-id"),
            name: name.to_string(),
            description: name.to_string(),
            kind: kind.to_string(),
            if_index: 1,
            up,
            dhcp,
            ipv4: Vec::new(),
            gateways: Vec::new(),
            dns: Vec::new(),
            dns_static: !dhcp,
            link_speed_bps: 1_000_000_000,
            mac: String::new(),
            wifi: None,
        }
    }

    fn with_v4(mut a: AdapterInfo, address: &str, prefix_len: u8, is_apipa: bool) -> AdapterInfo {
        a.ipv4.push(Ipv4Entry {
            address: address.to_string(),
            prefix_len,
            is_apipa,
        });
        a
    }

    fn with_gateway(mut a: AdapterInfo, gateway: &str) -> AdapterInfo {
        a.gateways.push(gateway.to_string());
        a
    }

    fn with_dns(mut a: AdapterInfo, servers: &[&str]) -> AdapterInfo {
        a.dns = servers.iter().map(|s| s.to_string()).collect();
        a
    }

    /// 正常联网的以太网适配器：192.168.1.10/24 + 网关 + 公共 DNS
    fn healthy_adapter() -> AdapterInfo {
        with_dns(
            with_gateway(
                with_v4(
                    adapter("ethernet", "以太网", true, true),
                    "192.168.1.10",
                    24,
                    false,
                ),
                "192.168.1.1",
            ),
            &["223.5.5.5"],
        )
    }

    /// 全部探测正常的快照
    fn probes_ok() -> ProbeResults {
        ProbeResults {
            gateway_ping: Some(Ok(1)),
            public: vec![PublicProbe {
                target: "223.5.5.5:443".to_string(),
                result: Ok(12),
            }],
            public_icmp: None,
            dns_udp: Some(Ok(3)),
            dns_resolve: DnsResolve::Answered {
                answer: Some("110.242.68.66".to_string()),
            },
            ..Default::default()
        }
    }

    #[test]
    fn healthy_network_has_no_root_cause() {
        let judgment = judge(&healthy_adapter(), &probes_ok());
        assert_eq!(judgment.code, "HEALTHY");
        assert_eq!(cause_of(&judgment.code).severity, "ok");
        assert_eq!(cause_of("HEALTHY").fixes[0].id, "open_dns");
    }

    #[test]
    fn apipa_only_adapter_is_dhcp_failure() {
        let a = with_v4(
            adapter("wifi", "WLAN", true, true),
            "169.254.23.7",
            16,
            true,
        );
        let probes = ProbeResults {
            gateway_ping: Some(Err("ICMP 无响应".to_string())),
            ..Default::default()
        };
        let judgment = judge(&a, &probes);
        assert_eq!(judgment.code, "DHCP_FAILED");
        let cause = cause_of(&judgment.code);
        assert_eq!(cause.severity, "error");
        assert!(cause.detail.contains("169.254"));
        assert!(cause.detail.contains("DHCP"));
        assert!(cause.fixes.iter().any(|f| f.id == "renew_ip"));
        assert!(judgment.notes.iter().any(|n| n.contains("169.254")));
    }

    #[test]
    fn apipa_physical_adapter_is_not_masked_by_other_adapter() {
        // 已连接但只有 APIPA 的 Wi-Fi + 另一块拿到地址的虚拟网卡
        let apipa = with_v4(adapter("wifi", "WLAN", true, true), "169.254.8.8", 16, true);
        let other = with_dns(
            with_gateway(
                with_v4(
                    adapter("other", "虚拟网卡", true, true),
                    "10.8.0.2",
                    24,
                    false,
                ),
                "10.8.0.1",
            ),
            &["10.8.0.1"],
        );
        let picked = pick_target(&[other, apipa.clone()], None).expect("应选出诊断目标");
        assert_eq!(picked.id, apipa.id);
        assert_eq!(judge(&picked, &ProbeResults::default()).code, "DHCP_FAILED");
    }

    #[test]
    fn static_ip_out_of_subnet_is_invalid() {
        let a = with_dns(
            with_gateway(
                with_v4(
                    adapter("ethernet", "以太网", true, false),
                    "192.168.1.10",
                    24,
                    false,
                ),
                "10.0.0.1",
            ),
            &["223.5.5.5"],
        );
        let judgment = judge(&a, &ProbeResults::default());
        assert_eq!(judgment.code, "STATIC_CONFIG_INVALID");
        let cause = cause_of(&judgment.code);
        assert_eq!(cause.severity, "error");
        assert!(cause.detail.contains("静态"));
        assert!(cause.suggestion.contains("掩码"));
        // 证据能看出具体 IP/掩码/网关
        assert!(judgment.notes.iter().any(|n| n.contains("10.0.0.1")));
    }

    #[test]
    fn static_ip_bad_mask_is_invalid() {
        let a = with_gateway(
            with_v4(
                adapter("ethernet", "以太网", true, false),
                "192.168.1.10",
                32,
                false,
            ),
            "192.168.1.1",
        );
        assert_eq!(
            judge(&a, &ProbeResults::default()).code,
            "STATIC_CONFIG_INVALID"
        );

        // /24 静态配置同网段，不应判成配置错误
        let ok = with_gateway(
            with_v4(
                adapter("ethernet", "以太网", true, false),
                "192.168.1.10",
                24,
                false,
            ),
            "192.168.1.1",
        );
        assert_ne!(
            judge(&ok, &ProbeResults::default()).code,
            "STATIC_CONFIG_INVALID"
        );
    }

    #[test]
    fn dns_not_configured() {
        let a = with_gateway(
            with_v4(
                adapter("ethernet", "以太网", true, true),
                "192.168.1.10",
                24,
                false,
            ),
            "192.168.1.1",
        );
        let judgment = judge(&a, &probes_ok());
        assert_eq!(judgment.code, "DNS_NOT_CONFIGURED");
        let cause = cause_of(&judgment.code);
        assert!(cause.suggestion.contains("公共 DNS"));
        assert!(cause.fixes.iter().any(|f| f.id == "open_dns"));
    }

    #[test]
    fn dns_server_unreachable() {
        let a = with_dns(healthy_adapter(), &["192.168.1.53"]);
        let probes = ProbeResults {
            dns_udp: Some(Err("UDP 53 无响应".to_string())),
            dns_resolve: DnsResolve::Failed("timeout".to_string()),
            ..probes_ok()
        };
        let judgment = judge(&a, &probes);
        assert_eq!(judgment.code, "DNS_UNREACHABLE");
        let cause = cause_of(&judgment.code);
        assert!(cause.detail.contains("53"));
        assert!(judgment.notes.iter().any(|n| n.contains("不可达")));
    }

    #[test]
    fn dns_server_reachable_but_resolve_failed() {
        let a = with_dns(healthy_adapter(), &["223.5.5.5"]);
        let probes = ProbeResults {
            dns_udp: Some(Ok(4)),
            dns_resolve: DnsResolve::Failed("DNS 返回码 3".to_string()),
            ..probes_ok()
        };
        let judgment = judge(&a, &probes);
        assert_eq!(judgment.code, "DNS_RESOLVE_FAILED");
        let cause = cause_of(&judgment.code);
        assert!(cause.fixes.iter().any(|f| f.id == "flush_dns"));
        assert!(cause.fixes.iter().any(|f| f.id == "open_dns"));
        assert!(judgment.notes.iter().any(|n| n.contains("可连通")));
    }

    #[test]
    fn gateway_ok_but_public_unreachable_is_upstream() {
        let probes = ProbeResults {
            gateway_ping: Some(Ok(2)),
            public: vec![
                PublicProbe {
                    target: "223.5.5.5:443".to_string(),
                    result: Err("连接超时".to_string()),
                },
                PublicProbe {
                    target: "119.29.29.29:443".to_string(),
                    result: Err("连接超时".to_string()),
                },
            ],
            public_icmp: Some(Err("ICMP 无响应".to_string())),
            dns_udp: Some(Ok(2)),
            dns_resolve: DnsResolve::Answered {
                answer: Some("110.242.68.66".to_string()),
            },
            ..Default::default()
        };
        let judgment = judge(&healthy_adapter(), &probes);
        assert_eq!(judgment.code, "UPSTREAM_BLOCKED");
        // 证据里能看到探测了哪些公网目标
        assert!(judgment
            .notes
            .iter()
            .any(|n| n.contains("223.5.5.5:443") && n.contains("119.29.29.29:443")));
        let cause = cause_of(&judgment.code);
        assert_eq!(cause.severity, "error");
        assert!(!cause.suggestion.contains("DNS"));
        assert!(cause.suggestion.contains("WAN"));
    }

    #[test]
    fn gateway_and_public_unreachable_is_gateway_problem() {
        let probes = ProbeResults {
            gateway_ping: Some(Err("ICMP 无响应".to_string())),
            public: vec![PublicProbe {
                target: "223.5.5.5:443".to_string(),
                result: Err("连接超时".to_string()),
            }],
            public_icmp: Some(Err("ICMP 无响应".to_string())),
            ..Default::default()
        };
        assert_eq!(
            judge(&healthy_adapter(), &probes).code,
            "GATEWAY_UNREACHABLE"
        );
    }

    #[test]
    fn subnet_math_handles_bad_prefix() {
        let ip: Ipv4Addr = "192.168.1.10".parse().unwrap();
        let gateway: Ipv4Addr = "192.168.1.1".parse().unwrap();
        assert!(in_same_subnet(ip, gateway, 24));
        assert!(!in_same_subnet(ip, "192.168.2.1".parse().unwrap(), 24));
        assert!(!in_same_subnet(ip, gateway, 0));
    }

    #[test]
    fn new_root_cause_codes_have_actionable_suggestions() {
        assert!(cause_of("NO_DEFAULT_ROUTE").suggestion.contains("route add"));
        assert!(cause_of("ARP_CONFLICT").suggestion.contains("arp -d"));
        let syn = cause_of("SYN_FLOOD_SUSPECT");
        assert!(syn.detail.contains("病毒") || syn.suggestion.contains("查杀"));
        let lb = cause_of("LOOPBACK_FAIL");
        assert!(lb.suggestion.contains("winsock") || lb.detail.contains("驱动"));
    }

    #[test]
    fn missing_default_route_is_flagged() {
        let mut probes = probes_ok();
        probes.has_default_route = Some(false);
        assert_eq!(judge(&healthy_adapter(), &probes).code, "NO_DEFAULT_ROUTE");
    }

    #[test]
    fn arp_conflict_surfaces_when_healthy() {
        let mut probes = probes_ok();
        probes.arp_conflicts = vec![toolbox::ArpConflict {
            ip: "192.168.1.1".to_string(),
            macs: vec!["aa".to_string(), "bb".to_string()],
        }];
        let j = judge(&healthy_adapter(), &probes);
        assert_eq!(j.code, "ARP_CONFLICT");
        assert!(j.notes.iter().any(|n| n.contains("192.168.1.1")));
    }

    #[test]
    fn high_syn_sent_surfaces_when_healthy() {
        let mut probes = probes_ok();
        probes.syn_sent = Some(toolbox::SYN_SENT_THRESHOLD + 1);
        assert_eq!(
            judge(&healthy_adapter(), &probes).code,
            "SYN_FLOOD_SUSPECT"
        );
    }

    #[test]
    fn normal_syn_sent_stays_healthy() {
        let mut probes = probes_ok();
        probes.syn_sent = Some(2);
        assert_eq!(judge(&healthy_adapter(), &probes).code, "HEALTHY");
    }
}
