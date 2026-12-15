use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
#[cfg(windows)]
use windows_sys::Win32::NetworkManagement::IpHelper::{
    IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY,
};

#[cfg(windows)]
const IP_SUCCESS: u32 = 0;

/// 发送一个 ICMP Echo，返回往返时延（ms）。超时或失败返回 Err。
/// 该调用是阻塞的，异步上下文请用 `spawn_blocking` 包裹。
#[cfg(windows)]
pub fn icmp_ping(target: Ipv4Addr, timeout_ms: u32) -> Result<u32, String> {
    unsafe {
        let handle: HANDLE = IcmpCreateFile();
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err("无法创建 ICMP 句柄（可能被系统策略限制）".to_string());
        }

        let payload = [0x4eu8; 8];
        let reply_size = std::mem::size_of::<ICMP_ECHO_REPLY>() + payload.len() + 32;
        let mut reply = vec![0u8; reply_size];
        let destination = u32::from_be_bytes(target.octets());

        let count = IcmpSendEcho(
            handle,
            destination,
            payload.as_ptr() as *const core::ffi::c_void,
            payload.len() as u16,
            std::ptr::null(),
            reply.as_mut_ptr() as *mut core::ffi::c_void,
            reply_size as u32,
            timeout_ms,
        );

        let result = if count == 0 {
            Err("ICMP 无响应".to_string())
        } else {
            let echo = &*(reply.as_ptr() as *const ICMP_ECHO_REPLY);
            if echo.Status == IP_SUCCESS {
                Ok(echo.RoundTripTime)
            } else {
                Err(format!("ICMP 状态码 {}", echo.Status))
            }
        };

        IcmpCloseHandle(handle);
        result
    }
}

/// Android 普通应用无法直接发送 ICMP，使用网关常见 TCP 端口做真实连通性降级探测。
#[cfg(target_os = "android")]
pub fn icmp_ping(target: Ipv4Addr, timeout_ms: u32) -> Result<u32, String> {
    let started = Instant::now();
    let budget = Duration::from_millis(timeout_ms as u64);
    let mut last_error = String::new();
    for port in [53u16, 80, 443] {
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            break;
        }
        let addr = SocketAddr::from((target, port));
        match std::net::TcpStream::connect_timeout(&addr, remaining.min(Duration::from_millis(350)))
        {
            Ok(stream) => {
                drop(stream);
                return Ok(started.elapsed().as_millis() as u32);
            }
            Err(e) => last_error = e.to_string(),
        }
    }
    Err(format!(
        "Android 无 ICMP 权限，TCP 53/80/443 降级探测无响应{}",
        if last_error.is_empty() {
            String::new()
        } else {
            format!("：{last_error}")
        }
    ))
}

#[cfg(not(any(windows, target_os = "android")))]
pub fn icmp_ping(_target: Ipv4Addr, timeout_ms: u32) -> Result<u32, String> {
    let _ = timeout_ms;
    Err("当前平台不支持 ICMP 探测".to_string())
}

/// TCP 连接探测：用于判断目标端口是否可达（不发送任何业务数据）。
pub async fn tcp_probe(addr: SocketAddr, timeout_ms: u64) -> Result<u64, String> {
    let started = Instant::now();
    match tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        tokio::net::TcpStream::connect(addr),
    )
    .await
    {
        Ok(Ok(stream)) => {
            drop(stream);
            Ok(started.elapsed().as_millis() as u64)
        }
        Ok(Err(e)) => Err(format!("连接失败: {e}")),
        Err(_) => Err("连接超时".to_string()),
    }
}
