use crate::net::adapter;
use serde::Serialize;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::UdpSocket;
use tokio::task::JoinSet;

pub const EVENT_NAT: &str = "nat://progress";

const MAGIC_COOKIE: u32 = 0x2112_A442;
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_RESPONSE: u16 = 0x0101;
const ATTR_CHANGE_REQUEST: u16 = 0x0003;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_SOURCE_ADDRESS: u16 = 0x0004;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
const ATTR_OTHER_ADDRESS: u16 = 0x802C;

/// 单次探测超时：RFC 5780 需要多轮探测，取值落在 700–900ms 区间
const PROBE_TIMEOUT_MS: u64 = 750;
/// 域名解析超时
const RESOLVE_TIMEOUT_MS: u64 = 800;
/// 整轮检测的时间预算，超出后不再发起新的网络探测
const TOTAL_BUDGET_MS: u64 = 10_000;

/// 公共 STUN 服务器池：国内优先，其后为已知实现 RFC 5780
/// （响应里带 OTHER-ADDRESS、且支持 CHANGE-REQUEST）的服务器。
/// 运行时逐台探测可用性，不可用的自动跳过。
const SERVERS: [(&str, u16); 10] = [
    ("stun.miwifi.com", 3478),
    ("stun.chat.bilibili.com", 3478),
    ("stun.honor.com", 3478),
    ("stun.qq.com", 3478),
    ("stun.sipgate.net", 3478),
    ("stun.nextcloud.com", 3478),
    ("stunserver.stunprotocol.org", 3478),
    ("stun.voip.blackberry.com", 3478),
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
    /// RFC 5780 映射行为：endpoint_independent / address_dependent /
    /// address_and_port_dependent / unknown
    pub mapping_behavior: String,
    /// RFC 5780 过滤行为，取值同 mapping_behavior
    pub filtering_behavior: String,
    /// high / medium / low
    pub confidence: String,
    /// 是否真正用 OTHER-ADDRESS 完成了映射行为三测
    pub rfc5780: bool,
    /// 成功返回映射的 STUN 服务器数量（判定依据强弱）
    pub server_count: Option<usize>,
    /// 多台服务器从同一个本地端口拿到的映射是否一致
    pub mapping_consistent: bool,
    /// 是否真的完成了第二台服务器的映射交叉验证（未完成时 mapping_consistent 无意义）
    pub consistency_checked: bool,
    pub port_preserved: bool,
    /// 本机出口地址是否为 RFC1918 私有地址（与 CGNAT 区分）
    pub local_private: Option<bool>,
    pub duration_ms: u64,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mapping {
    ip: Ipv4Addr,
    port: u16,
}

#[derive(Debug, Default)]
struct BindingResult {
    mapped: Option<Mapping>,
    other: Option<Mapping>,
}

/// RFC 5780 映射行为
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum MappingBehavior {
    EndpointIndependent,
    AddressDependent,
    AddressAndPortDependent,
    #[default]
    Unknown,
}

impl MappingBehavior {
    fn as_str(self) -> &'static str {
        match self {
            MappingBehavior::EndpointIndependent => "endpoint_independent",
            MappingBehavior::AddressDependent => "address_dependent",
            MappingBehavior::AddressAndPortDependent => "address_and_port_dependent",
            MappingBehavior::Unknown => "unknown",
        }
    }
}

/// RFC 5780 过滤行为
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FilteringBehavior {
    EndpointIndependent,
    AddressDependent,
    AddressAndPortDependent,
    #[default]
    Unknown,
}

impl FilteringBehavior {
    fn as_str(self) -> &'static str {
        match self {
            FilteringBehavior::EndpointIndependent => "endpoint_independent",
            FilteringBehavior::AddressDependent => "address_dependent",
            FilteringBehavior::AddressAndPortDependent => "address_and_port_dependent",
            FilteringBehavior::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confidence {
    High,
    Medium,
    Low,
}

impl Confidence {
    fn as_str(self) -> &'static str {
        match self {
            Confidence::High => "high",
            Confidence::Medium => "medium",
            Confidence::Low => "low",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Confidence::High => "高",
            Confidence::Medium => "中",
            Confidence::Low => "低",
        }
    }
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

/// 发送 Binding Request；`attempts` 控制重传次数，`timeout_ms` 为单次等待上限。
async fn binding(
    socket: &UdpSocket,
    server: SocketAddr,
    change_ip: bool,
    change_port: bool,
    attempts: u32,
    timeout_ms: u64,
) -> Result<(BindingResult, u64, SocketAddr), String> {
    let txid = random_txid();
    let packet = build_request(&txid, change_ip, change_port);
    let started = Instant::now();

    for _ in 0..attempts.max(1) {
        socket
            .send_to(&packet, server)
            .await
            .map_err(|e| format!("发送失败：{e}"))?;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms.max(150));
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

// ---------------------------------------------------------------------------
// 纯函数判定：不做任何网络 IO，便于单元测试
// ---------------------------------------------------------------------------

/// RFC 5780 §4.4 映射行为三测结论。
///
/// * Test I  → `m1`（主地址 X:x）
/// * Test II → `m2`（备用 IP + 主端口 Y:x）
/// * Test III→ `m3`（备用 IP + 备用端口 Y:y）
fn mapping_behavior_of(m1: Mapping, m2: Option<Mapping>, m3: Option<Mapping>) -> MappingBehavior {
    match (m2, m3) {
        (Some(a), Some(b)) => {
            if m1 == a && a == b {
                MappingBehavior::EndpointIndependent
            } else if m1 == a {
                // 换 IP 不影响映射，换端口才有变化 → 地址相关
                MappingBehavior::AddressDependent
            } else {
                // 换 IP 就变化 → 地址与端口相关（等价对称型）
                MappingBehavior::AddressAndPortDependent
            }
        }
        // 只拿到 Test II：足以判断「是否随目标 IP 变化」，但无法验证端口维度
        (Some(a), None) => {
            if m1 == a {
                MappingBehavior::EndpointIndependent
            } else {
                MappingBehavior::AddressAndPortDependent
            }
        }
        // 没有备用地址，无法做 RFC 5780 映射测试
        _ => MappingBehavior::Unknown,
    }
}

/// CHANGE-REQUEST 探测的观测汇总（纯数据）
#[derive(Debug, Default, Clone, Copy)]
struct FilteringObservation {
    /// 换 IP+端口后仍从其它地址回包
    far_ip_port: bool,
    /// 仅换端口后从其它端口回包
    far_port: bool,
    /// 对 CHANGE-REQUEST 完全无回包的服务器数量
    silent: usize,
    /// 回包来源仍是目标地址（说明服务器未实现该属性）的服务器数量
    ignored: usize,
    /// 探测对象中是否存在真正实现 RFC 5780 的服务器
    rfc5780_capable: bool,
}

fn filtering_behavior_of(obs: &FilteringObservation) -> FilteringBehavior {
    if obs.far_ip_port {
        FilteringBehavior::EndpointIndependent
    } else if obs.far_port {
        FilteringBehavior::AddressDependent
    } else if obs.silent > 0 && obs.rfc5780_capable {
        // 服务器确实实现 CHANGE-REQUEST，换地址/换端口都被 NAT 丢弃 → 地址端口受限
        FilteringBehavior::AddressAndPortDependent
    } else {
        // 服务器未实现该属性，或没有任何可用观测 → 不臆测结论
        FilteringBehavior::Unknown
    }
}

/// 过滤结论是否有「属性真正生效」的证据支撑（用于置信度评估）
fn filter_supported_of(obs: &FilteringObservation) -> bool {
    obs.far_ip_port || obs.far_port || (obs.silent > 0 && obs.rfc5780_capable)
}

/// 判定所需的原始观测数据（纯数据，不涉及网络）
#[derive(Debug, Clone, Copy)]
struct ClassifyInput {
    /// 是否至少有一台服务器返回过映射
    any_response: bool,
    local_ip: Option<Ipv4Addr>,
    local_port: Option<u16>,
    mapped_ip: Ipv4Addr,
    mapped_port: u16,
    mapping: MappingBehavior,
    filtering: FilteringBehavior,
    /// 成功返回映射的 STUN 服务器数量
    server_count: usize,
    /// 是否真正用 OTHER-ADDRESS 完成了映射行为三测
    rfc5780: bool,
}

/// NAT 类型判定结果（保持 RFC 3489 术语，前端按此展示）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Open,
    FullCone,
    Restricted,
    PortRestricted,
    Symmetric,
    Blocked,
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
            Verdict::Blocked => "BLOCKED",
            Verdict::Unknown => "UNKNOWN",
        }
    }
}

/// 纯函数分类：不依赖网络与时间，只用观测数据得出结论。
///
/// 判定顺序：
/// 1. 完全没有响应 → BLOCKED；
/// 2. 映射地址异常（0.0.0.0 / 端口 0）→ UNKNOWN；
/// 3. 本地地址与映射完全一致 → OPEN（无 NAT）；
/// 4. 未完成 RFC 5780 且只有一台服务器 → 无法交叉验证，UNKNOWN；
/// 5. 映射随目标变化（ADM / APDM，等价对称型）→ SYMMETRIC；
/// 6. 映射端点无关，再看过滤行为 → FULL_CONE / RESTRICTED / PORT_RESTRICTED；
/// 7. 过滤行为未知或映射未知 → UNKNOWN。
fn classify(input: ClassifyInput) -> Verdict {
    if !input.any_response {
        return Verdict::Blocked;
    }
    if input.mapped_port == 0 || input.mapped_ip.is_unspecified() {
        return Verdict::Unknown;
    }
    if input.local_ip == Some(input.mapped_ip) && input.local_port == Some(input.mapped_port) {
        return Verdict::Open;
    }
    // RFC 5780 一台服务器即可完成映射+过滤测试；否则至少需要两台交叉验证
    if !input.rfc5780 && input.server_count < 2 {
        return Verdict::Unknown;
    }
    match input.mapping {
        MappingBehavior::AddressDependent | MappingBehavior::AddressAndPortDependent => {
            Verdict::Symmetric
        }
        MappingBehavior::EndpointIndependent => match input.filtering {
            FilteringBehavior::EndpointIndependent => Verdict::FullCone,
            FilteringBehavior::AddressDependent => Verdict::Restricted,
            FilteringBehavior::AddressAndPortDependent => Verdict::PortRestricted,
            FilteringBehavior::Unknown => Verdict::Unknown,
        },
        MappingBehavior::Unknown => Verdict::Unknown,
    }
}

/// 用当前已收集的事实给出结论：取消或提前结束时复用，保证「取消后返回已有结论」
fn verdict_now(
    facts: &NatFacts,
    local_ip: Option<Ipv4Addr>,
    local_port: Option<u16>,
    mapped: Mapping,
    server_count: usize,
) -> Verdict {
    classify(ClassifyInput {
        any_response: true,
        local_ip,
        local_port,
        mapped_ip: mapped.ip,
        mapped_port: mapped.port,
        mapping: facts.mapping,
        filtering: facts.filtering,
        server_count,
        rfc5780: facts.rfc5780,
    })
}

fn confidence_of(
    nat_type: &str,
    mapping: MappingBehavior,
    filtering: FilteringBehavior,
    rfc5780: bool,
    server_count: usize,
) -> Confidence {
    match nat_type {
        "OPEN" => Confidence::High,
        "BLOCKED" | "UNKNOWN" => Confidence::Low,
        _ => {
            if rfc5780 && filtering != FilteringBehavior::Unknown {
                Confidence::High
            } else if mapping != MappingBehavior::Unknown && (server_count >= 2 || filtering != FilteringBehavior::Unknown)
            {
                Confidence::Medium
            } else {
                Confidence::Low
            }
        }
    }
}

fn mapping_label(behavior: MappingBehavior) -> &'static str {
    match behavior {
        MappingBehavior::EndpointIndependent => "端点无关 EIM",
        MappingBehavior::AddressDependent => "地址相关 ADM",
        MappingBehavior::AddressAndPortDependent => "地址端口相关 APDM",
        MappingBehavior::Unknown => "未测出",
    }
}

fn filtering_label(behavior: FilteringBehavior) -> &'static str {
    match behavior {
        FilteringBehavior::EndpointIndependent => "端点无关 EIF",
        FilteringBehavior::AddressDependent => "地址相关 ADF",
        FilteringBehavior::AddressAndPortDependent => "地址端口相关 APDF",
        FilteringBehavior::Unknown => "未测出",
    }
}

/// 类型 → (中文标签, 严重级别, 结论说明, 可执行建议)
fn type_meta(nat_type: &str) -> (&'static str, &'static str, &'static str, &'static str) {
    match nat_type {
        "OPEN" => (
            "公网直连",
            "ok",
            "STUN 返回的映射地址与本机地址完全一致，本机直接持有公网 IPv4，无需穿透。",
            "无需端口映射即可被外部访问；若外部仍连不上，检查本机防火墙是否放行该端口。",
        ),
        "FULL_CONE" => (
            "全锥形 NAT",
            "ok",
            "映射对所有外部地址开放，任意主机都能主动连接映射端口，是 P2P 穿透最友好的形态。",
            "联机游戏、语音、远程访问可直接工作，无需配置；如需对外提供稳定服务，可在路由器为应用固定端口映射。",
        ),
        "RESTRICTED" => (
            "地址受限锥形 NAT",
            "warn",
            "映射固定，但只要本机先向某外部 IP 发过包，该 IP 就能回连本机映射端口（不限制对端端口）。",
            "联机/语音通常可直接打通：应用需先向对端发一个探测包。若必须被动接受入站连接，请在路由器开启 UPnP/NAT-PMP 或手动做 UDP 端口映射（内外端口一致）。",
        ),
        "PORT_RESTRICTED" => (
            "端口受限锥形 NAT",
            "warn",
            "映射固定，但只有本机主动发过包的目标 IP 且端口一致时才能回连，对端换端口即被拦截。",
            "确认应用已启用 STUN 打洞（WebRTC 需配置 stun: 服务器，游戏需开启 NAT 穿透）；若仍失败，开启路由器 UPnP/NAT-PMP、手动映射固定 UDP 端口，或改用 TURN/中继服务。",
        ),
        "SYMMETRIC" => (
            "对称型 NAT",
            "error",
            "映射随目标地址（端口）变化，不同对端看到不同的公网端口，STUN 打洞成功率很低。",
            "优先改用 IPv6 直连（对称 NAT 通常不影响 IPv6）；或使用 TURN/内网穿透/游戏加速器等中继方案；如必须直连，向运营商申请公网 IP，并让光猫桥接、由路由器做端口映射。",
        ),
        "BLOCKED" => (
            "UDP 探测被阻断",
            "error",
            "所有 STUN 服务器均无响应，可能是网络禁止 UDP 出站、代理拦截或服务器集体不可达。",
            "确认防火墙/安全软件放行 UDP 3478 出站，关闭 TUN 模式代理和全局 VPN 后重试；企业网、校园网常直接封禁 UDP，可尝试换网络（如手机热点）复测。",
        ),
        _ => (
            "无法确定的 NAT 类型",
            "warn",
            "已取得 STUN 映射，但可用于映射/过滤交叉验证的服务器或响应不足，无法给出锥形类型。",
            "关闭代理后重试，或更换网络复测；也可用支持 RFC 5780 的 STUN（如 stun.sipgate.net:3478）再测一次以提高置信度。",
        ),
    }
}

/// NatReport 的观测事实（与判定解耦，早期失败分支可直接用默认值）
#[derive(Debug, Clone, Default)]
struct NatFacts {
    public: Option<Mapping>,
    local_ip: Option<Ipv4Addr>,
    local_port: Option<u16>,
    mapping_consistent: bool,
    /// 是否完成了第二台服务器的映射交叉验证
    consistency_checked: bool,
    port_preserved: bool,
    cgnat: bool,
    local_private: Option<bool>,
    server_count: Option<usize>,
    mapping: MappingBehavior,
    filtering: FilteringBehavior,
    rfc5780: bool,
}

fn build_report(
    nat_type: &str,
    tests: Vec<NatTest>,
    evidence: Vec<String>,
    facts: &NatFacts,
    started: Instant,
) -> NatReport {
    let (type_label, severity, base_detail, base_suggestion) = type_meta(nat_type);
    let server_count = facts.server_count.unwrap_or(0);
    let confidence = confidence_of(
        nat_type,
        facts.mapping,
        facts.filtering,
        facts.rfc5780,
        server_count,
    );

    let mut detail = base_detail.to_string();
    if nat_type != "BLOCKED" {
        detail.push_str(&format!(
            " 映射行为：{}；过滤行为：{}；判定置信度：{}。",
            mapping_label(facts.mapping),
            filtering_label(facts.filtering),
            confidence.label()
        ));
    }
    let mut suggestion = base_suggestion.to_string();
    if facts.cgnat {
        if let Some(m) = facts.public {
            detail.push_str(&format!(
                " 映射地址 {}:{} 落在 100.64.0.0/10，运营商侧又做了一层 NAT，路由器端口映射不会生效。",
                m.ip, m.port
            ));
        }
        suggestion.push_str(
            " 当前处于运营商级 NAT（CGNAT）：路由器映射与 UPnP 均无效，需向运营商申请公网 IP、改用 IPv6，或使用中继/内网穿透服务。",
        );
    }

    NatReport {
        nat_type: nat_type.to_string(),
        type_label: type_label.to_string(),
        severity: severity.to_string(),
        detail,
        suggestion,
        evidence,
        tests,
        public_ip: facts.public.map(|m| m.ip.to_string()),
        public_port: facts.public.map(|m| m.port),
        local_ip: facts.local_ip.map(|ip| ip.to_string()),
        local_port: facts.local_port,
        cgnat: facts.cgnat,
        mapping_behavior: facts.mapping.as_str().to_string(),
        filtering_behavior: facts.filtering.as_str().to_string(),
        confidence: confidence.as_str().to_string(),
        rfc5780: facts.rfc5780,
        server_count: facts.server_count,
        mapping_consistent: facts.mapping_consistent,
        consistency_checked: facts.consistency_checked,
        port_preserved: facts.port_preserved,
        local_private: facts.local_private,
        duration_ms: started.elapsed().as_millis() as u64,
        ts_ms: now_ms(),
    }
}

// ---------------------------------------------------------------------------
// 进度推送
// ---------------------------------------------------------------------------

struct Progress {
    emit: Emit,
    tests: Vec<NatTest>,
    /// 本次运行实际计划的测试步数（随探测流程动态确定，前端不得写死）
    total: usize,
}

impl Progress {
    fn new(emit: Emit, total: usize) -> Self {
        Self {
            emit,
            tests: Vec::new(),
            total,
        }
    }

    fn push(&mut self, key: &str, label: &str, state: &str, detail: String) {
        self.tests.push(NatTest {
            key: key.to_string(),
            label: label.to_string(),
            state: state.to_string(),
            detail,
        });
        self.notify("running");
    }

    fn notify(&self, phase: &str) {
        (self.emit)(NatProgress {
            phase: phase.to_string(),
            tests: self.tests.clone(),
            completed: self.tests.len(),
            total: self.total.max(self.tests.len()),
        });
    }

    fn finish(&mut self) {
        self.total = self.tests.len();
        self.notify("done");
    }
}

/// 收尾：用当前已完成的测试与观测事实组装报告，并推送 done 事件
fn finish(
    mut progress: Progress,
    nat_type: &str,
    evidence: Vec<String>,
    facts: &NatFacts,
    started: Instant,
) -> NatReport {
    let report = build_report(
        nat_type,
        progress.tests.clone(),
        evidence,
        facts,
        started,
    );
    progress.finish();
    report
}

// ---------------------------------------------------------------------------
// 时间预算
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Budget {
    started: Instant,
}

impl Budget {
    fn left_ms(&self) -> u64 {
        TOTAL_BUDGET_MS.saturating_sub(self.started.elapsed().as_millis() as u64)
    }

    /// 单次探测可用的等待时间，避免末尾阶段耗光预算
    fn timeout(&self) -> u64 {
        PROBE_TIMEOUT_MS.min(self.left_ms().max(250))
    }

    /// 剩余时间是否足以支撑一个至少 `need` 毫秒的阶段
    fn exhausted(&self, need: u64) -> bool {
        self.left_ms() < need
    }
}

// ---------------------------------------------------------------------------
// 网络探测
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ServerProbe {
    name: String,
    addr: SocketAddr,
    /// 响应里的 OTHER-ADDRESS，用于 RFC 5780 备用地址
    other: Option<Mapping>,
    rtt_ms: u64,
}

/// 并发解析服务器池，失败/超时的自动跳过
async fn resolve_servers() -> Vec<(String, SocketAddr)> {
    let mut set: JoinSet<Option<(String, SocketAddr)>> = JoinSet::new();
    for (host, port) in SERVERS {
        set.spawn(async move {
            let lookup = tokio::time::timeout(
                Duration::from_millis(RESOLVE_TIMEOUT_MS),
                tokio::net::lookup_host((host, port)),
            )
            .await;
            match lookup {
                Ok(Ok(mut addrs)) => addrs
                    .find(|a| a.is_ipv4())
                    .map(|addr| (host.to_string(), addr)),
                _ => None,
            }
        });
    }
    let mut resolved: Vec<(String, SocketAddr)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(Some(item)) = joined {
            resolved.push(item);
        }
    }
    sorted_by_pool(&mut resolved);
    resolved
}

/// 恢复服务器池里的先后顺序（国内优先），JoinSet 是完成顺序
fn sorted_by_pool(resolved: &mut [(String, SocketAddr)]) {
    resolved.sort_by_key(|(name, _)| {
        SERVERS
            .iter()
            .position(|(host, _)| host == name)
            .unwrap_or(SERVERS.len())
    });
}

/// 单台服务器可用性探测：独立套接字，避免与主套接字的映射混用
async fn probe_one(name: String, addr: SocketAddr, timeout_ms: u64) -> Option<ServerProbe> {
    let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))
        .await
        .ok()?;
    let (result, rtt_ms, _) = binding(&socket, addr, false, false, 1, timeout_ms)
        .await
        .ok()?;
    // 没有映射属性的响应不算可用
    result.mapped?;
    Some(ServerProbe {
        name,
        addr,
        other: result.other,
        rtt_ms,
    })
}

/// 并发探测可用性；返回顺序为「有 OTHER-ADDRESS 的优先，其次按服务器池顺序」
async fn probe_servers(
    resolved: Vec<(String, SocketAddr)>,
    cancel: &AtomicBool,
    budget: Budget,
) -> Vec<ServerProbe> {
    let mut set: JoinSet<(usize, Option<ServerProbe>)> = JoinSet::new();
    for (idx, (name, addr)) in resolved.into_iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let timeout_ms = budget.timeout();
        set.spawn(async move { (idx, probe_one(name, addr, timeout_ms).await) });
    }
    let mut hits: Vec<(usize, ServerProbe)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok((idx, Some(probe))) = joined {
            hits.push((idx, probe));
        }
    }
    hits.sort_by_key(|(idx, _)| *idx);
    let mut probes: Vec<ServerProbe> = hits.into_iter().map(|(_, probe)| probe).collect();
    // 真正实现 RFC 5780 的服务器优先作为主服务器
    probes.sort_by_key(|p| p.other.is_none());
    probes
}

/// 在主套接字上向候选服务器取映射（Test I），成功即返回
async fn main_binding(
    socket: &UdpSocket,
    probes: &[ServerProbe],
    budget: Budget,
) -> Option<(ServerProbe, BindingResult, u64)> {
    for (idx, probe) in probes.iter().take(3).enumerate() {
        let attempts = if idx == 0 { 2 } else { 1 };
        if let Ok((result, rtt_ms, _)) = binding(
            socket,
            probe.addr,
            false,
            false,
            attempts,
            budget.timeout(),
        )
        .await
        {
            if result.mapped.is_some() {
                return Some((probe.clone(), result, rtt_ms));
            }
        }
    }
    None
}

/// CHANGE-REQUEST 过滤行为探测：只对「确实回包」的服务器下结论
async fn probe_filtering(
    socket: &UdpSocket,
    candidates: &[ServerProbe],
    cancel: &AtomicBool,
    budget: Budget,
) -> (FilteringObservation, Vec<String>) {
    let mut obs = FilteringObservation::default();
    let mut notes: Vec<String> = Vec::new();

    for cand in candidates.iter().take(2) {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if cand.other.is_some() {
            obs.rfc5780_capable = true;
        }
        // 换 IP+端口：只有回包来源 IP 变了才算属性生效
        match binding(socket, cand.addr, true, true, 2, budget.timeout()).await {
            Ok((_, rtt_ms, from)) => {
                if from.ip() != cand.addr.ip() {
                    obs.far_ip_port = true;
                    notes.push(format!(
                        "{} 换 IP+端口后从 {from} 回包（{rtt_ms} ms），CHANGE-REQUEST 生效",
                        cand.name
                    ));
                    break;
                }
                obs.ignored += 1;
                notes.push(format!(
                    "{} 忽略 CHANGE-REQUEST：回包来源仍为 {}",
                    cand.name, cand.addr
                ));
                continue;
            }
            Err(_) => {
                // 换 IP+端口无回包：再测「仅换端口」以区分地址受限与地址端口受限
                match binding(socket, cand.addr, false, true, 2, budget.timeout()).await {
                    Ok((_, rtt_ms, from)) => {
                        if from.ip() == cand.addr.ip() && from.port() != cand.addr.port() {
                            obs.far_port = true;
                            notes.push(format!(
                                "{} 仅换端口后从 {from} 回包（{rtt_ms} ms），CHANGE-REQUEST 生效",
                                cand.name
                            ));
                            break;
                        }
                        obs.ignored += 1;
                        notes.push(format!(
                            "{} 忽略 CHANGE-REQUEST：回包来源仍为 {}",
                            cand.name, cand.addr
                        ));
                        continue;
                    }
                    Err(_) => {
                        obs.silent += 1;
                        notes.push(format!(
                            "{} 对换 IP+端口与仅换端口均无回包（服务器已实现该属性时即为地址端口受限）",
                            cand.name
                        ));
                        continue;
                    }
                }
            }
        }
    }

    (obs, notes)
}

async fn bind_socket(local_ip: Option<Ipv4Addr>) -> Result<UdpSocket, String> {
    let bind_addr = SocketAddr::from((local_ip.unwrap_or(Ipv4Addr::UNSPECIFIED), 0));
    match UdpSocket::bind(bind_addr).await {
        Ok(s) => Ok(s),
        Err(_) => UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))
            .await
            .map_err(|e| e.to_string()),
    }
}

fn join_names<T>(items: &[T], name_of: impl Fn(&T) -> String) -> String {
    items
        .iter()
        .map(name_of)
        .collect::<Vec<_>>()
        .join(" / ")
}

// ---------------------------------------------------------------------------
// 主流程
// ---------------------------------------------------------------------------

/// 执行 NAT 类型检测：
/// 可用性探测 → RFC 5780 映射行为三测（Test I/II/III）→ 多服务器交叉验证 →
/// CHANGE-REQUEST 过滤行为 → 组合判定。
pub async fn run(adapter_id: Option<String>, cancel: Arc<AtomicBool>, emit: Emit) -> NatReport {
    let started = Instant::now();
    let budget = Budget { started };
    let mut progress = Progress::new(emit, 3);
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

    let socket = match bind_socket(local_ip).await {
        Ok(s) => s,
        Err(e) => {
            progress.push(
                "socket",
                "本机 UDP",
                "fail",
                format!("无法创建 UDP 套接字：{e}"),
            );
            let facts = NatFacts {
                local_ip,
                local_private: local_ip.map(is_private),
                ..Default::default()
            };
            return finish(progress, "BLOCKED", evidence, &facts, started);
        }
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
    progress.push(
        "socket",
        "本机 UDP",
        "ok",
        format!("已创建 UDP 套接字 {local_desc}"),
    );

    let mut facts = NatFacts {
        local_ip,
        local_port,
        local_private: local_ip.map(is_private),
        ..Default::default()
    };

    if cancel.load(Ordering::SeqCst) {
        evidence.push("检测已被取消，结论基于已完成的步骤".to_string());
        return finish(progress, "UNKNOWN", evidence, &facts, started);
    }

    // ---- 阶段 1：服务器解析 ----
    let resolved = resolve_servers().await;
    if resolved.is_empty() {
        progress.push(
            "resolve",
            "STUN 服务器",
            "fail",
            "所有 STUN 域名解析失败，请检查 DNS 与网络".to_string(),
        );
        return finish(progress, "BLOCKED", evidence, &facts, started);
    }
    let resolved_names = join_names(&resolved, |(name, _)| name.clone());
    progress.push(
        "resolve",
        "STUN 服务器",
        "ok",
        format!("解析到 {} 个候选：{resolved_names}", resolved.len()),
    );

    // ---- 阶段 2：可用性探测（并发，逐台跳过不可用服务器）----
    let probes = probe_servers(resolved, &cancel, budget).await;
    if probes.is_empty() {
        progress.push(
            "availability",
            "服务器可用性",
            "fail",
            "所有 STUN 服务器均无响应（UDP 可能被代理或防火墙阻断）".to_string(),
        );
        evidence.push("UDP 出站可能被阻断：0 台服务器返回映射".to_string());
        return finish(progress, "BLOCKED", evidence, &facts, started);
    }
    let reachable = join_names(&probes, |p| format!("{}（{} ms）", p.name, p.rtt_ms));
    evidence.push(format!("可用服务器 {} 台：{reachable}", probes.len()));
    progress.push(
        "availability",
        "服务器可用性",
        if probes.len() >= 2 { "ok" } else { "warn" },
        format!("{} 台服务器返回映射：{reachable}", probes.len()),
    );

    // ---- 阶段 3：Test I，在主套接字上取主映射 ----
    progress.total = 4;
    let main = match main_binding(&socket, &probes, budget).await {
        Some(m) => m,
        None => {
            progress.push(
                "mapping",
                "映射行为",
                "fail",
                "候选服务器在主套接字上均无回包，无法取得映射地址".to_string(),
            );
            return finish(progress, "BLOCKED", evidence, &facts, started);
        }
    };
    let (primary, first_result, first_rtt) = main;
    let mapped_primary = match first_result.mapped {
        Some(m) => m,
        None => {
            progress.push(
                "mapping",
                "映射行为",
                "fail",
                "服务器响应缺少映射地址属性".to_string(),
            );
            return finish(progress, "BLOCKED", evidence, &facts, started);
        }
    };

    // 备用地址优先取主服务器本次响应里的 OTHER-ADDRESS
    let other = first_result.other.or(primary.other);
    // 交叉验证候选：除主服务器外的全部可用服务器（逐台尝试，单台丢包不影响结论）
    let secondary: Option<Vec<(String, SocketAddr)>> = {
        let list: Vec<(String, SocketAddr)> = probes
            .iter()
            .filter(|p| p.addr != primary.addr)
            .map(|p| (p.name.clone(), p.addr))
            .collect();
        if list.is_empty() { None } else { Some(list) }
    };
    let alt_targets = other.and_then(|alt| {
        if alt.ip == primary.addr.ip() && alt.port == primary.addr.port() {
            None
        } else {
            Some((
                SocketAddr::from((alt.ip, primary.addr.port())),
                SocketAddr::from((alt.ip, alt.port)),
            ))
        }
    });

    facts.public = Some(mapped_primary);
    facts.server_count = Some(probes.len());
    facts.cgnat = is_cgnat(mapped_primary.ip);
    facts.port_preserved = local_port.map(|p| p == mapped_primary.port).unwrap_or(false);
    evidence.push(format!(
        "Test I（{}）→ 映射 {}:{}（{first_rtt} ms）",
        primary.name, mapped_primary.ip, mapped_primary.port
    ));
    progress.push(
        "mapping",
        "映射行为",
        "ok",
        format!(
            "{} → {}:{}（Test I 主地址）",
            primary.name, mapped_primary.ip, mapped_primary.port
        ),
    );

    // 计划确定的实际步数：4 已完 / 进行 + 备用地址两测 + 一致性 + 过滤
    progress.total = 4
        + if alt_targets.is_some() { 2 } else { 0 }
        + if secondary.is_some() { 1 } else { 0 }
        + 1;

    // ---- 阶段 4：Test II / Test III（RFC 5780 映射行为）----
    let mut alt_ip_mapping: Option<Mapping> = None;
    let mut alt_port_mapping: Option<Mapping> = None;
    if let Some((alt_ip_target, alt_port_target)) = alt_targets {
        evidence.push(format!(
            "备用地址（OTHER-ADDRESS）：{alt_ip_target} / {alt_port_target}"
        ));
        alt_ip_mapping = probe_alt(
            &socket,
            &mut progress,
            &budget,
            &cancel,
            "mapping_alt_ip",
            "映射测试 II",
            "Test II（备用 IP + 主端口）",
            alt_ip_target,
            &mut evidence,
        )
        .await;
        alt_port_mapping = probe_alt(
            &socket,
            &mut progress,
            &budget,
            &cancel,
            "mapping_alt_port",
            "映射测试 III",
            "Test III（备用 IP + 备用端口）",
            alt_port_target,
            &mut evidence,
        )
        .await;
    }

    let mut mapping_behavior = mapping_behavior_of(mapped_primary, alt_ip_mapping, alt_port_mapping);
    facts.rfc5780 = alt_ip_mapping.is_some() && alt_port_mapping.is_some();

    // ---- 阶段 5：多服务器交叉验证（同一本地端口）----
    let mut mapping_consistent = false;
    let mut consistency_checked = false;
    if let Some(sec) = secondary {
        if cancel.load(Ordering::SeqCst) {
            evidence.push("检测已被取消，结论基于已完成的步骤".to_string());
            facts.mapping = mapping_behavior;
            facts.mapping_consistent = mapping_consistent;
            facts.consistency_checked = consistency_checked;
            let verdict = verdict_now(
                &facts,
                local_ip,
                local_port,
                mapped_primary,
                probes.len(),
            );
            return finish(progress, verdict.as_str(), evidence, &facts, started);
        }
        if budget.exhausted(600) {
            progress.push(
                "consistency",
                "映射一致性",
                "skip",
                "剩余时间不足，跳过第二台服务器的交叉验证".to_string(),
            );
        } else {
            // 逐台尝试：单台服务器丢包不能等同于「映射不一致」
            let mut last_error = format!("{} 无回包", sec[0].0);
            for (idx, (name, addr)) in sec.iter().enumerate() {
                if idx > 0 && (cancel.load(Ordering::SeqCst) || budget.exhausted(600)) {
                    break;
                }
                if idx > 0 {
                    last_error = format!("{name} 无回包");
                }
                match binding(&socket, *addr, false, false, 2, budget.timeout()).await {
                    Ok((r, rtt_ms, _)) => match r.mapped {
                        Some(m) => {
                            mapping_consistent = m == mapped_primary;
                            consistency_checked = true;
                            evidence.push(format!(
                                "交叉验证（{name}）→ 映射 {}:{}（{rtt_ms} ms）",
                                m.ip, m.port
                            ));
                            progress.push(
                                "consistency",
                                "映射一致性",
                                if mapping_consistent { "ok" } else { "fail" },
                                if mapping_consistent {
                                    format!("{name} 返回同一映射 {}:{}", m.ip, m.port)
                                } else {
                                    format!(
                                        "{name} 返回 {}:{}，与主服务器 {}:{} 不一致",
                                        m.ip, m.port, mapped_primary.ip, mapped_primary.port
                                    )
                                },
                            );
                            break;
                        }
                        None => last_error = format!("{name} 响应缺少映射地址"),
                    },
                    Err(_) => last_error = format!("{name} 无回包"),
                }
            }
            if !consistency_checked {
                progress.push(
                    "consistency",
                    "映射一致性",
                    "skip",
                    format!("{last_error}，无法交叉验证"),
                );
            }
        }
    }

    facts.mapping_consistent = mapping_consistent;
    facts.consistency_checked = consistency_checked;

    // 没有 OTHER-ADDRESS 时退回「多服务器映射是否一致」推断映射行为
    if !facts.rfc5780 && mapping_behavior == MappingBehavior::Unknown && consistency_checked {
        mapping_behavior = if mapping_consistent {
            MappingBehavior::EndpointIndependent
        } else {
            MappingBehavior::AddressAndPortDependent
        };
        evidence.push(format!(
            "无 OTHER-ADDRESS：按多服务器映射{}推断映射行为",
            if mapping_consistent { "一致" } else { "不一致" }
        ));
    }
    if facts.rfc5780 && consistency_checked && !mapping_consistent {
        evidence.push(
            "多服务器映射不一致，与 RFC 5780 三测结论冲突，已以 RFC 5780 为准并降低置信度".to_string(),
        );
    }
    facts.mapping = mapping_behavior;

    // ---- 阶段 6：过滤行为（CHANGE-REQUEST）----
    if facts.mapping == MappingBehavior::EndpointIndependent {
        if cancel.load(Ordering::SeqCst) {
            evidence.push("检测已被取消，结论基于已完成的步骤".to_string());
            let verdict = verdict_now(
                &facts,
                local_ip,
                local_port,
                mapped_primary,
                probes.len(),
            );
            return finish(progress, verdict.as_str(), evidence, &facts, started);
        }
        if budget.exhausted(500) {
            progress.push(
                "filtering",
                "过滤行为",
                "skip",
                "剩余时间不足，跳过 CHANGE-REQUEST 探测".to_string(),
            );
        } else {
            let (obs, notes) = probe_filtering(&socket, &probes, &cancel, budget).await;
            facts.filtering = filtering_behavior_of(&obs);
            if !filter_supported_of(&obs) {
                evidence.push("没有服务器真正实现 CHANGE-REQUEST，过滤行为记为未知".to_string());
            }
            evidence.extend(notes);

            let (state, detail) = if obs.far_ip_port {
                (
                    "ok",
                    "换 IP+端口后仍从备用地址回包：任意地址可主动回连（全锥形过滤）".to_string(),
                )
            } else if obs.far_port {
                (
                    "warn",
                    "仅换端口可从备用端口回包：需本机先向目标 IP 出站（地址受限过滤）".to_string(),
                )
            } else if facts.filtering == FilteringBehavior::AddressAndPortDependent {
                (
                    "warn",
                    "服务器已实现 CHANGE-REQUEST，换 IP 与换端口均被丢弃（地址端口受限过滤）"
                        .to_string(),
                )
            } else if obs.ignored > 0 {
                (
                    "warn",
                    format!(
                        "{} 台服务器忽略 CHANGE-REQUEST（回包来源未变），无法判定过滤行为",
                        obs.ignored
                    ),
                )
            } else {
                (
                    "skip",
                    "未能完成 CHANGE-REQUEST 探测，过滤行为记为未知".to_string(),
                )
            };
            progress.push("filtering", "过滤行为", state, detail);
        }
    } else {
        progress.push(
            "filtering",
            "过滤行为",
            "skip",
            "映射行为已判定为随目标变化（对称型）或未知，跳过过滤测试".to_string(),
        );
    }

    // ---- 阶段 7：组合判定 ----
    let verdict = verdict_now(&facts, local_ip, local_port, mapped_primary, probes.len());

    if verdict == Verdict::Unknown {
        if probes.len() < 2 && !facts.rfc5780 {
            evidence.push("仅一台服务器可用且没有 OTHER-ADDRESS，无法交叉验证映射行为".to_string());
        } else if facts.filtering == FilteringBehavior::Unknown {
            evidence.push("过滤行为未知，无法区分锥形类型".to_string());
        }
    }

    finish(progress, verdict.as_str(), evidence, &facts, started)
}

/// 向备用地址发一次 BINDING，并把结果与进度都记录下来
#[allow(clippy::too_many_arguments)]
async fn probe_alt(
    socket: &UdpSocket,
    progress: &mut Progress,
    budget: &Budget,
    cancel: &AtomicBool,
    key: &str,
    label: &str,
    desc: &str,
    target: SocketAddr,
    evidence: &mut Vec<String>,
) -> Option<Mapping> {
    if cancel.load(Ordering::SeqCst) {
        progress.push(key, label, "skip", "检测已取消，跳过该测试".to_string());
        return None;
    }
    if budget.exhausted(400) {
        progress.push(key, label, "skip", "剩余时间不足，跳过该测试".to_string());
        return None;
    }
    match binding(socket, target, false, false, 2, budget.timeout()).await {
        Ok((r, rtt_ms, _)) => match r.mapped {
            Some(m) => {
                evidence.push(format!("{desc}（{target}）→ {}:{}（{rtt_ms} ms）", m.ip, m.port));
                progress.push(key, label, "ok", format!("{target} → {}:{}", m.ip, m.port));
                Some(m)
            }
            None => {
                progress.push(key, label, "skip", format!("{target} 响应缺少映射地址"));
                None
            }
        },
        Err(_) => {
            evidence.push(format!("{desc}（{target}）无回包"));
            progress.push(key, label, "skip", format!("{target} 无回包"));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().expect("测试用 IP 应合法")
    }

    fn map(s: &str, port: u16) -> Mapping {
        Mapping { ip: ip(s), port }
    }

    fn classify_input(
        mapped: Mapping,
        local: Option<(&str, u16)>,
        mapping: MappingBehavior,
        filtering: FilteringBehavior,
        server_count: usize,
        rfc5780: bool,
    ) -> ClassifyInput {
        ClassifyInput {
            any_response: true,
            local_ip: local.map(|(s, _)| ip(s)),
            local_port: local.map(|(_, p)| p),
            mapped_ip: mapped.ip,
            mapped_port: mapped.port,
            mapping,
            filtering,
            server_count,
            rfc5780,
        }
    }

    fn obs(
        far_ip_port: bool,
        far_port: bool,
        silent: usize,
        ignored: usize,
        capable: bool,
    ) -> FilteringObservation {
        FilteringObservation {
            far_ip_port,
            far_port,
            silent,
            ignored,
            rfc5780_capable: capable,
        }
    }

    // ---- RFC 5780 映射行为三态 ----

    #[test]
    fn mapping_endpoint_independent_when_all_same() {
        let m1 = map("203.0.113.7", 40000);
        assert_eq!(
            mapping_behavior_of(m1, Some(m1), Some(m1)),
            MappingBehavior::EndpointIndependent
        );
        assert_eq!(MappingBehavior::EndpointIndependent.as_str(), "endpoint_independent");
    }

    #[test]
    fn mapping_address_dependent_when_only_port_changes() {
        let m1 = map("203.0.113.7", 40000);
        let m3 = map("203.0.113.7", 40001);
        assert_eq!(
            mapping_behavior_of(m1, Some(m1), Some(m3)),
            MappingBehavior::AddressDependent
        );
        assert_eq!(MappingBehavior::AddressDependent.as_str(), "address_dependent");
    }

    #[test]
    fn mapping_address_and_port_dependent_when_ip_changes() {
        let m1 = map("203.0.113.7", 40000);
        let m2 = map("203.0.113.7", 40002);
        let m3 = map("203.0.113.7", 40003);
        assert_eq!(
            mapping_behavior_of(m1, Some(m2), Some(m3)),
            MappingBehavior::AddressAndPortDependent
        );
        assert_eq!(
            MappingBehavior::AddressAndPortDependent.as_str(),
            "address_and_port_dependent"
        );
    }

    #[test]
    fn mapping_unknown_without_alternate_address() {
        let m1 = map("203.0.113.7", 40000);
        assert_eq!(
            mapping_behavior_of(m1, None, None),
            MappingBehavior::Unknown
        );
        assert_eq!(MappingBehavior::Unknown.as_str(), "unknown");
    }

    #[test]
    fn mapping_partial_alt_ip_only_is_supported() {
        let m1 = map("203.0.113.7", 40000);
        // 只有 Test II：相同 → 端点无关；不同 → 至少是地址端口相关
        assert_eq!(
            mapping_behavior_of(m1, Some(m1), None),
            MappingBehavior::EndpointIndependent
        );
        assert_eq!(
            mapping_behavior_of(m1, Some(map("203.0.113.7", 40001)), None),
            MappingBehavior::AddressAndPortDependent
        );
    }

    // ---- CHANGE-REQUEST 过滤行为三态 ----

    #[test]
    fn filtering_endpoint_independent_when_change_ip_port_answers() {
        let behavior = filtering_behavior_of(&obs(true, false, 0, 0, true));
        assert_eq!(behavior, FilteringBehavior::EndpointIndependent);
        assert_eq!(behavior.as_str(), "endpoint_independent");
        assert!(filter_supported_of(&obs(true, false, 0, 0, true)));
    }

    #[test]
    fn filtering_address_dependent_when_only_port_change_answers() {
        let behavior = filtering_behavior_of(&obs(false, true, 0, 0, true));
        assert_eq!(behavior, FilteringBehavior::AddressDependent);
        assert_eq!(behavior.as_str(), "address_dependent");
        assert!(filter_supported_of(&obs(false, true, 0, 0, true)));
    }

    #[test]
    fn filtering_address_and_port_dependent_when_silent_and_capable() {
        let behavior = filtering_behavior_of(&obs(false, false, 1, 0, true));
        assert_eq!(behavior, FilteringBehavior::AddressAndPortDependent);
        assert_eq!(behavior.as_str(), "address_and_port_dependent");
        assert!(filter_supported_of(&obs(false, false, 1, 0, true)));
    }

    #[test]
    fn filtering_unknown_when_server_ignores_change_request() {
        // 回包来源仍为目标地址 → 服务器未实现该属性，不能判成端口受限
        let behavior = filtering_behavior_of(&obs(false, false, 0, 2, false));
        assert_eq!(behavior, FilteringBehavior::Unknown);
        assert!(!filter_supported_of(&obs(false, false, 0, 2, false)));
    }

    #[test]
    fn filtering_unknown_when_silent_but_not_rfc5780() {
        // 无回包但没有 RFC 5780 证据 → 可能是服务器挂了，不臆测
        let behavior = filtering_behavior_of(&obs(false, false, 2, 0, false));
        assert_eq!(behavior, FilteringBehavior::Unknown);
        assert!(!filter_supported_of(&obs(false, false, 2, 0, false)));
    }

    // ---- 组合判定 ----

    #[test]
    fn open_when_local_equals_mapped() {
        let verdict = classify(classify_input(
            map("203.0.113.7", 5000),
            Some(("203.0.113.7", 5000)),
            MappingBehavior::EndpointIndependent,
            FilteringBehavior::EndpointIndependent,
            1,
            false,
        ));
        assert_eq!(verdict, Verdict::Open);
        assert_eq!(verdict.as_str(), "OPEN");
    }

    #[test]
    fn full_cone_when_ei_mapping_and_ei_filtering() {
        let verdict = classify(classify_input(
            map("203.0.113.7", 40000),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::EndpointIndependent,
            FilteringBehavior::EndpointIndependent,
            3,
            true,
        ));
        assert_eq!(verdict, Verdict::FullCone);
        assert_eq!(verdict.as_str(), "FULL_CONE");
    }

    #[test]
    fn restricted_when_ei_mapping_and_address_filtering() {
        let verdict = classify(classify_input(
            map("203.0.113.7", 40000),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::EndpointIndependent,
            FilteringBehavior::AddressDependent,
            3,
            true,
        ));
        assert_eq!(verdict, Verdict::Restricted);
        assert_eq!(verdict.as_str(), "RESTRICTED");
    }

    #[test]
    fn port_restricted_when_ei_mapping_and_ap_filtering() {
        let verdict = classify(classify_input(
            map("203.0.113.7", 40000),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::EndpointIndependent,
            FilteringBehavior::AddressAndPortDependent,
            3,
            true,
        ));
        assert_eq!(verdict, Verdict::PortRestricted);
        assert_eq!(verdict.as_str(), "PORT_RESTRICTED");
    }

    #[test]
    fn symmetric_when_mapping_address_dependent() {
        let verdict = classify(classify_input(
            map("203.0.113.7", 40000),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::AddressDependent,
            FilteringBehavior::EndpointIndependent,
            2,
            true,
        ));
        assert_eq!(verdict, Verdict::Symmetric);
        assert_eq!(verdict.as_str(), "SYMMETRIC");
    }

    #[test]
    fn symmetric_when_mapping_address_and_port_dependent() {
        let verdict = classify(classify_input(
            map("203.0.113.7", 40000),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::AddressAndPortDependent,
            FilteringBehavior::Unknown,
            2,
            false,
        ));
        assert_eq!(verdict, Verdict::Symmetric);
    }

    #[test]
    fn unknown_when_filtering_unknown() {
        let verdict = classify(classify_input(
            map("203.0.113.7", 40000),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::EndpointIndependent,
            FilteringBehavior::Unknown,
            2,
            false,
        ));
        assert_eq!(verdict, Verdict::Unknown);
        assert_eq!(verdict.as_str(), "UNKNOWN");
    }

    #[test]
    fn single_server_downgrades_to_unknown_without_rfc5780() {
        // 只有 1 台服务器且没有 OTHER-ADDRESS：不能给出锥形类型
        let verdict = classify(classify_input(
            map("203.0.113.7", 40000),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::EndpointIndependent,
            FilteringBehavior::EndpointIndependent,
            1,
            false,
        ));
        assert_eq!(verdict, Verdict::Unknown);
    }

    #[test]
    fn single_server_allowed_with_rfc5780() {
        // RFC 5780 一台服务器即可完成映射+过滤测试
        let verdict = classify(classify_input(
            map("203.0.113.7", 40000),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::EndpointIndependent,
            FilteringBehavior::AddressDependent,
            1,
            true,
        ));
        assert_eq!(verdict, Verdict::Restricted);
    }

    #[test]
    fn blocked_when_no_response() {
        let mut input = classify_input(
            map("0.0.0.0", 0),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::Unknown,
            FilteringBehavior::Unknown,
            0,
            false,
        );
        input.any_response = false;
        assert_eq!(classify(input), Verdict::Blocked);
        assert_eq!(Verdict::Blocked.as_str(), "BLOCKED");
    }

    #[test]
    fn invalid_mapping_is_unknown() {
        let verdict = classify(classify_input(
            map("0.0.0.0", 0),
            Some(("192.168.1.10", 5000)),
            MappingBehavior::EndpointIndependent,
            FilteringBehavior::EndpointIndependent,
            2,
            true,
        ));
        assert_eq!(verdict, Verdict::Unknown);
    }

    // ---- 地址分类 ----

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

    // ---- 报告契约 ----

    #[test]
    fn cgnat_report_mentions_operator_nat() {
        let report = build_report(
            "SYMMETRIC",
            Vec::new(),
            Vec::new(),
            &NatFacts {
                public: Some(map("100.64.1.2", 40000)),
                cgnat: true,
                ..Default::default()
            },
            Instant::now(),
        );
        assert!(report.cgnat);
        assert!(report.detail.contains("CGNAT") || report.detail.contains("运营商"));
        assert!(report.detail.contains("100.64.0.0/10"));
        assert!(report.suggestion.contains("CGNAT"));
        assert!(report.suggestion.contains("IPv6"));
    }

    #[test]
    fn labels_and_severity_match_contract() {
        let cases = [
            ("OPEN", "公网直连", "ok"),
            ("FULL_CONE", "全锥形 NAT", "ok"),
            ("RESTRICTED", "地址受限锥形 NAT", "warn"),
            ("PORT_RESTRICTED", "端口受限锥形 NAT", "warn"),
            ("SYMMETRIC", "对称型 NAT", "error"),
            ("BLOCKED", "UDP 探测被阻断", "error"),
            ("UNKNOWN", "无法确定的 NAT 类型", "warn"),
        ];
        for (nat_type, label, severity) in cases {
            let (actual_label, actual_severity, _, _) = type_meta(nat_type);
            assert_eq!(actual_label, label, "{nat_type} 标签不符");
            assert_eq!(actual_severity, severity, "{nat_type} 严重级别不符");
        }
    }

    #[test]
    fn report_exposes_structured_behaviors() {
        let facts = NatFacts {
            public: Some(map("203.0.113.7", 40000)),
            local_ip: Some(ip("192.168.1.10")),
            local_port: Some(5000),
            mapping_consistent: true,
            consistency_checked: true,
            port_preserved: false,
            cgnat: false,
            local_private: Some(true),
            server_count: Some(2),
            mapping: MappingBehavior::EndpointIndependent,
            filtering: FilteringBehavior::EndpointIndependent,
            rfc5780: true,
        };
        let report = build_report("FULL_CONE", Vec::new(), Vec::new(), &facts, Instant::now());
        assert_eq!(report.mapping_behavior, "endpoint_independent");
        assert_eq!(report.filtering_behavior, "endpoint_independent");
        assert_eq!(report.confidence, "high");
        assert!(report.rfc5780);
        assert_eq!(report.public_ip.as_deref(), Some("203.0.113.7"));
        assert_eq!(report.public_port, Some(40000));
        assert_eq!(report.local_ip.as_deref(), Some("192.168.1.10"));
        assert_eq!(report.server_count, Some(2));

        // 旧字段必须彻底删除，前端契约不允许残留
        let json = serde_json::to_value(&report).expect("报告应可序列化");
        assert!(json.get("mapping_behavior").is_some());
        assert!(json.get("filtering_behavior").is_some());
        assert!(json.get("confidence").is_some());
        assert!(json.get("rfc5780").is_some());
        assert!(json.get("filter_state").is_none());
        assert!(json.get("filter_supported").is_none());
    }

    #[test]
    fn confidence_downgrades_without_rfc5780() {
        // 完成 RFC 5780 三测且过滤行为有结论 → high
        assert_eq!(
            confidence_of(
                "FULL_CONE",
                MappingBehavior::EndpointIndependent,
                FilteringBehavior::EndpointIndependent,
                true,
                1
            ),
            Confidence::High
        );
        // 只有多服务器交叉验证 → medium
        assert_eq!(
            confidence_of(
                "FULL_CONE",
                MappingBehavior::EndpointIndependent,
                FilteringBehavior::Unknown,
                false,
                3
            ),
            Confidence::Medium
        );
        // 单台服务器且没有过滤结论 → low
        assert_eq!(
            confidence_of(
                "UNKNOWN",
                MappingBehavior::EndpointIndependent,
                FilteringBehavior::Unknown,
                false,
                1
            ),
            Confidence::Low
        );
    }

    #[test]
    fn progress_total_is_runtime_value() {
        let seen: Arc<Mutex<Vec<NatProgress>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let emit: Emit = Arc::new(move |p: NatProgress| {
            sink.lock().expect("进度锁").push(p);
        });
        let mut progress = Progress::new(emit, 3);
        progress.push("socket", "本机 UDP", "ok", "已创建".to_string());
        // 计划变化后 total 必须随之变化，前端不得写死
        progress.total = 6;
        progress.push("mapping", "映射行为", "ok", "已取到".to_string());
        progress.finish();

        let events = seen.lock().expect("进度锁");
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].total, 3);
        assert_eq!(events[0].completed, 1);
        assert_eq!(events[1].total, 6);
        assert_eq!(events[1].completed, 2);
        let last = events.last().expect("done 事件");
        assert_eq!(last.phase, "done");
        assert_eq!(last.completed, last.total);
    }

    /// 联网探针：需要真实 UDP 出站，手工执行
    /// `cargo test --lib -- --ignored nat_live_probe --nocapture`
    #[tokio::test]
    #[ignore = "需要真实 UDP 出站，手工执行：cargo test --lib -- --ignored nat_live_probe --nocapture"]
    async fn nat_live_probe() {
        let cancel = Arc::new(AtomicBool::new(false));
        let emit: Emit = Arc::new(|_| {});
        let report = run(None, cancel, emit).await;

        println!("===== nat_live_probe =====");
        println!(
            "类型：{}（{}）严重级别={} 置信度={}",
            report.nat_type, report.type_label, report.severity, report.confidence
        );
        println!(
            "映射行为={} 过滤行为={} RFC5780={}",
            report.mapping_behavior, report.filtering_behavior, report.rfc5780
        );
        println!(
            "公网映射={:?}:{:?} 本机={:?}:{:?} CGNAT={} 私有地址={:?}",
            report.public_ip,
            report.public_port,
            report.local_ip,
            report.local_port,
            report.cgnat,
            report.local_private
        );
        println!(
            "服务器数={:?} 映射一致={} 端口保持={} 耗时={} ms",
            report.server_count,
            report.mapping_consistent,
            report.port_preserved,
            report.duration_ms
        );
        println!("结论：{}", report.detail);
        println!("建议：{}", report.suggestion);
        println!("测试步骤：");
        for test in &report.tests {
            println!("  [{}] {} - {}", test.state, test.label, test.detail);
        }
        println!("证据：");
        for item in &report.evidence {
            println!("  - {item}");
        }

        assert!(matches!(
            report.nat_type.as_str(),
            "OPEN"
                | "FULL_CONE"
                | "RESTRICTED"
                | "PORT_RESTRICTED"
                | "SYMMETRIC"
                | "BLOCKED"
                | "UNKNOWN"
        ));
    }
}
