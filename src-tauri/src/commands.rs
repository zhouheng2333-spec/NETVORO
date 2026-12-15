use crate::error::{AppError, AppResult};
use crate::net::adapter::{self, AdapterInfo};
use crate::net::connectivity::{self, ConnProgress, ConnReport};
use crate::net::diagnose::{self, DiagnoseProgress, DiagnoseReport};
use crate::net::dns::{self, DnsCandidate};
#[cfg(windows)]
use crate::net::dns::{BenchConfig, BenchProgress, BenchReport};
use crate::net::lanscan::{self, LanProgress, LanReport};
use crate::net::linktest::{self, LinkDirection, LinkTestReport};
use crate::net::toolbox;
use crate::net::monitor::{self, LinkStatus};
use crate::net::speed::{self, SpeedProgress, SpeedReport};
use crate::net::stun::{self, NatProgress, NatReport};
use crate::state::AppState;
#[cfg(windows)]
use crate::state::DnsBackup;
use crate::state::LinkTestServer;
#[cfg(windows)]
use crate::sys::{dns_apply, privilege};
use serde::Serialize;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
#[cfg(windows)]
use tauri::WebviewWindow;
use tauri::{AppHandle, Emitter, Manager, State};
#[cfg(windows)]
use windows_sys::Win32::Foundation::RECT;
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetWindowRect, PostMessageW, SetWindowPos, ShowWindow, GA_ROOT, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_MINIMIZE, WM_CLOSE,
};

/// 手动最大化前的窗口位置尺寸（无边框窗口下 tao 的 maximize 不生效，需自行处理）
#[cfg(windows)]
static RESTORE_RECT: std::sync::Mutex<Option<(i32, i32, i32, i32)>> = std::sync::Mutex::new(None);

/// 窗口控制：无边框窗口由前端自绘标题栏，直接操作原生句柄以保证行为一致
#[cfg(windows)]
fn raw_hwnd(window: &WebviewWindow) -> Result<*mut core::ffi::c_void, String> {
    let hwnd = window.hwnd().map_err(|e| e.to_string())?;
    let raw = hwnd.0 as isize as *mut core::ffi::c_void;
    // 确保拿到的是顶层窗口句柄（WebView2 可能返回子窗口）
    let root = unsafe { GetAncestor(raw, GA_ROOT) };
    Ok(if root.is_null() { raw } else { root })
}

#[cfg(windows)]
#[tauri::command]
pub fn window_minimize(window: WebviewWindow) -> Result<(), String> {
    let raw = raw_hwnd(&window)? as usize;
    window
        .run_on_main_thread(move || unsafe {
            ShowWindow(raw as *mut core::ffi::c_void, SW_MINIMIZE);
        })
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
#[tauri::command]
pub fn window_toggle_maximize(window: WebviewWindow) -> Result<bool, String> {
    let hwnd = raw_hwnd(&window)?;
    let mut saved = RESTORE_RECT.lock().map_err(|e| e.to_string())?;

    if let Some((x, y, w, h)) = *saved {
        let raw = hwnd as usize;
        window
            .run_on_main_thread(move || unsafe {
                SetWindowPos(
                    raw as *mut core::ffi::c_void,
                    std::ptr::null_mut(),
                    x,
                    y,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            })
            .map_err(|e| e.to_string())?;
        *saved = None;
        return Ok(false);
    }

    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut rect);
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return Err("无法获取显示器工作区".to_string());
        }
        let work = info.rcWork;
        *saved = Some((
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ));
        let raw = hwnd as usize;
        window
            .run_on_main_thread(move || {
                SetWindowPos(
                    raw as *mut core::ffi::c_void,
                    std::ptr::null_mut(),
                    work.left,
                    work.top,
                    work.right - work.left,
                    work.bottom - work.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(true)
}

#[cfg(windows)]
#[tauri::command]
pub fn window_is_maximized() -> Result<bool, String> {
    let saved = RESTORE_RECT.lock().map_err(|e| e.to_string())?;
    Ok(saved.is_some())
}

#[cfg(windows)]
#[tauri::command]
pub fn window_close(window: WebviewWindow) -> Result<(), String> {
    let hwnd = raw_hwnd(&window)?;
    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    Ok(())
}

#[derive(Serialize)]
pub struct DnsSnapshot {
    pub adapters: Vec<AdapterInfo>,
    pub active_id: Option<String>,
    pub is_admin: bool,
    pub candidates: Vec<DnsCandidate>,
    pub version: String,
}

/// 首屏快照：适配器列表、当前活动网卡、权限状态与 DNS 候选
#[tauri::command]
pub async fn dns_snapshot() -> AppResult<DnsSnapshot> {
    let adapters = adapter::list_adapters()
        .map_err(|e| AppError::with_detail("ADAPTER_ENUM", "读取网卡列表失败", e))?;
    let active_id = adapter::active_adapter(&adapters).map(|a| a.id.clone());

    #[cfg(windows)]
    let candidates = {
        let mut candidates = dns::builtin_candidates();
        if let Some(active) = adapter::active_adapter(&adapters) {
            let builtin_ips: Vec<String> = candidates.iter().map(|c| c.ip.clone()).collect();
            for extra in dns::system_candidates(&active.dns) {
                if !builtin_ips.contains(&extra.ip) {
                    candidates.push(extra);
                }
            }
        }
        candidates
    };
    #[cfg(not(windows))]
    let candidates = Vec::new();

    Ok(DnsSnapshot {
        adapters,
        active_id,
        #[cfg(windows)]
        is_admin: privilege::is_admin(),
        #[cfg(not(windows))]
        is_admin: false,
        candidates,
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

/// 按用户选择从内置候选中筛选；未选择或交集为空时回退内置全集
#[cfg(windows)]
fn pick_candidates(builtin: Vec<DnsCandidate>, wanted: &[String]) -> Vec<DnsCandidate> {
    if wanted.is_empty() {
        return builtin;
    }
    let picked: Vec<DnsCandidate> = builtin
        .iter()
        .filter(|cand| wanted.iter().any(|ip| ip == &cand.ip))
        .cloned()
        .collect();
    if picked.is_empty() {
        builtin
    } else {
        picked
    }
}

/// 执行 DNS 多轮基准测试，过程通过 `dns://progress` 事件推送
#[cfg(windows)]
#[tauri::command]
pub async fn dns_benchmark(
    app: AppHandle,
    state: State<'_, AppState>,
    rounds: Option<u32>,
    candidates: Option<Vec<String>>,
) -> AppResult<BenchReport> {
    state.bench_cancel.store(false, Ordering::SeqCst);
    let cancel = state.bench_cancel.clone();

    let stored = state
        .dns_candidates
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    let wanted = candidates.filter(|list| !list.is_empty()).unwrap_or(stored);
    let selected = pick_candidates(dns::builtin_candidates(), &wanted);

    let cfg = BenchConfig {
        rounds: rounds.unwrap_or(dns::DEFAULT_ROUNDS),
        timeout_ms: 800,
        domains: Vec::new(),
        candidates: selected,
    };

    let handle = app.clone();
    let emit = Arc::new(move |progress: BenchProgress| {
        let _ = handle.emit("dns://progress", &progress);
    });

    let report = dns::run_benchmark(cfg, cancel, emit).await;
    Ok(report)
}

/// 取消正在进行的 DNS 测试
#[cfg(windows)]
#[tauri::command]
pub fn dns_cancel(state: State<'_, AppState>) {
    state.bench_cancel.store(true, Ordering::SeqCst);
}

#[cfg(windows)]
#[derive(Serialize)]
pub struct ApplyResult {
    pub adapter_name: String,
    pub applied: Vec<String>,
    pub verified: bool,
    pub actual: Vec<String>,
}

/// 将选定 DNS 写入系统：先备份再写入，写后回读校验
#[cfg(windows)]
#[tauri::command]
pub async fn dns_apply(
    state: State<'_, AppState>,
    adapter_id: String,
    servers: Vec<String>,
) -> AppResult<ApplyResult> {
    if !privilege::is_admin() {
        return Err(AppError::new(
            "NEED_ADMIN",
            "修改系统 DNS 需要管理员权限，请以管理员身份重启后再试",
        ));
    }
    if servers.is_empty() {
        return Err(AppError::new("BAD_ARGS", "未选择任何 DNS 服务器"));
    }

    let adapters = adapter::list_adapters()
        .map_err(|e| AppError::with_detail("ADAPTER_ENUM", "读取网卡列表失败", e))?;
    let target = adapters
        .iter()
        .find(|a| a.id == adapter_id)
        .ok_or_else(|| AppError::new("ADAPTER_NOT_FOUND", "未找到目标网卡，请刷新后重试"))?;

    let servers: Vec<String> = servers
        .into_iter()
        .filter(|s| s.parse::<std::net::Ipv4Addr>().is_ok())
        .collect();
    if servers.is_empty() {
        return Err(AppError::new("BAD_ARGS", "DNS 地址格式不合法"));
    }

    {
        let mut guard = state
            .backups
            .lock()
            .map_err(|_| AppError::new("STATE_LOCK", "状态锁不可用"))?;
        guard.entry(target.id.clone()).or_insert_with(|| DnsBackup {
            adapter_name: target.name.clone(),
            servers: target.dns.clone(),
            dhcp: !target.dns_static,
            applied: Vec::new(),
        });
    }

    dns_apply::apply_static(&target.name, &servers)
        .map_err(|e| AppError::with_detail("APPLY_FAILED", "写入 DNS 失败", e))?;
    let _ = dns_apply::flush_cache();

    let refreshed = adapter::list_adapters().unwrap_or_default();
    let actual = refreshed
        .iter()
        .find(|a| a.id == target.id)
        .map(|a| a.dns.clone())
        .unwrap_or_default();
    let verified = servers.iter().all(|s| actual.contains(s));

    if !verified {
        return Err(AppError::with_detail(
            "APPLY_UNVERIFIED",
            "DNS 已提交但回读校验未通过，系统可能仍在协商中",
            format!("期望: {:?}，实际: {:?}", servers, actual),
        ));
    }

    if let Ok(mut guard) = state.backups.lock() {
        if let Some(entry) = guard.get_mut(&target.id) {
            entry.applied = servers.clone();
        }
    }

    Ok(ApplyResult {
        adapter_name: target.name.clone(),
        applied: servers,
        verified,
        actual,
    })
}

/// 还原到修改前的 DNS 配置（或恢复自动获取）
#[cfg(windows)]
#[tauri::command]
pub async fn dns_restore(state: State<'_, AppState>, adapter_id: String) -> AppResult<ApplyResult> {
    if !privilege::is_admin() {
        return Err(AppError::new(
            "NEED_ADMIN",
            "还原 DNS 需要管理员权限，请以管理员身份重启后再试",
        ));
    }

    let backup = {
        let guard = state
            .backups
            .lock()
            .map_err(|_| AppError::new("STATE_LOCK", "状态锁不可用"))?;
        guard.get(&adapter_id).cloned()
    }
    .ok_or_else(|| {
        AppError::new(
            "NO_BACKUP",
            "没有可还原的 DNS 备份（可能本次启动未修改过 DNS）",
        )
    })?;

    if backup.dhcp {
        dns_apply::reset_to_dhcp(&backup.adapter_name)
            .map_err(|e| AppError::with_detail("RESTORE_FAILED", "恢复自动获取失败", e))?;
    } else if backup.servers.is_empty() {
        dns_apply::reset_to_dhcp(&backup.adapter_name)
            .map_err(|e| AppError::with_detail("RESTORE_FAILED", "恢复自动获取失败", e))?;
    } else {
        dns_apply::apply_static(&backup.adapter_name, &backup.servers)
            .map_err(|e| AppError::with_detail("RESTORE_FAILED", "还原 DNS 失败", e))?;
    }
    let _ = dns_apply::flush_cache();

    let refreshed = adapter::list_adapters().unwrap_or_default();
    let actual = refreshed
        .iter()
        .find(|a| a.id == adapter_id)
        .map(|a| a.dns.clone())
        .unwrap_or_default();

    if let Ok(mut guard) = state.backups.lock() {
        guard.remove(&adapter_id);
    }

    Ok(ApplyResult {
        adapter_name: backup.adapter_name,
        applied: backup.servers,
        verified: true,
        actual,
    })
}

/// 首屏链路快照（与 `link://status` 事件同结构），用于订阅建立前的初始渲染
#[tauri::command]
pub async fn link_snapshot() -> AppResult<LinkStatus> {
    monitor::snapshot(0).map_err(|e| AppError::with_detail("ADAPTER_ENUM", "读取链路状态失败", e))
}

/// 执行分层诊断，过程通过 `diagnose://progress` 事件逐步推送
#[tauri::command]
pub async fn net_diagnose(
    app: AppHandle,
    state: State<'_, AppState>,
    adapter_id: Option<String>,
) -> AppResult<DiagnoseReport> {
    state.diag_cancel.store(false, Ordering::SeqCst);
    let cancel = state.diag_cancel.clone();
    let handle = app.clone();
    let emit: diagnose::Emit = Arc::new(move |progress: DiagnoseProgress| {
        let _ = handle.emit(diagnose::EVENT_DIAG, &progress);
    });
    Ok(diagnose::run(adapter_id, cancel, emit).await)
}

/// 取消正在执行的分层诊断
#[tauri::command]
pub fn net_diagnose_cancel(state: State<'_, AppState>) {
    state.diag_cancel.store(true, Ordering::SeqCst);
}

#[cfg(windows)]
#[derive(Serialize)]
pub struct RenewResult {
    pub ipv4: Vec<String>,
}

/// 续租 DHCP：执行 ipconfig /renew 后回读网卡地址
#[cfg(windows)]
#[tauri::command]
pub async fn net_renew_ip() -> AppResult<RenewResult> {
    let output = tokio::task::spawn_blocking(|| {
        std::process::Command::new("ipconfig")
            .arg("/renew")
            .creation_flags(0x0800_0000)
            .output()
    })
    .await
    .map_err(|e| AppError::with_detail("RENEW_FAILED", "续租任务异常", e.to_string()))?
    .map_err(|e| {
        AppError::with_detail("RENEW_FAILED", "无法执行 ipconfig /renew", e.to_string())
    })?;

    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Err(AppError::with_detail(
            "RENEW_FAILED",
            "续租失败，可能需要管理员权限或 DHCP 服务器不可用",
            detail,
        ));
    }

    let adapters = adapter::list_adapters().unwrap_or_default();
    let ipv4 = adapters
        .iter()
        .filter(|a| a.up)
        .filter_map(|a| a.primary_v4().map(|e| e.address.clone()))
        .collect();
    Ok(RenewResult { ipv4 })
}

/// 清空 DNS 解析缓存
#[cfg(windows)]
#[tauri::command]
pub fn dns_flush() -> AppResult<()> {
    dns_apply::flush_cache().map_err(|e| AppError::with_detail("DNS_FLUSH", "刷新 DNS 缓存失败", e))
}

/// 扫描同网段设备，过程通过 `lanscan://progress` 推送
#[tauri::command]
pub async fn lan_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    adapter_id: Option<String>,
) -> AppResult<LanReport> {
    state.lan_cancel.store(false, Ordering::SeqCst);
    let cancel = state.lan_cancel.clone();
    let handle = app.clone();
    let emit: lanscan::Emit = Arc::new(move |progress: LanProgress| {
        let _ = handle.emit(lanscan::EVENT_LAN, &progress);
    });
    lanscan::run(adapter_id, cancel, emit)
        .await
        .map_err(|e| AppError::with_detail("LAN_SCAN", "局域网扫描失败", e))
}

/// 取消正在进行的局域网扫描
#[tauri::command]
pub fn lan_cancel(state: State<'_, AppState>) {
    state.lan_cancel.store(true, Ordering::SeqCst);
}

/// 执行 NAT 类型检测，过程通过 `nat://progress` 推送
#[tauri::command]
pub async fn nat_detect(
    app: AppHandle,
    state: State<'_, AppState>,
    adapter_id: Option<String>,
) -> AppResult<NatReport> {
    state.nat_cancel.store(false, Ordering::SeqCst);
    let cancel = state.nat_cancel.clone();
    let handle = app.clone();
    let emit: stun::Emit = Arc::new(move |progress: NatProgress| {
        let _ = handle.emit(stun::EVENT_NAT, &progress);
    });
    Ok(stun::run(adapter_id, cancel, emit).await)
}

/// 取消正在进行的 NAT 检测
#[tauri::command]
pub fn nat_cancel(state: State<'_, AppState>) {
    state.nat_cancel.store(true, Ordering::SeqCst);
}

/// 解析本次测速的上下行预算：显式参数优先，缺省回落到已同步的设置值，
/// 两者都统一按设置页允许范围夹紧，避免命令层/引擎层上下限漂移
fn resolve_speed_budget(state: &AppState, down_ms: Option<u64>, up_ms: Option<u64>) -> (u64, u64) {
    let down = down_ms.unwrap_or_else(|| state.speed_down_ms.load(Ordering::Relaxed));
    let up = up_ms.unwrap_or_else(|| state.speed_up_ms.load(Ordering::Relaxed));
    (
        down.clamp(speed::MIN_DOWN_MS, speed::MAX_DOWN_MS),
        up.clamp(speed::MIN_UP_MS, speed::MAX_UP_MS),
    )
}

/// 执行网络测速，过程通过 `speed://progress` 推送
/// `node_id` 为前端锁定/指定的 speedtest.cn 节点 id；为 None 时自动优选，
/// 指定节点不可用时引擎会回落到自动最优并在报告 degraded 中说明
#[tauri::command]
pub async fn speed_run(
    app: AppHandle,
    state: State<'_, AppState>,
    down_ms: Option<u64>,
    up_ms: Option<u64>,
    node_id: Option<String>,
) -> AppResult<SpeedReport> {
    state.speed_cancel.store(false, Ordering::SeqCst);
    let cancel = state.speed_cancel.clone();
    let (down, up) = resolve_speed_budget(&state, down_ms, up_ms);
    let handle = app.clone();
    let emit: speed::Emit = Arc::new(move |progress: SpeedProgress| {
        let _ = handle.emit(speed::EVENT_SPEED, &progress);
    });
    Ok(speed::run(cancel, emit, down, up, node_id).await)
}

/// 取消正在进行的测速
#[tauri::command]
pub fn speed_cancel(state: State<'_, AppState>) {
    state.speed_cancel.store(true, Ordering::SeqCst);
}

/// 执行网络连通性测试，过程通过 `connectivity://progress` 推送
#[tauri::command]
pub async fn connectivity_run(app: AppHandle, state: State<'_, AppState>) -> AppResult<ConnReport> {
    state.connectivity_cancel.store(false, Ordering::SeqCst);
    let cancel = state.connectivity_cancel.clone();
    let handle = app.clone();
    let emit: connectivity::Emit = Arc::new(move |progress: ConnProgress| {
        let _ = handle.emit(connectivity::EVENT_CONN, &progress);
    });
    Ok(connectivity::run(cancel, emit).await)
}

/// 取消正在进行的连通性测试
#[tauri::command]
pub fn connectivity_cancel(state: State<'_, AppState>) {
    state.connectivity_cancel.store(true, Ordering::SeqCst);
}

/// 同步前端设置到后端：链路采样周期、测速时长、DNS 候选
#[tauri::command]
pub fn settings_apply(
    state: State<'_, AppState>,
    refresh_ms: u64,
    speed_down_ms: u64,
    speed_up_ms: u64,
    dns_candidates: Vec<String>,
) -> AppResult<()> {
    state.refresh_ms.store(
        refresh_ms.clamp(crate::state::MIN_REFRESH_MS, crate::state::MAX_REFRESH_MS),
        Ordering::Relaxed,
    );
    state.speed_down_ms.store(
        speed_down_ms.clamp(speed::MIN_DOWN_MS, speed::MAX_DOWN_MS),
        Ordering::Relaxed,
    );
    state.speed_up_ms.store(
        speed_up_ms.clamp(speed::MIN_UP_MS, speed::MAX_UP_MS),
        Ordering::Relaxed,
    );

    let valid: Vec<String> = dns_candidates
        .into_iter()
        .filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
        .collect();
    if let Ok(mut guard) = state.dns_candidates.lock() {
        *guard = valid;
    }
    Ok(())
}

/// 以管理员身份重启当前程序（用于获取修改系统设置的权限）
#[cfg(windows)]
#[tauri::command]
pub fn app_relaunch_elevated(app: AppHandle) -> AppResult<()> {
    privilege::relaunch_as_admin()
        .map_err(|e| AppError::with_detail("ELEVATE_FAILED", "提权失败", e))?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod settings_budget_tests {
    use super::*;

    fn state_with(down_ms: u64, up_ms: u64) -> AppState {
        let state = AppState::new();
        state.speed_down_ms.store(down_ms, Ordering::Relaxed);
        state.speed_up_ms.store(up_ms, Ordering::Relaxed);
        state
    }

    /// 未显式传参时回落到 settings_apply 写入的 state 值
    #[test]
    fn settings_budget_falls_back_to_state() {
        assert_eq!(
            resolve_speed_budget(&state_with(5_000, 3_000), None, None),
            (5_000, 3_000)
        );
        assert_eq!(
            resolve_speed_budget(&state_with(8_000, 6_000), None, None),
            (8_000, 6_000)
        );
    }

    /// 显式参数与设置页滑杆范围一致，越界值被夹紧而不是静默放大
    #[test]
    fn settings_budget_clamps_out_of_range_values() {
        assert_eq!(
            resolve_speed_budget(&state_with(5_000, 3_000), Some(20_000), Some(20_000)),
            (speed::MAX_DOWN_MS, speed::MAX_UP_MS)
        );
        assert_eq!(
            resolve_speed_budget(&state_with(5_000, 3_000), Some(1_000), Some(500)),
            (speed::MIN_DOWN_MS, speed::MIN_UP_MS)
        );
    }

    /// 显式参数优先于 state，但同样夹紧到设置页范围内
    #[test]
    fn settings_budget_prefers_explicit_args() {
        let state = state_with(8_000, 6_000);
        assert_eq!(
            resolve_speed_budget(&state, Some(4_000), Some(3_000)),
            (4_000, 3_000)
        );
        assert_eq!(
            resolve_speed_budget(&state, Some(6_500), None),
            (6_500, 6_000)
        );
    }
}

// ===== 命令扩展区（并行开发，各自只在自己的区块内追加；invoke_handler 注册统一由主智能体完成） =====
// --- [B] 提权交互 ---

/// 实时查询当前进程是否具备管理员权限（前端在进入 DNS 页、窗口重新聚焦时刷新）
#[cfg(windows)]
#[tauri::command]
pub fn app_is_admin() -> bool {
    privilege::is_admin()
}

// --- [C] 局域网扫描 ---

// --- [E] 测速 ---

#[derive(Serialize)]
pub struct LinkTestServerStatus {
    pub running: bool,
    pub port: u16,
    pub addresses: Vec<String>,
    pub active_tests: usize,
    /// 简单模式下对端需要输入的连接码；未运行时为 None
    pub code: Option<u32>,
}

fn linktest_addresses() -> Vec<String> {
    let mut addresses: Vec<String> = adapter::list_adapters()
        .unwrap_or_default()
        .into_iter()
        .filter(|adapter| adapter.up)
        .flat_map(|adapter| adapter.ipv4)
        .filter(|entry| !entry.is_apipa)
        .map(|entry| entry.address)
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}

fn read_linktest_server_status(state: &AppState) -> AppResult<LinkTestServerStatus> {
    let guard = state
        .linktest_server
        .lock()
        .map_err(|_| AppError::new("STATE_LOCK", "链路实测服务端状态锁不可用"))?;
    let (running, port, active_tests, code) = guard
        .as_ref()
        .map(|server| {
            (
                !server.task.is_finished(),
                server.port,
                server.active.load(Ordering::Relaxed),
                Some(server.code),
            )
        })
        .unwrap_or((false, linktest::DEFAULT_PORT, 0, None));
    Ok(LinkTestServerStatus {
        running,
        port,
        addresses: linktest_addresses(),
        active_tests,
        code,
    })
}

/// 启动 NETVORO 自有协议服务端，监听所有本机 IPv4 地址。
#[tauri::command]
pub async fn linktest_server_start(
    state: State<'_, AppState>,
    port: Option<u16>,
) -> AppResult<LinkTestServerStatus> {
    if port == Some(0) {
        return Err(AppError::new("BAD_ARGS", "链路实测端口不能为 0"));
    }

    let previous = {
        let mut guard = state
            .linktest_server
            .lock()
            .map_err(|_| AppError::new("STATE_LOCK", "链路实测服务端状态锁不可用"))?;
        if guard
            .as_ref()
            .is_some_and(|server| !server.task.is_finished())
        {
            return Err(AppError::new(
                "LINKTEST_SERVER_RUNNING",
                "链路实测服务端已在运行",
            ));
        }
        guard.take()
    };
    if let Some(server) = previous {
        server.stop.store(true, Ordering::SeqCst);
        let _ = server.task.await;
        let _ = server.discovery.await;
    }

    let (port, listener) = match port {
        Some(port) => {
            let listener =
                tokio::net::TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port))
                    .await
                    .map_err(|e| {
                        AppError::with_detail(
                            "LINKTEST_BIND",
                            format!("无法监听链路实测端口 {port}"),
                            e.to_string(),
                        )
                    })?;
            (port, listener)
        }
        None => {
            // 简单模式随机挑选端口，避免多台设备都占用同一个默认端口导致发现歧义
            let mut bound = None;
            for _ in 0..16 {
                let candidate = 45200 + (rand::random::<u16>() % 800);
                if let Ok(listener) =
                    tokio::net::TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, candidate))
                        .await
                {
                    bound = Some((candidate, listener));
                    break;
                }
            }
            bound.ok_or_else(|| AppError::new("LINKTEST_BIND", "无法找到可用的链路实测端口"))?
        }
    };
    let code = 100_000 + rand::random::<u32>() % 900_000;
    let discovery_socket = tokio::net::UdpSocket::bind((
        std::net::Ipv4Addr::UNSPECIFIED,
        linktest::DISCOVERY_PORT,
    ))
    .await
    .map_err(|e| {
        AppError::with_detail(
            "LINKTEST_DISCOVERY_BIND",
            format!(
                "无法监听连接码发现端口 {}",
                linktest::DISCOVERY_PORT
            ),
            e.to_string(),
        )
    })?;
    let stop = Arc::new(AtomicBool::new(false));
    let active = Arc::new(AtomicUsize::new(0));
    let task = tokio::spawn(linktest::serve(
        listener,
        Arc::clone(&stop),
        Arc::clone(&active),
    ));
    let discovery = tokio::spawn(linktest::serve_discovery(
        discovery_socket,
        Arc::clone(&stop),
        code,
        port,
    ));
    {
        let mut guard = state
            .linktest_server
            .lock()
            .map_err(|_| AppError::new("STATE_LOCK", "链路实测服务端状态锁不可用"))?;
        *guard = Some(LinkTestServer {
            port,
            code,
            stop,
            active,
            task,
            discovery,
        });
    }
    read_linktest_server_status(&state)
}

/// 停止监听并中止仍在执行的连接，等待服务端任务退出后再返回。
#[tauri::command]
pub async fn linktest_server_stop(state: State<'_, AppState>) -> AppResult<LinkTestServerStatus> {
    let server = {
        let mut guard = state
            .linktest_server
            .lock()
            .map_err(|_| AppError::new("STATE_LOCK", "链路实测服务端状态锁不可用"))?;
        guard.take()
    };
    if let Some(mut server) = server {
        server.stop.store(true, Ordering::SeqCst);
        if tokio::time::timeout(std::time::Duration::from_secs(2), &mut server.task)
            .await
            .is_err()
        {
            server.task.abort();
            let _ = server.task.await;
        }
        if tokio::time::timeout(std::time::Duration::from_secs(2), &mut server.discovery)
            .await
            .is_err()
        {
            server.discovery.abort();
            let _ = server.discovery.await;
        }
    }
    read_linktest_server_status(&state)
}

#[tauri::command]
pub fn linktest_server_status(state: State<'_, AppState>) -> AppResult<LinkTestServerStatus> {
    read_linktest_server_status(&state)
}

/// 同网段发现用的广播目标：全局广播 + 各活动网卡的有向广播地址。
fn linktest_broadcast_targets() -> Vec<std::net::Ipv4Addr> {
    use std::net::Ipv4Addr;
    let mut targets = vec![Ipv4Addr::BROADCAST];
    for adapter in adapter::list_adapters().unwrap_or_default() {
        if !adapter.up {
            continue;
        }
        for entry in adapter.ipv4.iter().filter(|entry| !entry.is_apipa) {
            if let Ok(ip) = entry.address.parse::<Ipv4Addr>() {
                let prefix = entry.prefix_len.min(32) as u32;
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - prefix)
                };
                targets.push(Ipv4Addr::from(u32::from(ip) | !mask));
            }
        }
    }
    targets.sort();
    targets.dedup();
    targets
}

#[derive(Serialize)]
pub struct LinkTestDiscoverResult {
    pub host: String,
    pub port: u16,
    pub rtt_ms: Option<u64>,
}

/// 通过连接码（或端口）在同网段广播发现服务端。
#[tauri::command]
pub async fn linktest_discover(key: u32) -> Result<LinkTestDiscoverResult, String> {
    if key == 0 {
        return Err("请输入服务端显示的连接码或端口".to_string());
    }
    let targets = linktest_broadcast_targets();
    let (address, rtt) = linktest::discover(
        key,
        &targets,
        linktest::DISCOVERY_PORT,
        linktest::DISCOVERY_TIMEOUT,
    )
    .await?;
    Ok(LinkTestDiscoverResult {
        host: address.ip().to_string(),
        port: address.port(),
        rtt_ms: Some(rtt),
    })
}

// ===================== Wi-Fi 热力图 =====================

#[derive(Serialize)]
pub struct WifiSignal {
    pub ssid: String,
    pub bssid: String,
    /// 接收信号强度（dBm）
    pub rssi_dbm: i32,
    /// 信号质量 0-100
    pub signal: u32,
    pub phy: String,
}

/// 读取当前已连接 Wi-Fi 的实时信号，供热力图采点使用。
#[tauri::command]
pub async fn wifi_signal() -> Result<WifiSignal, String> {
    let adapters = tokio::task::spawn_blocking(adapter::list_adapters)
        .await
        .map_err(|e| format!("线程异常: {e}"))?
        .map_err(|e| format!("读取 Wi-Fi 状态失败: {e}"))?;
    let wifi = adapters
        .iter()
        .filter(|adapter| adapter.up)
        .filter_map(|adapter| {
            adapter
                .wifi
                .as_ref()
                .map(|wifi| (adapter.kind.as_str(), wifi))
        })
        .find(|(kind, _)| *kind == "wifi")
        .or_else(|| {
            adapters
                .iter()
                .filter(|adapter| adapter.up)
                .find_map(|adapter| adapter.wifi.as_ref())
                .map(|wifi| ("other", wifi))
        })
        .map(|(_, wifi)| wifi);
    let Some(wifi) = wifi else {
        return Err("当前设备未连接 Wi-Fi，无法读取信号强度".to_string());
    };
    if wifi.ssid.starts_with("未知") || (wifi.signal == 0 && wifi.rssi_dbm == 0) {
        return Err(
            "无法读取 Wi-Fi 信号：请在系统设置中授予 NETVORO 定位/附近设备权限，并开启系统定位"
                .to_string(),
        );
    }
    Ok(WifiSignal {
        ssid: wifi.ssid.clone(),
        bssid: wifi.bssid.clone(),
        rssi_dbm: wifi.rssi_dbm,
        signal: wifi.signal,
        phy: wifi.phy.clone(),
    })
}

const HEATMAP_PROJECT_FILE: &str = "heatmap-project.json";
const MAX_HEATMAP_PROJECT_BYTES: usize = 20 * 1024 * 1024;

fn heatmap_project_path(app: &AppHandle) -> AppResult<std::path::PathBuf> {
    let dir = app.path().app_data_dir().map_err(|e| {
        AppError::with_detail("HEATMAP_PATH", "无法定位应用数据目录", e.to_string())
    })?;
    std::fs::create_dir_all(&dir).map_err(|e| {
        AppError::with_detail("HEATMAP_DIR", "无法创建应用数据目录", e.to_string())
    })?;
    Ok(dir.join(HEATMAP_PROJECT_FILE))
}

#[tauri::command]
pub fn heatmap_project_save(app: AppHandle, data: String) -> AppResult<()> {
    if data.len() > MAX_HEATMAP_PROJECT_BYTES {
        return Err(AppError::new(
            "HEATMAP_TOO_LARGE",
            "热力图工程超过 20MB，请换用更小的户型图",
        ));
    }
    let path = heatmap_project_path(&app)?;
    std::fs::write(&path, data).map_err(|e| {
        AppError::with_detail("HEATMAP_SAVE", "保存热力图工程失败", e.to_string())
    })
}

#[tauri::command]
pub fn heatmap_project_load(app: AppHandle) -> AppResult<Option<String>> {
    let path = heatmap_project_path(&app)?;
    if !path.exists() {
        return Ok(None);
    }
    std::fs::read_to_string(&path)
        .map(Some)
        .map_err(|e| AppError::with_detail("HEATMAP_LOAD", "读取热力图工程失败", e.to_string()))
}

const MAX_HEATMAP_EXPORT_BYTES: usize = 32 * 1024 * 1024;

fn decode_png_data_url(data: &str) -> AppResult<Vec<u8>> {
    let encoded = data
        .trim()
        .strip_prefix("data:image/png;base64,")
        .ok_or_else(|| AppError::new("HEATMAP_EXPORT_FORMAT", "导出数据不是 PNG 图片"))?;
    if encoded.len() > MAX_HEATMAP_EXPORT_BYTES * 4 / 3 + 16 {
        return Err(AppError::new(
            "HEATMAP_EXPORT_TOO_LARGE",
            "导出图片过大，请换用更小的户型图",
        ));
    }
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|e| {
            AppError::with_detail("HEATMAP_EXPORT_BASE64", "导出图片解码失败", e.to_string())
        })
}

fn safe_export_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(80)
        .collect();
    if cleaned.is_empty() {
        "netvoro-heatmap".to_string()
    } else {
        cleaned
    }
}

/// 将前端合成好的热力图 PNG 保存到用户可见的位置，返回保存路径。
#[tauri::command]
pub fn heatmap_export(app: AppHandle, data: String, name: String) -> AppResult<String> {
    let bytes = decode_png_data_url(&data)?;
    let file_name = format!("{}.png", safe_export_name(&name));

    #[cfg(windows)]
    {
        let base = app.path().picture_dir().map_err(|e| {
            AppError::with_detail("HEATMAP_EXPORT_DIR", "无法定位系统图片目录", e.to_string())
        })?;
        let dir = base.join("NETVORO");
        std::fs::create_dir_all(&dir).map_err(|e| {
            AppError::with_detail("HEATMAP_EXPORT_DIR", "无法创建导出目录", e.to_string())
        })?;
        let path = dir.join(&file_name);
        std::fs::write(&path, &bytes).map_err(|e| {
            AppError::with_detail("HEATMAP_EXPORT_WRITE", "写入导出图片失败", e.to_string())
        })?;
        Ok(path.display().to_string())
    }

    #[cfg(target_os = "android")]
    {
        let _ = app;
        crate::net::android::save_png_to_gallery(&bytes, &file_name)
            .map_err(|e| AppError::with_detail("HEATMAP_EXPORT_ANDROID", "保存到相册失败", e))
    }

    #[cfg(not(any(windows, target_os = "android")))]
    {
        let _ = (&app, &bytes, &file_name);
        Err(AppError::new(
            "HEATMAP_EXPORT_UNSUPPORTED",
            "当前平台不支持导出图片",
        ))
    }
}

/// 运行上传、下载或顺序双向 TCP 链路实测，进度通过 `linktest://progress` 推送。
#[tauri::command]
pub async fn linktest_run(
    app: AppHandle,
    state: State<'_, AppState>,
    host: String,
    port: Option<u16>,
    duration_ms: Option<u64>,
    direction: Option<String>,
) -> AppResult<LinkTestReport> {
    state.linktest_cancel.store(false, Ordering::SeqCst);
    let cancel = Arc::clone(&state.linktest_cancel);
    let handle = app.clone();
    let emit: linktest::Emit = Arc::new(move |progress| {
        let _ = handle.emit(linktest::EVENT_LINKTEST, &progress);
    });
    linktest::run_client(
        host,
        port.unwrap_or(linktest::DEFAULT_PORT),
        duration_ms.unwrap_or(10_000),
        LinkDirection::parse(direction.as_deref()),
        cancel,
        emit,
    )
    .await
    .map_err(|e| AppError::with_detail("LINKTEST_RUN", "链路实测失败", e))
}

#[tauri::command]
pub fn linktest_cancel(state: State<'_, AppState>) {
    state.linktest_cancel.store(true, Ordering::SeqCst);
}

// ===================== 工具箱（断网排障进阶工具） =====================

#[tauri::command]
pub async fn toolbox_long_ping(
    app: AppHandle,
    state: State<'_, AppState>,
    target: String,
    duration_s: u64,
) -> Result<toolbox::PingReport, String> {
    state.toolbox_cancel.store(false, Ordering::SeqCst);
    let cancel = Arc::clone(&state.toolbox_cancel);
    let handle = app.clone();
    let emit: toolbox::PingEmit = Arc::new(move |progress| {
        let _ = handle.emit(toolbox::EVENT_PING, &progress);
    });
    let duration = duration_s.clamp(10, 600);
    toolbox::long_ping(&target, duration, cancel, emit).await
}

#[tauri::command]
pub fn toolbox_cancel(state: State<'_, AppState>) -> Result<(), String> {
    state.toolbox_cancel.store(true, Ordering::SeqCst);
    Ok(())
}

#[tauri::command]
pub async fn toolbox_tracert(
    state: State<'_, AppState>,
    target: String,
    max_hops: Option<u32>,
    timeout_ms: Option<u64>,
) -> Result<toolbox::TraceReport, String> {
    let max_hops = max_hops.unwrap_or(12).clamp(1, 30);
    let timeout_ms = timeout_ms.unwrap_or(1000).clamp(200, 5000);
    state.toolbox_cancel.store(false, Ordering::SeqCst);
    let cancel = Arc::clone(&state.toolbox_cancel);
    let t = target.clone();
    let (hops, cancelled) = tokio::task::spawn_blocking(move || {
        toolbox::run_tracert_with_cancel(&t, max_hops, timeout_ms, Some(cancel))
    })
    .await
    .map_err(|e| format!("线程异常: {e}"))??;
    let fault = toolbox::first_timed_out_hop(&hops);
    Ok(toolbox::TraceReport {
        target,
        hops,
        fault_hop: fault,
        cancelled,
    })
}

#[tauri::command]
pub async fn toolbox_port_check(host: String, port: u16) -> Result<toolbox::PortCheckResult, String> {
    toolbox::port_check(&host, port).await
}

#[tauri::command]
pub async fn toolbox_nslookup(
    domain: String,
    server: Option<String>,
) -> Result<toolbox::NslookupResult, String> {
    toolbox::nslookup(&domain, server.as_deref()).await
}

#[tauri::command]
pub async fn toolbox_arp_list() -> Result<toolbox::ArpReport, String> {
    tokio::task::spawn_blocking(toolbox::arp_list)
        .await
        .map_err(|e| format!("线程异常: {e}"))?
}

#[tauri::command]
pub async fn toolbox_arp_flush() -> Result<(), String> {
    tokio::task::spawn_blocking(toolbox::arp_flush)
        .await
        .map_err(|e| format!("线程异常: {e}"))?
}

#[tauri::command]
pub async fn toolbox_route_list() -> Result<toolbox::RouteReport, String> {
    tokio::task::spawn_blocking(toolbox::route_list)
        .await
        .map_err(|e| format!("线程异常: {e}"))?
}

#[tauri::command]
pub async fn toolbox_netstat_list(
    port: Option<u16>,
    state_filter: Option<String>,
) -> Result<toolbox::NetstatReport, String> {
    tokio::task::spawn_blocking(move || toolbox::netstat_list(port, state_filter))
        .await
        .map_err(|e| format!("线程异常: {e}"))?
}

#[tauri::command]
pub async fn toolbox_kill_process(pid: u32) -> Result<(), String> {
    tokio::task::spawn_blocking(move || toolbox::kill_process(pid))
        .await
        .map_err(|e| format!("线程异常: {e}"))?
}

#[tauri::command]
pub async fn toolbox_flush_dns() -> Result<(), String> {
    tokio::task::spawn_blocking(toolbox::flush_dns)
        .await
        .map_err(|e| format!("线程异常: {e}"))?
}

#[cfg(test)]
mod heatmap_export_tests {
    use super::{decode_png_data_url, safe_export_name};

    #[test]
    fn decodes_png_data_url_payload() {
        let bytes = decode_png_data_url("data:image/png;base64,aGVsbG8=").unwrap();
        assert_eq!(bytes, b"hello");
    }

    #[test]
    fn rejects_non_png_or_invalid_payload() {
        assert!(decode_png_data_url("data:image/jpeg;base64,AA==").is_err());
        assert!(decode_png_data_url("data:image/png;base64,***").is_err());
        assert!(decode_png_data_url("aGVsbG8=").is_err());
    }

    #[test]
    fn sanitizes_export_names() {
        assert_eq!(
            safe_export_name("netvoro-heatmap-20261214-1651"),
            "netvoro-heatmap-20261214-1651"
        );
        assert_eq!(safe_export_name("../evil name.png"), "evilnamepng");
        assert_eq!(safe_export_name("中文"), "netvoro-heatmap");
        assert_eq!(safe_export_name(&"a".repeat(200)).len(), 80);
    }
}
