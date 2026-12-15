use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Default)]
pub struct DnsBackup {
    pub adapter_name: String,
    /// 修改前的 DNS 服务器列表
    pub servers: Vec<String>,
    /// 修改前是否为自动获取
    pub dhcp: bool,
    /// 本次写入的 DNS（用于界面回显）
    pub applied: Vec<String>,
}

pub const DEFAULT_REFRESH_MS: u64 = 1000;
pub const DEFAULT_SPEED_DOWN_MS: u64 = 5000;
pub const DEFAULT_SPEED_UP_MS: u64 = 3000;
/// 采样周期允许范围（与设置页分段按钮一致）
pub const MIN_REFRESH_MS: u64 = 500;
pub const MAX_REFRESH_MS: u64 = 5_000;
/// 最小化 / 隐藏时的采样周期下限
pub const HIDDEN_REFRESH_FLOOR_MS: u64 = 3_000;

/// 类 iperf 本机服务端的运行句柄；停止时通过 stop 通知 accept 与在途连接
pub struct LinkTestServer {
    pub port: u16,
    /// 对端在简单模式下用于发现本机的连接码
    pub code: u32,
    pub stop: Arc<AtomicBool>,
    pub active: Arc<AtomicUsize>,
    pub task: JoinHandle<Result<(), String>>,
    pub discovery: JoinHandle<Result<(), String>>,
}

pub struct AppState {
    /// 按适配器保存的 DNS 备份，用于「恢复默认」
    pub backups: Mutex<HashMap<String, DnsBackup>>,
    /// DNS 基准测试取消标记
    pub bench_cancel: Arc<AtomicBool>,
    /// 分层诊断取消标记
    pub diag_cancel: Arc<AtomicBool>,
    /// 局域网扫描取消标记
    pub lan_cancel: Arc<AtomicBool>,
    /// NAT 检测取消标记
    pub nat_cancel: Arc<AtomicBool>,
    /// 测速取消标记
    pub speed_cancel: Arc<AtomicBool>,
    /// 连通性测试取消标记
    pub connectivity_cancel: Arc<AtomicBool>,
    /// 链路实测客户端取消标记
    pub linktest_cancel: Arc<AtomicBool>,
    /// 工具箱长任务（长 Ping 等）取消标记
    pub toolbox_cancel: Arc<AtomicBool>,
    /// 类 iperf 本机服务端，None 表示未启动
    pub linktest_server: Mutex<Option<LinkTestServer>>,
    /// 链路采样周期（窗口可见时），隐藏时取 max(3000, refresh_ms)
    pub refresh_ms: Arc<AtomicU64>,
    /// 下载测速时长
    pub speed_down_ms: Arc<AtomicU64>,
    /// 上传测速时长
    pub speed_up_ms: Arc<AtomicU64>,
    /// 参与 DNS 基准测试的解析器 IP，空表示使用内置全集
    pub dns_candidates: Mutex<Vec<String>>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            backups: Mutex::new(HashMap::new()),
            bench_cancel: Arc::new(AtomicBool::new(false)),
            diag_cancel: Arc::new(AtomicBool::new(false)),
            lan_cancel: Arc::new(AtomicBool::new(false)),
            nat_cancel: Arc::new(AtomicBool::new(false)),
            speed_cancel: Arc::new(AtomicBool::new(false)),
            connectivity_cancel: Arc::new(AtomicBool::new(false)),
            linktest_cancel: Arc::new(AtomicBool::new(false)),
            toolbox_cancel: Arc::new(AtomicBool::new(false)),
            linktest_server: Mutex::new(None),
            refresh_ms: Arc::new(AtomicU64::new(DEFAULT_REFRESH_MS)),
            speed_down_ms: Arc::new(AtomicU64::new(DEFAULT_SPEED_DOWN_MS)),
            speed_up_ms: Arc::new(AtomicU64::new(DEFAULT_SPEED_UP_MS)),
            dns_candidates: Mutex::new(Vec::new()),
        }
    }
}
