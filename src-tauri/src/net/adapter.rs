#[cfg(windows)]
use crate::net::wifi;
use crate::net::wifi::WifiLink;
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::net::Ipv4Addr;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
#[cfg(windows)]
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_INCLUDE_PREFIX,
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
};
#[cfg(windows)]
use windows_sys::Win32::Networking::WinSock::SOCKET_ADDRESS;
#[cfg(windows)]
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};

const AF_INET_U16: u16 = 2;
/// GetAdaptersAddresses 使用 AF_UNSPEC（0）以同时获得 IPv4 网关与 DNS 列表，
/// 逐字段再按 AF_INET 过滤。
const AF_UNSPEC: u32 = 0;
const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_IEEE80211: u32 = 71;
const IF_TYPE_LOOPBACK: u32 = 24;
const IF_TYPE_TUNNEL: u32 = 131;
const IF_OPER_STATUS_UP: i32 = 1;
const FLAG_DHCP_ENABLED: u32 = 0x0004;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ipv4Entry {
    pub address: String,
    pub prefix_len: u8,
    pub is_apipa: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterInfo {
    /// 适配器唯一标识（AdapterName GUID 字符串）
    pub id: String,
    /// 面向用户的名称，例如「以太网」「WLAN」
    pub name: String,
    pub description: String,
    /// ethernet / wifi / other
    pub kind: String,
    pub if_index: u32,
    pub up: bool,
    pub dhcp: bool,
    pub ipv4: Vec<Ipv4Entry>,
    pub gateways: Vec<String>,
    pub dns: Vec<String>,
    /// DNS 是否为手动配置（false 表示由 DHCP 下发）
    pub dns_static: bool,
    pub link_speed_bps: u64,
    /// 物理地址（大写冒号分隔），无则为空串
    pub mac: String,
    /// Wi-Fi 关联详情，仅无线适配器且已连接时存在
    pub wifi: Option<WifiLink>,
}

impl AdapterInfo {
    pub fn primary_v4(&self) -> Option<&Ipv4Entry> {
        self.ipv4
            .iter()
            .find(|e| !e.is_apipa)
            .or_else(|| self.ipv4.first())
    }
}

/// 读取系统全部适配器（IPv4 视角），数据源为 IP Helper GetAdaptersAddresses。
#[cfg(windows)]
pub fn list_adapters() -> Result<Vec<AdapterInfo>, String> {
    let mut size: u32 = 16 * 1024;
    let mut buffer: Vec<u8> = Vec::new();
    let flags = GAA_FLAG_INCLUDE_PREFIX
        | GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST;

    loop {
        buffer.resize(size as usize, 0);
        let ret = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC,
                flags,
                std::ptr::null(),
                buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        };
        if ret == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if ret != NO_ERROR {
            return Err(format!("GetAdaptersAddresses 失败，错误码 {ret}"));
        }
        break;
    }

    let mut adapters = Vec::new();
    let mut cursor = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !cursor.is_null() {
        let info = unsafe { read_adapter(&*cursor) };
        if let Some(info) = info {
            adapters.push(info);
        }
        cursor = unsafe { (*cursor).Next as *const IP_ADAPTER_ADDRESSES_LH };
    }

    adapters.sort_by(|a, b| {
        b.up.cmp(&a.up)
            .then_with(|| kind_rank(&a.kind).cmp(&kind_rank(&b.kind)))
            .then_with(|| a.name.cmp(&b.name))
    });

    attach_wifi(&mut adapters);
    Ok(adapters)
}

#[cfg(target_os = "android")]
pub fn list_adapters() -> Result<Vec<AdapterInfo>, String> {
    super::android::list_adapters()
}

/// 仅在存在无线适配器时才打开 WLAN 客户端（避免纯有线机器上无谓地访问 wlansvc）
#[cfg(windows)]
fn attach_wifi(adapters: &mut [AdapterInfo]) {
    if !adapters.iter().any(|a| a.kind == "wifi") {
        return;
    }
    let Some(session) = wifi::WlanSession::open() else {
        return;
    };
    let links = session.links();
    for adapter in adapters.iter_mut() {
        if adapter.kind == "wifi" {
            adapter.wifi = links.get(&adapter.id).cloned();
        }
    }
}

#[cfg(windows)]
fn kind_rank(kind: &str) -> u8 {
    match kind {
        "ethernet" => 0,
        "wifi" => 1,
        _ => 2,
    }
}

/// 选出当前实际承载流量的适配器：优先物理网卡 + 有网关 + 有非 APIPA 地址，
/// 并排除 TUN/TAP/虚拟网卡（例如代理软件创建的虚拟适配器）。
pub fn active_adapter(adapters: &[AdapterInfo]) -> Option<&AdapterInfo> {
    adapters
        .iter()
        .filter(|a| a.up && a.kind != "tunnel" && a.kind != "loopback")
        .max_by_key(|a| preference(a))
}

fn preference(a: &AdapterInfo) -> i32 {
    let mut score = 0;
    if a.kind == "ethernet" || a.kind == "wifi" {
        score += 5;
    }
    if !a.gateways.is_empty() {
        score += 4;
    }
    if a.primary_v4().map(|e| !e.is_apipa).unwrap_or(false) {
        score += 3;
    }
    if !a.dns.is_empty() {
        score += 1;
    }
    if looks_virtual(&a.description) || looks_virtual(&a.name) {
        score -= 8;
    }
    score
}

fn looks_virtual(text: &str) -> bool {
    const KEYS: [&str; 14] = [
        "tap",
        "tun",
        "virtual",
        "vmware",
        "hyper-v",
        "vbox",
        "vpn",
        "meta",
        "clash",
        "wintun",
        "wireguard",
        "docker",
        "zerotier",
        "tailscale",
    ];
    let lower = text.to_lowercase();
    KEYS.iter().any(|k| lower.contains(k))
}

#[cfg(windows)]
unsafe fn read_adapter(p: &IP_ADAPTER_ADDRESSES_LH) -> Option<AdapterInfo> {
    let if_type = p.IfType;
    if if_type == IF_TYPE_LOOPBACK {
        return None;
    }
    let kind = match if_type {
        IF_TYPE_ETHERNET => "ethernet",
        IF_TYPE_IEEE80211 => "wifi",
        IF_TYPE_TUNNEL => "tunnel",
        _ => "other",
    };

    let name = wide_ptr_to_string(p.FriendlyName);
    if name.is_empty() {
        return None;
    }
    let description = wide_ptr_to_string(p.Description);
    let id = ansi_ptr_to_string(p.AdapterName);

    let mut ipv4 = Vec::new();
    let mut unicast = p.FirstUnicastAddress;
    while !unicast.is_null() {
        let node = &*unicast;
        if let Some(addr) = sockaddr_v4(&node.Address) {
            let is_apipa = addr.octets()[0] == 169 && addr.octets()[1] == 254;
            ipv4.push(Ipv4Entry {
                address: addr.to_string(),
                prefix_len: node.OnLinkPrefixLength,
                is_apipa,
            });
        }
        unicast = node.Next;
    }

    let mut gateways = Vec::new();
    let mut gw = p.FirstGatewayAddress;
    while !gw.is_null() {
        let node = &*gw;
        if let Some(addr) = sockaddr_v4(&node.Address) {
            gateways.push(addr.to_string());
        }
        gw = node.Next;
    }

    let mut dns = Vec::new();
    let mut dns_node = p.FirstDnsServerAddress;
    while !dns_node.is_null() {
        let node = &*dns_node;
        if let Some(addr) = sockaddr_v4(&node.Address) {
            dns.push(addr.to_string());
        }
        dns_node = node.Next;
    }

    let dns_static = dns_configured_statically(&id);

    Some(AdapterInfo {
        id,
        name,
        description,
        kind: kind.to_string(),
        if_index: p.Anonymous1.Anonymous.IfIndex,
        up: p.OperStatus as i32 == IF_OPER_STATUS_UP,
        dhcp: (p.Anonymous2.Flags & FLAG_DHCP_ENABLED) != 0,
        dns_static,
        ipv4,
        gateways,
        dns,
        link_speed_bps: p.ReceiveLinkSpeed,
        mac: mac_string(&p.PhysicalAddress, p.PhysicalAddressLength),
        wifi: None,
    })
}

/// 通过注册表判断 DNS 是否为手工配置：NameServer 非空即为静态配置，
/// 为空则说明由 DHCP 下发（DhcpNameServer）。这是还原配置时的依据。
#[cfg(windows)]
fn dns_configured_statically(adapter_id: &str) -> bool {
    if adapter_id.is_empty() {
        return false;
    }
    let subkey =
        format!("SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces\\{adapter_id}");
    read_reg_string(&subkey, "NameServer")
        .map(|v| !v.is_empty())
        .unwrap_or(false)
}

#[cfg(windows)]
fn read_reg_string(subkey: &str, value_name: &str) -> Option<String> {
    let subkey: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let value: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return None;
        }
        let mut kind: u32 = 0;
        let mut size: u32 = 0;
        let mut status = RegQueryValueExW(
            key,
            value.as_ptr(),
            std::ptr::null(),
            &mut kind,
            std::ptr::null_mut(),
            &mut size,
        );
        if status != 0 || size == 0 {
            RegCloseKey(key);
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        status = RegQueryValueExW(
            key,
            value.as_ptr(),
            std::ptr::null(),
            &mut kind,
            buf.as_mut_ptr(),
            &mut size,
        );
        RegCloseKey(key);
        if status != 0 {
            return None;
        }
        let utf16: Vec<u16> = buf
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|unit| *unit != 0)
            .collect();
        Some(String::from_utf16_lossy(&utf16).trim().to_string())
    }
}

#[cfg(windows)]
fn mac_string(bytes: &[u8; 8], len: u32) -> String {
    let len = (len as usize).min(bytes.len()).min(6);
    if len < 6 {
        return String::new();
    }
    bytes[..len]
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(windows)]
fn sockaddr_v4(addr: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    if addr.lpSockaddr.is_null() || addr.iSockaddrLength < 8 {
        return None;
    }
    unsafe {
        let base = addr.lpSockaddr as *const u8;
        let family = *(base as *const u16);
        if family != AF_INET_U16 {
            return None;
        }
        let o = [*base.add(4), *base.add(5), *base.add(6), *base.add(7)];
        Some(Ipv4Addr::new(o[0], o[1], o[2], o[3]))
    }
}

#[cfg(windows)]
fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
            if len > 4096 {
                break;
            }
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

#[cfg(windows)]
fn ansi_ptr_to_string(ptr: *const u8) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
            if len > 4096 {
                break;
            }
        }
        String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).to_string()
    }
}
