use std::net::Ipv4Addr;
use std::os::windows::process::CommandExt;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 通过 netsh 写入静态 DNS。参数逐个传递，避免命令拼接带来的注入风险。
pub fn apply_static(adapter_name: &str, servers: &[String]) -> Result<(), String> {
    if servers.is_empty() {
        return Err("至少需要一个 DNS 服务器地址".into());
    }
    for s in servers {
        s.parse::<Ipv4Addr>()
            .map_err(|_| format!("非法 IPv4 地址: {s}"))?;
    }

    let primary = &servers[0];
    run_netsh(&[
        "interface".into(),
        "ipv4".into(),
        "set".into(),
        "dnsservers".into(),
        format!("name={adapter_name}"),
        "static".into(),
        primary.clone(),
        "primary".into(),
        "validate=no".into(),
    ])?;

    for (i, srv) in servers.iter().enumerate().skip(1) {
        run_netsh(&[
            "interface".into(),
            "ipv4".into(),
            "add".into(),
            "dnsservers".into(),
            format!("name={adapter_name}"),
            format!("address={srv}"),
            format!("index={}", i + 1),
            "validate=no".into(),
        ])?;
    }
    Ok(())
}

/// 恢复为自动获取（DHCP 下发的 DNS）
pub fn reset_to_dhcp(adapter_name: &str) -> Result<(), String> {
    run_netsh(&[
        "interface".into(),
        "ipv4".into(),
        "set".into(),
        "dnsservers".into(),
        format!("name={adapter_name}"),
        "source=dhcp".into(),
    ])
    .map(|_| ())
}

/// 清空系统解析缓存，确保新配置立即生效
pub fn flush_cache() -> Result<(), String> {
    let output = Command::new("ipconfig")
        .args(["/flushdns"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("无法调用 ipconfig: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "ipconfig /flushdns 执行失败，退出码 {:?}",
            output.status.code()
        ))
    }
}

fn run_netsh(args: &[String]) -> Result<String, String> {
    let output = Command::new("netsh")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("无法调用 netsh: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if detail.is_empty() {
            format!("netsh 执行失败，退出码 {:?}", output.status.code())
        } else {
            detail
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}
