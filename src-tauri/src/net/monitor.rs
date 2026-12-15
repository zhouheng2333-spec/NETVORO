use crate::net::adapter::{self, AdapterInfo};
use crate::state::{AppState, HIDDEN_REFRESH_FLOOR_MS};
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

/// 链路状态事件名，前端通过 `link://status` 订阅 1Hz 采样结果
pub const EVENT_LINK: &str = "link://status";

/// 等待切片的粒度，便于设置变更后快速生效（≤1 个切片即切换周期）
const SLEEP_STEP_MS: u64 = 200;

/// 一次采样中的链路变化（仅在变化时下发，用于断线提醒与提示语）
#[derive(Debug, Clone, Serialize)]
pub struct LinkEvent {
    /// link-up / link-down / adapter-added / adapter-removed / ip-change / gateway-change / wifi-change
    pub kind: String,
    pub adapter_id: String,
    pub adapter_name: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LinkStatus {
    pub seq: u64,
    pub ts_ms: u64,
    /// online（有 IP 且有网关）/ offline（链路已连但不通）/ no-adapter（没有可用链路）
    pub state: String,
    pub active_id: Option<String>,
    pub adapters: Vec<AdapterInfo>,
    pub events: Vec<LinkEvent>,
}

/// 单次采样：适配器列表 + 链路状态分类
pub fn snapshot(seq: u64) -> Result<LinkStatus, String> {
    let adapters = adapter::list_adapters()?;
    let active_id = adapter::active_adapter(&adapters).map(|a| a.id.clone());
    let state = classify(&adapters).to_string();
    Ok(LinkStatus {
        seq,
        ts_ms: now_ms(),
        state,
        active_id,
        adapters,
        events: Vec::new(),
    })
}

fn classify(adapters: &[AdapterInfo]) -> &'static str {
    let physical_up: Vec<&AdapterInfo> =
        adapters.iter().filter(|a| a.up && is_physical(a)).collect();
    if physical_up.is_empty() {
        return "no-adapter";
    }
    let routable = physical_up
        .iter()
        .any(|a| a.primary_v4().map(|e| !e.is_apipa).unwrap_or(false) && !a.gateways.is_empty());
    if routable {
        "online"
    } else {
        "offline"
    }
}

fn is_physical(a: &AdapterInfo) -> bool {
    a.kind == "ethernet" || a.kind == "wifi"
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 对比相邻两次采样，产出面向用户的变化描述
fn diff(prev: &LinkStatus, next: &LinkStatus) -> Vec<LinkEvent> {
    let mut events = Vec::new();

    for adapter in next.adapters.iter().filter(|a| is_physical(a)) {
        match prev.adapters.iter().find(|p| p.id == adapter.id) {
            Some(old) => {
                if old.up != adapter.up {
                    events.push(LinkEvent {
                        kind: if adapter.up { "link-up" } else { "link-down" }.to_string(),
                        adapter_id: adapter.id.clone(),
                        adapter_name: adapter.name.clone(),
                        text: if adapter.up {
                            format!("{} 已连接", adapter.name)
                        } else {
                            format!("{} 已断开", adapter.name)
                        },
                    });
                    continue;
                }
                if !adapter.up {
                    continue;
                }
                let old_ip = old.primary_v4().map(|e| e.address.clone());
                let new_ip = adapter.primary_v4().map(|e| e.address.clone());
                if old_ip != new_ip {
                    events.push(LinkEvent {
                        kind: "ip-change".to_string(),
                        adapter_id: adapter.id.clone(),
                        adapter_name: adapter.name.clone(),
                        text: format!(
                            "{} IP 变更：{} → {}",
                            adapter.name,
                            old_ip.unwrap_or_else(|| "无".into()),
                            new_ip.unwrap_or_else(|| "无".into())
                        ),
                    });
                }
                if old.gateways != adapter.gateways {
                    events.push(LinkEvent {
                        kind: "gateway-change".to_string(),
                        adapter_id: adapter.id.clone(),
                        adapter_name: adapter.name.clone(),
                        text: format!(
                            "{} 网关变更：{} → {}",
                            adapter.name,
                            join_or_none(&old.gateways),
                            join_or_none(&adapter.gateways)
                        ),
                    });
                }
                let old_ssid = old.wifi.as_ref().map(|w| w.ssid.clone());
                let new_ssid = adapter.wifi.as_ref().map(|w| w.ssid.clone());
                if old_ssid != new_ssid {
                    events.push(LinkEvent {
                        kind: "wifi-change".to_string(),
                        adapter_id: adapter.id.clone(),
                        adapter_name: adapter.name.clone(),
                        text: format!(
                            "{} 无线网络变更：{} → {}",
                            adapter.name,
                            old_ssid.unwrap_or_else(|| "未连接".into()),
                            new_ssid.unwrap_or_else(|| "未连接".into())
                        ),
                    });
                }
            }
            None => {
                if adapter.up {
                    events.push(LinkEvent {
                        kind: "adapter-added".to_string(),
                        adapter_id: adapter.id.clone(),
                        adapter_name: adapter.name.clone(),
                        text: format!("发现新链路 {}", adapter.name),
                    });
                }
            }
        }
    }

    for old in prev.adapters.iter().filter(|a| is_physical(a)) {
        if old.up && !next.adapters.iter().any(|a| a.id == old.id) {
            events.push(LinkEvent {
                kind: "adapter-removed".to_string(),
                adapter_id: old.id.clone(),
                adapter_name: old.name.clone(),
                text: format!("{} 已被移除", old.name),
            });
        }
    }

    events
}

fn join_or_none(values: &[String]) -> String {
    if values.is_empty() {
        "无".to_string()
    } else {
        values.join(" / ")
    }
}

/// 启动链路采样线程：窗口可见时按设置周期推送，最小化/隐藏时不低于 3 秒且仅在变化时推送
pub fn spawn(app: AppHandle) {
    let _ = std::thread::Builder::new()
        .name("netvoro-link-monitor".to_string())
        .spawn(move || run(app));
}

fn run(app: AppHandle) {
    let mut seq: u64 = 0;
    let mut prev: Option<LinkStatus> = None;

    loop {
        let Some(window) = app.get_webview_window("main") else {
            break;
        };
        let visible =
            window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false);

        if let Ok(mut status) = snapshot(seq) {
            if let Some(old) = &prev {
                status.events = diff(old, &status);
            }
            let should_emit = visible || prev.is_none() || !status.events.is_empty();
            prev = Some(status.clone());
            if should_emit {
                let _ = app.emit(EVENT_LINK, &status);
            }
        }

        seq += 1;
        let refresh_ms = app.state::<AppState>().refresh_ms.load(Ordering::Relaxed);
        let interval = if visible {
            refresh_ms
        } else {
            // 隐藏 / 最小化时最多降到 3s 一次，避免后台无谓开销
            HIDDEN_REFRESH_FLOOR_MS.max(refresh_ms)
        };
        // 分片休眠，设置变更后最多 200ms 即可生效
        let deadline = std::time::Instant::now() + Duration::from_millis(interval);
        while std::time::Instant::now() < deadline {
            let remain = deadline.saturating_duration_since(std::time::Instant::now());
            std::thread::sleep(remain.min(Duration::from_millis(SLEEP_STEP_MS)));
            if app.state::<AppState>().refresh_ms.load(Ordering::Relaxed) != refresh_ms {
                break;
            }
        }
    }
}
