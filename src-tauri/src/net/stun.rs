use crate::net::adapter;
use serde::Serialize;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::UdpSocket;

pub const EVENT_NAT: &str = "nat://progress";

const MAGIC_COOKIE: u32 = 0x2112_A442;
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_RESPONSE: u16 = 0x0101;
const ATTR_CHANGE_REQUEST: u16 = 0x0003;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_SOURCE_ADDRESS: u16 = 0x0004;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
const ATTR_OTHER_ADDRESS: u16 = 0x802C;

const PROBE_TIMEOUT_MS: u64 = 900;
const RESOLVE_TIMEOUT_MS: u64 = 1200;

/// 公共 STUN 服务器（国内优先，国外作为兜底）
const SERVERS: [(&str, u16); 5] = [
    ("stun.miwifi.com", 3478),
    ("stun.chat.bilibili.com", 3478),
    ("stun.honor.com", 3478),
    ("stun.cloudflare.com", 3478),
    ("stun.l.google.com", 19302),
];

pub type Emit = Arc<dyn Fn(NatProgress) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct NatTest {
    pub key: String,
    pub label: String,
    /// ok / warn / fail / skip
    pub state: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct NatProgress {
    /// running / done
    pub phase: String,
    pub tests: Vec<NatTest>,
    pub completed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct NatReport {
    /// OPEN / FULL_CONE / RESTRICTED / PORT_RESTRICTED / SYMMETRIC / BLOCKED / UNKNOWN
    pub nat_type: String,
    pub type_label: String,
    /// ok / warn / error
    pub severity: String,
    pub detail: String,
    pub suggestion: String,
    pub evidence: Vec<String>,
    pub tests: Vec<NatTest>,
    pub public_ip: Option<String>,
    pub public_port: Option<u16>,
    pub local_ip: Option<String>,
    pub local_port: Option<u16>,
    pub cgnat: bool,
    pub mapping_consistent: bool,
    pub port_preserved: bool,
    /// 成功返回映射的 STUN 服务器数量（判定依据强弱）
    pub server_count: Option<usize>,
    /// 过滤行为结论：full_cone / restricted / port_restricted / unsupported / skipped / unknown
    pub filter_state: Option<String>,
    /// 是否有服务器真正实现了 CHANGE-REQUEST（None 表示无法确认）
    pub filter_supported: Option<bool>,
    /// 本机出口地址是否为 RFC1918 私有地址（与 CGNAT 区分）
    pub local_private: Option<bool>,
    pub duration_ms: u64,
    pub ts_ms: u64,
}

#[derive(Debug, Clone)]
struct Mapping {
    ip: Ipv4Addr,
    port: u16,
}

#[derive(Debug, Default)]
struct BindingResult {
    mapped: Option<Mapping>,
    other: Option<Mapping>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn random_txid() -> [u8; 12] {
    let mut txid = [0u8; 12];
    for chunk in txid.chunks_mut(2) {
        let v: u16 = rand::random();
        chunk.copy_from_slice(&v.to_be_bytes());
    }
    txid
}

fn build_request(txid: &[u8; 12], change_ip: bool, change_port: bool) -> Vec<u8> {
    let mut packet = Vec::with_capacity(32);
    packet.extend_from_slice(&BINDING_REQUEST.to_be_bytes());
    let mut flags: u32 = 0;
    if change_ip {
        flags |= 0x04;
    }
    if change_port {
        flags |= 0x02;
    }
    let body_len: u16 = if flags > 0 { 12 } else { 0 };
    packet.extend_from_slice(&body_len.to_be_bytes());
    packet.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    packet.extend_from_slice(txid);
    if flags > 0 {
        packet.extend_from_slice(&ATTR_CHANGE_REQUEST.to_be_bytes());
        packet.extend_from_slice(&4u16.to_be_bytes());
        packet.extend_from_slice(&flags.to_be_bytes());
    }
    packet
}

fn parse_address(value: &[u8]) -> Option<Mapping> {
    if value.len() < 8 || value[1] != 0x01 {
        return None;
    }
    let port = u16::from_be_bytes([value[2], value[3]]);
    let ip = Ipv4Addr::new(value[4], value[5], value[6], value[7]);
    Some(Mapping { ip, port })
}

fn parse_xor_address(value: &[u8]) -> Option<Mapping> {
    if value.len() < 8 || value[1] != 0x01 {
        return None;
    }
    let port = u16::from_be_bytes([value[2], value[3]]) ^ (MAGIC_COOKIE >> 16) as u16;
    let raw = u32::from_be_bytes([value[4], value[5], value[6], value[7]]) ^ MAGIC_COOKIE;
    Some(Mapping {
        ip: Ipv4Addr::from(raw),
        port,
    })
}

fn parse_response(buf: &[u8], txid: &[u8; 12]) -> Option<BindingResult> {
    if buf.len() < 20 {
        return None;
    }
    let msg_type = u16::from_be_bytes([buf[0], buf[1]]);
    if msg_type != BINDING_RESPONSE {
        return None;
    }
    let body_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    if &buf[4..8] != MAGIC_COOKIE.to_be_bytes() || &buf[8..20] != txid {
        return None;
    }
    let end = (20 + body_len).min(buf.len());
    let mut result = BindingResult::default();
    let mut offset = 20usize;
    while offset + 4 <= end {
        let attr_type = u16::from_be_bytes([buf[offset], buf[offset + 1]]);
        let attr_len = u16::from_be_bytes([buf[offset + 2], buf[offset + 3]]) as usize;
        let start = offset + 4;
        let stop = start + attr_len;
        if stop > end {
            break;
        }
        let value = &buf[start..stop];
        match attr_type {
            ATTR_XOR_MAPPED_ADDRESS => result.mapped = parse_xor_address(value).or(result.mapped),
            ATTR_MAPPED_ADDRESS => result.mapped = result.mapped.or(parse_address(value)),
            ATTR_OTHER_ADDRESS => result.other = parse_address(value),
            ATTR_SOURCE_ADDRESS => { /* 仅用于诊断，暂时忽略 */ }
            _ => {}
        }
        offset = stop + ((4 - attr_len % 4) % 4);
    }
    if result.mapped.is_some() {
        Some(result)
    } else {
        None
    }
}

/// 发送 Binding Request，超时后重传一次
async fn binding(
    socket: &UdpSocket,
    server: SocketAddr,
    change_ip: bool,
    change_port: bool,
) -> Result<(BindingResult, u64, SocketAddr), String> {
    let txid = random_txid();
    let packet = build_request(&txid, change_ip, change_port);
    let started = Instant::now();

    for _ in 0..2 {
        socket
            .send_to(&packet, server)
            .await
            .map_err(|e| format!("发送失败：{e}"))?;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(PROBE_TIMEOUT_MS);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let mut buf = [0u8; 1500];
            match tokio::time::timeout(remaining, socket.recv_from(&mut buf)).await {
                Ok(Ok((n, from))) => {
                    if let Some(result) = parse_response(&buf[..n], &txid) {
                        return Ok((result, started.elapsed().as_millis() as u64, from));
                    }
                }
                Ok(Err(_)) => break,
                Err(_) => break,
            }
        }
    }
    Err("无响应".to_string())
}

/// 运营商级 NAT：100.64.0.0/10
fn is_cgnat(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (64..128).contains(&octets[1])
}

/// RFC1918 私有地址（与 CGNAT 分开判断，便于界面区分展示）
fn is_private(ip: Ipv4Addr) -> bool {
    ip.is_private()
}

/// 判定所需的原始观测数据（纯数据，不涉及网络，便于单元测试）
#[derive(Debug, Clone, Copy)]
struct ClassifyInput {
    local_ip: Option<Ipv4Addr>,
    local_port: Option<u16>,
    mapped_ip: Ipv4Addr,
    mapped_port: u16,
    /// 成功返回映射的 STUN 服务器数量
    server_count: usize,
    /// 至少两台服务器返回的映射是否完全一致
    mapping_consistent: bool,
    /// CHANGE-REQUEST（换 IP+端口）是否收到「非目标地址」的回包
    change_ip_port: bool,
    /// CHANGE-REQUEST（仅换端口）是否收到「非目标端口」的回包
    change_port: bool,
}

/// NAT 类型判定结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Open,
    FullCone,
    Restricted,
    PortRestricted,
    Symmetric,
    Unknown,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Verdict::Open => "OPEN",
            Verdict::FullCone => "FULL_CONE",
            Verdict::Restricted => "RESTRICTED",
            Verdict::PortRestricted => "PORT_RESTRICTED",
            Verdict::Symmetric => "SYMMETRIC",
            Verdict::Unknown => "UNKNOWN",
        }
    }
}

/// 纯函数分类：不依赖网络与时间，只用观测数据得出结论。
///
/// 判定顺序：
/// 1. OPEN：本地 IP 与端口都等于映射结果（端口保持），无 NAT；
/// 2. 少于 2 台服务器：无法交叉验证映射与过滤行为，降级为 UNKNOWN；
/// 3. 多服务器映射不一致：映射随目标变化 → SYMMETRIC；
/// 4. 换 IP+端口仍有回包 → FULL_CONE；仅换端口有回包 → RESTRICTED；均无 → PORT_RESTRICTED。
fn classify(input: ClassifyInput) -> Verdict {
    // 映射地址异常（服务器返回 0.0.0.0/0）时不可用
    if input.mapped_port == 0 || input.mapped_ip.is_unspecified() {
        return Verdict::Unknown;
    }
    // 无 NAT：本地地址与映射地址完全一致，端口也必须保持
    if input.local_ip == Some(input.mapped_ip) && input.local_port == Some(input.mapped_port) {
        return Verdict::Open;
    }
    // 单服务器：映射一致性与过滤行为都无法交叉验证，不能给出锥形类型
    if input.server_count < 2 {
        return Verdict::Unknown;
    }
    if !input.mapping_consistent {
        return Verdict::Symmetric;
    }
    if input.change_ip_port {
        Verdict::FullCone
    } else if input.change_port {
        Verdict::Restricted
    } else {
        Verdict::PortRestricted
    }
}

fn emit_progress(emit: &Emit, tests: &[NatTest], phase: &str, total: usize) {
    emit(NatProgress {
        phase: phase.to_string(),
        tests: tests.to_vec(),
        completed: tests.len(),
        total,
    });
}

fn push_test(
    tests: &mut Vec<NatTest>,
    emit: &Emit,
    key: &str,
    label: &str,
    state: &str,
    detail: String,
    total: usize,
) {
    tests.push(NatTest {
        key: key.to_string(),
        label: label.to_string(),
        state: state.to_string(),
        detail,
    });
    emit_progress(emit, tests, "running", total);
}

/// NatReport 的观测事实（与判定解耦，早期失败分支可直接用默认值）
#[derive(Debug, Clone, Default)]
struct NatFacts {
    public: Option<Mapping>,
    local_ip: Option<Ipv4Addr>,
    local_port: Option<u16>,
    mapping_consistent: bool,
    port_preserved: bool,
    cgnat: bool,
    local_private: Option<bool>,
    server_count: Option<usize>,
    filter_state: Option<String>,
    filter_supported: Option<bool>,
}

fn report_of(
    nat_type: &str,
    tests: Vec<NatTest>,
    evidence: Vec<String>,
    facts: NatFacts,
    started: Instant,
) -> NatReport {
    let (type_label, severity, base_detail, base_suggestion) = match nat_type {
        "OPEN" => (
            "公网直连",
            "ok",
            "STUN 返回的映射地址与本机地址完全一致，本机直接持有公网 IPv4。",
            "无需端口映射即可被外部访问；如仍无法互联，检查本机防火墙。",
        ),
        "FULL_CONE" => (
            "全锥形 NAT",
            "ok",
            "映射对所有外部地址开放，任意主机可主动连接本机映射端口，P2P 穿透最容易。",
            "当前 NAT 对 P2P、联机游戏与远程访问最友好，无需额外配置。",
        ),
        "RESTRICTED" => (
            "地址受限锥形 NAT",
            "warn",
            "仅当本机先向某外部地址发包后，该地址才能回连本机映射端口。",
            "多数 P2P 场景可穿透；若联机失败可开启路由器 UPnP 或手动映射端口。",
        ),
        "PORT_RESTRICTED" => (
            "端口受限锥形 NAT",
            "warn",
            "只有本机主动发过包的目标 IP 与端口才能回连，端口也必须一致。",
            "P2P 需要 STUN 打洞；建议开启 UPnP 或为常用应用固定端口映射。",
        ),
        "SYMMETRIC" => (
            "对称型 NAT",
            "error",
            "访问不同目标时源端口映射会变化，外部无法用同一映射回连，打洞成功率低。",
            "联机/P2P 建议改用支持 UPnP 或 NAT-PMP 的路由器，或使用中继服务。",
        ),
        "BLOCKED" => (
            "UDP 探测被阻断",
            "error",
            "所有 STUN 服务器均无响应，可能是网络禁止 UDP 出站、代理拦截或服务器不可达。",
            "检查代理/防火墙是否放行 UDP 3478；关闭 TUN 代理后重试可排除干扰。",
        ),
        "UNKNOWN" => (
            "无法确定的 NAT 类型",
            "warn",
            "STUN 映射成功，但可用服务器或过滤测试不足以支撑锥形类型判定。",
            "可更换网络或关闭代理后重试，以获得更准确的分类。",
        ),
        _ => (
            "无法确定的 NAT 类型",
            "warn",
            "仅获得部分探测结果，服务器可能未完整支持 CHANGE-REQUEST 属性。",
            "可更换网络或关闭代理后重试，以获得更准确的分类。",
        ),
    };

    let (detail, suggestion) = if facts.cgnat {
        (
            format!(
                "检测到运营商级 NAT（CGNAT）：{base_detail} 映射地址落在 100.64.0.0/10，运营商侧已做一次 NAT，路由器端口映射不会生效。"
            ),
            format!(
                "{base_suggestion}当前处于运营商级 NAT（CGNAT），无法自行端口映射，需向运营商申请公网 IP 或改用 IPv6。"
            ),
        )
    } else {
        (base_detail.to_string(), base_suggestion.to_string())
    };

    NatReport {
        nat_type: nat_type.to_string(),
        type_label: type_label.to_string(),
        severity: severity.to_string(),
        detail,
        suggestion,
        evidence,
        tests,
        public_ip: facts.public.as_ref().map(|m| m.ip.to_string()),
        public_port: facts.public.as_ref().map(|m| m.port),
        local_ip: facts.local_ip.map(|ip| ip.to_string()),
        local_port: facts.local_port,
        cgnat: facts.cgnat,
        mapping_consistent: facts.mapping_consistent,
        port_preserved: facts.port_preserved,
        server_count: facts.server_count,
        filter_state: facts.filter_state,
        filter_supported: facts.filter_supported,
        local_private: facts.local_private,
        duration_ms: started.elapsed().as_millis() as u64,
        ts_ms: now_ms(),
    }
}

/// CHANGE-REQUEST 探测结果
#[derive(Debug, Default)]
struct ChangeProbe {
    /// 回包来源与目标地址不同（属性真正生效）的服务器
    effective: Vec<String>,
    /// 有回包但来源仍是目标地址（服务器未实现 CHANGE-REQUEST）
    ignored: Vec<String>,
    /// 完全无回包
    silent: Vec<String>,
}

impl ChangeProbe {
    fn supported(&self) -> bool {
        !self.effective.is_empty()
    }
}

/// 逐台候选服务器测试 CHANGE-REQUEST：只有回包来源与目标地址不同才算测试生效，
/// 来源相同的服务器视为未实现该属性，继续换下一台。
async fn change_request_probe(
    socket: &UdpSocket,
    servers: &[(String, SocketAddr)],
    change_ip: bool,
    change_port: bool,
    cancel: &AtomicBool,
) -> ChangeProbe {
    let mut probe = ChangeProbe::default();
    for (name, addr) in servers {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        match binding(socket, *addr, change_ip, change_port).await {
            Ok((_, _, from)) => {
                let moved = if change_ip {
                    // 换 IP+端口：必须来自另一 IP 才算生效
                    from.ip() != addr.ip()
                } else {
                    // 仅换端口：IP 不变、端口不同才算生效
                    from.ip() == addr.ip() && from.port() != addr.port()
                };
                if moved {
                    probe.effective.push(name.clone());
                    break;
                }
                probe.ignored.push(name.clone());
            }
            Err(_) => probe.silent.push(name.clone()),
        }
    }
    probe
}

/// 执行 NAT 类型检测：BR（主服务器）→ 多服务器映射一致性 → CHANGE-REQUEST 过滤行为
pub async fn run(adapter_id: Option<String>, cancel: Arc<AtomicBool>, emit: Emit) -> NatReport {
    let started = Instant::now();
    let total = 6usize;
    let mut tests: Vec<NatTest> = Vec::new();
    let mut evidence: Vec<String> = Vec::new();

    let adapters = adapter::list_adapters().unwrap_or_default();
    let target = adapter_id
        .as_deref()
        .and_then(|id| adapters.iter().find(|a| a.id == id))
        .or_else(|| adapter::active_adapter(&adapters))
        .cloned();

    let local_ip = target
        .as_ref()
        .and_then(|a| a.primary_v4())
        .filter(|e| !e.is_apipa)
        .and_then(|e| e.address.parse::<Ipv4Addr>().ok());

    let bind_addr = SocketAddr::from((local_ip.unwrap_or(Ipv4Addr::UNSPECIFIED), 0));
    let socket = match UdpSocket::bind(bind_addr).await {
        Ok(s) => s,
        Err(_) => match UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await {
            Ok(s) => s,
            Err(e) => {
                push_test(
                    &mut tests,
                    &emit,
                    "socket",
                    "本机 UDP",
                    "fail",
                    format!("无法创建 UDP 套接字：{e}"),
                    total,
                );
                return report_of(
                    "BLOCKED",
                    tests,
                    evidence,
                    NatFacts {
                        local_ip,
                        ..Default::default()
                    },
                    started,
                );
            }
        },
    };
    let local_port = socket.local_addr().ok().map(|a| a.port());
    let local_desc = match (local_ip, local_port) {
        (Some(ip), Some(port)) => format!("{ip}:{port}"),
        (None, Some(port)) => format!("0.0.0.0:{port}"),
        _ => "未知".to_string(),
    };
    if local_ip.is_some() {
        evidence.push(format!("本机出口：{local_desc}"));
    }
    push_test(
        &mut tests,
        &emit,
        "socket",
        "本机 UDP",
        "ok",
        format!("已创建 UDP 套接字 {local_desc}"),
        total,
    );

    // 观测事实：随探测逐步填充，供最终报告与早退分支复用
    let mut facts = NatFacts {
        local_ip,
        local_port,
        ..Default::default()
    };

    if cancel.load(Ordering::SeqCst) {
        return report_of("UNKNOWN", tests, evidence, facts, started);
    }

    // 解析 STUN 服务器
    let mut servers: Vec<(String, SocketAddr)> = Vec::new();
    for (host, port) in SERVERS {
        let lookup = tokio::time::timeout(
            Duration::from_millis(RESOLVE_TIMEOUT_MS),
            tokio::net::lookup_host((host, port)),
        )
        .await;
        if let Ok(Ok(addrs)) = lookup {
            if let Some(addr) = addrs.filter(|a| a.is_ipv4()).next() {
                servers.push((host.to_string(), addr));
            }
        }
        if servers.len() >= 3 {
            break;
        }
    }
    if servers.is_empty() {
        push_test(
            &mut tests,
            &emit,
            "resolve",
            "STUN 服务器",
            "fail",
            "所有 STUN 域名解析失败，请检查 DNS 与网络".to_string(),
            total,
        );
        return report_of("BLOCKED", tests, evidence, facts, started);
    }
    push_test(
        &mut tests,
        &emit,
        "resolve",
        "STUN 服务器",
        "ok",
        format!(
            "可用服务器 {} 个：{}",
            servers.len(),
            servers
                .iter()
                .map(|(h, _)| h.as_str())
                .collect::<Vec<_>>()
                .join(" / ")
        ),
        total,
    );

    // 多服务器映射一致性
    let mut mappings: Vec<(String, Mapping, u64)> = Vec::new();
    let mut other: Option<Mapping> = None;
    for (name, addr) in servers.iter() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if let Ok((result, rtt, _)) = binding(&socket, *addr, false, false).await {
            if let Some(mapped) = result.mapped {
                if other.is_none() {
                    other = result.other;
                }
                evidence.push(format!(
                    "{name} → 映射 {}:{} · {rtt} ms",
                    mapped.ip, mapped.port
                ));
                mappings.push((name.clone(), mapped, rtt));
            }
        }
        if mappings.len() >= 2 {
            break;
        }
    }

    if mappings.is_empty() {
        push_test(
            &mut tests,
            &emit,
            "binding",
            "STUN 映射",
            "fail",
            "所有服务器均无响应（UDP 可能被代理或防火墙阻断）".to_string(),
            total,
        );
        return report_of("BLOCKED", tests, evidence, facts, started);
    }

    let (primary_name, primary, primary_rtt) = mappings[0].clone();
    if let Some(alt) = other {
        evidence.push(format!("备用回连地址：{}:{}", alt.ip, alt.port));
    }
    evidence.push(format!("主服务器：{primary_name}（{primary_rtt} ms）"));
    push_test(
        &mut tests,
        &emit,
        "binding",
        "STUN 映射",
        "ok",
        format!("{} → {}:{}", primary_name, primary.ip, primary.port),
        total,
    );

    let consistent = if mappings.len() >= 2 {
        let same = mappings
            .iter()
            .all(|(_, m, _)| m.ip == primary.ip && m.port == primary.port);
        push_test(
            &mut tests,
            &emit,
            "consistency",
            "映射一致性",
            if same { "ok" } else { "fail" },
            if same {
                format!(
                    "{} 个服务器返回同一映射 {}:{}",
                    mappings.len(),
                    primary.ip,
                    primary.port
                )
            } else {
                mappings
                    .iter()
                    .map(|(n, m, _)| format!("{n}→{}:{}", m.ip, m.port))
                    .collect::<Vec<_>>()
                    .join("；")
            },
            total,
        );
        evidence.push(format!(
            "多服务器映射：{}",
            if same {
                "一致（映射与目标无关）"
            } else {
                "不一致（随目标端口变化）"
            }
        ));
        same
    } else {
        push_test(
            &mut tests,
            &emit,
            "consistency",
            "映射一致性",
            "skip",
            "仅一个服务器可用，无法交叉验证".to_string(),
            total,
        );
        // 单服务器无法比对，不视作「一致」，分类会降级为 UNKNOWN
        false
    };

    let cgnat = is_cgnat(primary.ip);
    let port_preserved = local_port.map(|p| p == primary.port).unwrap_or(false);
    facts.cgnat = cgnat;
    facts.local_private = local_ip.map(is_private);
    facts.port_preserved = port_preserved;
    facts.mapping_consistent = consistent;
    facts.server_count = Some(mappings.len());

    if let Some(ip) = local_ip {
        push_test(
            &mut tests,
            &emit,
            "public",
            "公网地址",
            if cgnat { "warn" } else { "ok" },
            format!(
                "映射 {}:{}（本地 {}{}）",
                primary.ip,
                primary.port,
                ip,
                if cgnat {
                    "，属于 100.64.0.0/10 CGNAT"
                } else if is_private(ip) {
                    "，处于 RFC1918 私有网段"
                } else {
                    ""
                }
            ),
            total,
        );
    }
    if cgnat {
        evidence
            .push("公网侧地址落在 100.64.0.0/10：运营商级 NAT，路由器端口映射不会生效".to_string());
    }
    evidence.push(format!(
        "端口保持：{}（本地 {} → 映射 {}）",
        if port_preserved { "是" } else { "否" },
        local_port
            .map(|p| p.to_string())
            .unwrap_or_else(|| "?".into()),
        primary.port
    ));

    // 过滤行为：CHANGE-REQUEST
    // 只有「回包来源 IP/端口不同于目标地址」才算该属性生效；来源不变视为服务器未实现，
    // 换下一台候选；全部候选都无有效回包才判定受限类型，并记录该不确定性。
    let mut change_ip_port = false;
    let mut change_port = false;
    let mut filter_state = "unknown".to_string();
    let mut filter_supported: Option<bool> = None;

    if mappings.len() < 2 {
        push_test(
            &mut tests,
            &emit,
            "filtering",
            "过滤行为",
            "skip",
            "仅一个服务器可用，无法验证 CHANGE-REQUEST".to_string(),
            total,
        );
        evidence
            .push("仅一个服务器可用：映射一致性与过滤行为无法交叉验证，类型判定降级".to_string());
    } else if !consistent {
        push_test(
            &mut tests,
            &emit,
            "filtering",
            "过滤行为",
            "skip",
            "映射随目标变化，判定为对称型 NAT，无需继续过滤测试".to_string(),
            total,
        );
        filter_state = "skipped".to_string();
    } else {
        // 只在「已经回过映射」的服务器上做过滤测试，避免对无响应服务器空等超时
        let candidates: Vec<(String, SocketAddr)> = servers
            .iter()
            .filter(|(name, _)| mappings.iter().any(|(m, _, _)| m == name))
            .cloned()
            .collect();
        let both = change_request_probe(&socket, &candidates, true, true, &cancel).await;
        change_ip_port = both.supported();
        let mut ignored = both.ignored.clone();
        let mut silent = both.silent.clone();
        let mut via = both.effective.first().cloned();

        if !change_ip_port && !cancel.load(Ordering::SeqCst) {
            let only_port = change_request_probe(&socket, &candidates, false, true, &cancel).await;
            change_port = only_port.supported();
            ignored.extend(only_port.ignored.iter().cloned());
            silent.extend(only_port.silent.iter().cloned());
            if change_port {
                via = only_port.effective.first().cloned();
            }
        }
        if cancel.load(Ordering::SeqCst) {
            return report_of("UNKNOWN", tests, evidence, facts, started);
        }

        let via_name = via.unwrap_or_else(|| "候选服务器".to_string());
        let (state, detail) = if change_ip_port {
            (
                "ok",
                format!("{via_name} 换 IP+端口后从其它地址回包：任意地址可回连（全锥形特征）"),
            )
        } else if change_port {
            (
                "warn",
                format!("{via_name} 仅换端口可回包：地址受限（需本机先出站）"),
            )
        } else if !ignored.is_empty() {
            (
                "warn",
                format!(
                    "{} 台服务器回包来源仍为目标地址：服务端未实现 CHANGE-REQUEST",
                    ignored.len()
                ),
            )
        } else {
            ("warn", "换 IP/端口均无有效回包：判定为端口受限".to_string())
        };

        filter_supported = if change_ip_port || change_port {
            Some(true)
        } else if !ignored.is_empty() {
            Some(false)
        } else {
            None
        };
        filter_state = if change_ip_port {
            "full_cone".to_string()
        } else if change_port {
            "restricted".to_string()
        } else if !ignored.is_empty() {
            "unsupported".to_string()
        } else {
            "port_restricted".to_string()
        };

        evidence.push(format!("CHANGE-REQUEST：{detail}"));
        if !change_ip_port && !change_port && !ignored.is_empty() {
            evidence.push(format!(
                "服务端未实现 CHANGE-REQUEST（{} 台回包来源与目标一致、{} 台无响应），受限类型判定存在不确定性",
                ignored.len(),
                silent.len()
            ));
        } else if !change_ip_port && !change_port && !silent.is_empty() {
            evidence.push(format!(
                "{} 台候选服务器对 CHANGE-REQUEST 无响应，可能未实现该属性，受限类型判定存在不确定性",
                silent.len()
            ));
        }
        push_test(
            &mut tests,
            &emit,
            "filtering",
            "过滤行为",
            state,
            detail,
            total,
        );
    }

    let verdict = classify(ClassifyInput {
        local_ip,
        local_port,
        mapped_ip: primary.ip,
        mapped_port: primary.port,
        server_count: mappings.len(),
        mapping_consistent: consistent,
        change_ip_port,
        change_port,
    });
    if verdict == Verdict::Unknown && mappings.len() >= 2 {
        evidence.push("映射数据不足或异常，未给出锥形类型".to_string());
    }

    facts.filter_state = Some(filter_state);
    facts.filter_supported = filter_supported;
    facts.public = Some(primary);

    let report = report_of(verdict.as_str(), tests, evidence, facts, started);
    emit(NatProgress {
        phase: "done".to_string(),
        tests: report.tests.clone(),
        completed: report.tests.len(),
        total,
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().expect("测试用 IP 应合法")
    }

    fn input(
        mapped: &str,
        mapped_port: u16,
        local: Option<(&str, u16)>,
        server_count: usize,
        mapping_consistent: bool,
        change_ip_port: bool,
        change_port: bool,
    ) -> ClassifyInput {
        ClassifyInput {
            local_ip: local.map(|(s, _)| ip(s)),
            local_port: local.map(|(_, p)| p),
            mapped_ip: ip(mapped),
            mapped_port,
            server_count,
            mapping_consistent,
            change_ip_port,
            change_port,
        }
    }

    #[test]
    fn open_when_local_equals_mapped() {
        // 本地地址与映射完全一致（含端口）→ 无 NAT
        let verdict = classify(input(
            "203.0.113.7",
            5000,
            Some(("203.0.113.7", 5000)),
            1,
            true,
            false,
            false,
        ));
        assert_eq!(verdict, Verdict::Open);
        assert_eq!(verdict.as_str(), "OPEN");
    }

    #[test]
    fn full_cone_when_change_ip_port_effective() {
        // 两台服务器映射一致，且换 IP+端口仍能从其它地址回包
        let verdict = classify(input(
            "203.0.113.7",
            40000,
            Some(("192.168.1.10", 5000)),
            3,
            true,
            true,
            false,
        ));
        assert_eq!(verdict, Verdict::FullCone);
    }

    #[test]
    fn restricted_when_only_port_change_effective() {
        let verdict = classify(input(
            "203.0.113.7",
            40000,
            Some(("192.168.1.10", 5000)),
            3,
            true,
            false,
            true,
        ));
        assert_eq!(verdict, Verdict::Restricted);
    }

    #[test]
    fn port_restricted_when_no_change_response() {
        let verdict = classify(input(
            "203.0.113.7",
            40000,
            Some(("192.168.1.10", 5000)),
            3,
            true,
            false,
            false,
        ));
        assert_eq!(verdict, Verdict::PortRestricted);
    }

    #[test]
    fn symmetric_when_mapping_differs_across_servers() {
        // 同一 socket 对不同目标映射不同 → 对称型
        let verdict = classify(input(
            "203.0.113.7",
            40000,
            Some(("192.168.1.10", 5000)),
            2,
            false,
            false,
            false,
        ));
        assert_eq!(verdict, Verdict::Symmetric);
    }

    #[test]
    fn single_server_downgrades_to_unknown() {
        // 只有 1 台服务器：即便映射看似一致、过滤测试通过，也不能给出锥形类型
        let verdict = classify(input(
            "203.0.113.7",
            40000,
            Some(("192.168.1.10", 5000)),
            1,
            true,
            true,
            false,
        ));
        assert_eq!(verdict, Verdict::Unknown);
        assert_eq!(verdict.as_str(), "UNKNOWN");
    }

    #[test]
    fn invalid_mapping_is_unknown() {
        let verdict = classify(input(
            "0.0.0.0",
            0,
            Some(("192.168.1.10", 5000)),
            2,
            true,
            true,
            false,
        ));
        assert_eq!(verdict, Verdict::Unknown);
    }

    #[test]
    fn cgnat_flag_covers_100_64_slash_10() {
        assert!(is_cgnat(ip("100.64.0.1")));
        assert!(is_cgnat(ip("100.100.100.100")));
        assert!(is_cgnat(ip("100.127.255.255")));
        // 边界外不算 CGNAT
        assert!(!is_cgnat(ip("100.63.255.255")));
        assert!(!is_cgnat(ip("100.128.0.1")));
        assert!(!is_cgnat(ip("203.0.113.7")));
    }

    #[test]
    fn private_addr_is_not_cgnat() {
        // 私有地址与 CGNAT 分开判断，界面可区分展示
        assert!(is_private(ip("192.168.1.10")));
        assert!(is_private(ip("10.0.0.2")));
        assert!(is_private(ip("172.16.5.5")));
        assert!(!is_cgnat(ip("192.168.1.10")));
        assert!(!is_private(ip("100.64.0.1")));
        assert!(!is_private(ip("203.0.113.7")));
    }

    #[test]
    fn cgnat_report_mentions_operator_nat() {
        // CGNAT 标注必须同时体现在字段与文案上
        let report = report_of(
            "SYMMETRIC",
            Vec::new(),
            Vec::new(),
            NatFacts {
                cgnat: true,
                ..Default::default()
            },
            Instant::now(),
        );
        assert!(report.cgnat);
        assert!(report.detail.contains("CGNAT"));
        assert!(report.detail.contains("100.64.0.0/10"));
        assert!(report.suggestion.contains("CGNAT"));
        assert!(report.suggestion.contains("IPv6"));
    }
}
