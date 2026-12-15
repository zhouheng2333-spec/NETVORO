//! 系统代理探测：Clash 等工具在「系统代理」模式下只改 WinINET 代理设置，
//! 不会接管全局流量；Tauri/reqwest 默认不读 Windows 系统代理，因此需要显式读取并应用。

use reqwest::ClientBuilder;
#[cfg(windows)]
use reqwest::{NoProxy, Proxy};
#[cfg(windows)]
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(windows)]
use std::time::Duration;
#[cfg(windows)]
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};

#[cfg(windows)]
const IE_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// 读取当前系统代理地址（优先环境变量，其次 Windows「Internet 选项」代理设置）
#[cfg(windows)]
pub fn system_proxy_url() -> Option<String> {
    for key in [
        "ALL_PROXY",
        "all_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(value) = std::env::var(key) {
            let value = normalize(value.trim());
            if !value.is_empty() {
                return Some(value);
            }
        }
    }

    let enabled = read_u32("ProxyEnable").unwrap_or(0) == 1;
    if !enabled {
        return None;
    }
    let raw = read_string("ProxyServer")?;
    let picked = parse_server_list(raw.trim())?;
    Some(normalize(&picked))
}

/// 把系统代理应用到 reqwest 客户端；本地回环始终直连。
/// 代理端口连不上（Clash 已退出但系统代理设置残留）时退回直连，避免全部探测失败
#[cfg(windows)]
pub fn apply(builder: ClientBuilder) -> ClientBuilder {
    let Some(url) = system_proxy_url() else {
        return builder;
    };
    if !reachable(&url) {
        return builder;
    }
    match Proxy::all(&url) {
        Ok(proxy) => builder.proxy(proxy.no_proxy(NoProxy::from_string("localhost,127.0.0.1,::1"))),
        Err(_) => builder,
    }
}

/// Android 使用系统默认网络栈，不读取或写入桌面代理配置。
#[cfg(not(windows))]
pub fn apply(builder: ClientBuilder) -> ClientBuilder {
    builder
}

/// 代理地址是否真的在监听：解析 host:port 后做一次 300ms 的 TCP 连接
#[cfg(windows)]
fn reachable(url: &str) -> bool {
    let Some(addr) = host_port(url) else {
        return false;
    };
    let Ok(mut addrs) = addr.to_socket_addrs() else {
        return false;
    };
    addrs.any(|socket| TcpStream::connect_timeout(&socket, Duration::from_millis(300)).is_ok())
}

/// 从 `http://host:port` 之类的地址里取出 host:port
#[cfg(windows)]
fn host_port(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority
        .rsplit_once('@')
        .map(|(_, a)| a)
        .unwrap_or(authority);
    let authority = authority.trim();
    if authority.is_empty() {
        return None;
    }
    if authority.starts_with('[') {
        // IPv6 字面量：http://[::1]:7890
        return Some(authority.to_string());
    }
    if authority
        .rsplit_once(':')
        .is_some_and(|(_, port)| port.parse::<u16>().is_ok())
    {
        Some(authority.to_string())
    } else {
        Some(format!("{authority}:80"))
    }
}

#[cfg(windows)]
fn normalize(value: &str) -> String {
    let value = value.trim().trim_matches('"');
    if value.is_empty() {
        return String::new();
    }
    if value.contains("://") {
        return value.to_string();
    }
    format!("http://{value}")
}

/// 解析 `http=127.0.0.1:7890;https=127.0.0.1:7890` 或 `127.0.0.1:7890`
#[cfg(windows)]
fn parse_server_list(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    if !raw.contains('=') {
        return Some(raw.to_string());
    }
    let mut fallback: Option<String> = None;
    for entry in raw.split(';') {
        let mut parts = entry.splitn(2, '=');
        let scheme = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let addr = parts.next().unwrap_or("").trim();
        if addr.is_empty() {
            continue;
        }
        match scheme.as_str() {
            "https" => return Some(format!("http://{addr}")),
            "http" | "socks" | "socks5" if fallback.is_none() => {
                fallback = Some(format!("http://{addr}"))
            }
            _ => {}
        }
    }
    fallback
}

#[cfg(windows)]
fn read_string(name: &str) -> Option<String> {
    let data = read_raw(name)?;
    // 注册表字符串是 UTF-16LE（含结尾 0），不能直接按 UTF-8 读
    let text = if data.len() % 2 == 0 {
        let units: Vec<u16> = data
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&data).into_owned()
    };
    let text = text.trim_matches(char::from(0)).trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

#[cfg(windows)]
fn read_u32(name: &str) -> Option<u32> {
    let data = read_raw(name)?;
    if data.len() < 4 {
        return None;
    }
    Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
}

#[cfg(windows)]
fn read_raw(name: &str) -> Option<Vec<u8>> {
    let subkey: Vec<u16> = IE_SETTINGS
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let value: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut key);
        if status != 0 {
            return None;
        }
        let mut kind: u32 = 0;
        let mut size: u32 = 0;
        let mut status = RegQueryValueExW(
            key,
            value.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            std::ptr::null_mut(),
            &mut size,
        );
        if status != 0 || size == 0 {
            RegCloseKey(key);
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let mut written = size;
        status = RegQueryValueExW(
            key,
            value.as_ptr(),
            std::ptr::null_mut(),
            &mut kind,
            buf.as_mut_ptr(),
            &mut written,
        );
        RegCloseKey(key);
        if status != 0 {
            return None;
        }
        buf.truncate(written as usize);
        Some(buf)
    }
}
