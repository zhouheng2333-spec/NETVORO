use futures_util::stream::{self, StreamExt};
use reqwest::Client;
use serde::Serialize;
use std::error::Error as StdError;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const EVENT_CONN: &str = "connectivity://progress";

/// 单请求超时（拿到响应头即视为完成）
const REQ_TIMEOUT_MS: u64 = 3_000;
/// 每个目标的探测轮数
const ROUNDS: usize = 5;
/// 轮间隔
const ROUND_GAP_MS: u64 = 120;
/// 目标之间的并发度
const CONCURRENCY: usize = 8;
/// 整轮测试总时长上限
const TOTAL_BUDGET_MS: u64 = 25_000;
/// 桌面 Chrome UA，部分站点对非浏览器 UA 直接拒绝
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// 分组展示顺序
const GROUPS: [&str; 4] = ["中国", "日本", "美国", "全球"];

struct ConnTarget {
    id: &'static str,
    name: &'static str,
    group: &'static str,
    host: &'static str,
    url: &'static str,
}

macro_rules! target {
    ($id:expr, $name:expr, $group:expr, $host:expr, $url:expr) => {
        ConnTarget {
            id: $id,
            name: $name,
            group: $group,
            host: $host,
            url: $url,
        }
    };
}

static TARGETS: [ConnTarget; 20] = [
    target!(
        "baidu",
        "百度",
        "中国",
        "www.baidu.com",
        "https://www.baidu.com/favicon.ico"
    ),
    target!(
        "qq",
        "腾讯",
        "中国",
        "www.qq.com",
        "https://www.qq.com/favicon.ico"
    ),
    target!(
        "bilibili",
        "哔哩哔哩",
        "中国",
        "www.bilibili.com",
        "https://www.bilibili.com/favicon.ico"
    ),
    target!(
        "taobao",
        "淘宝",
        "中国",
        "www.taobao.com",
        "https://www.taobao.com/favicon.ico"
    ),
    target!(
        "deepseek",
        "DeepSeek",
        "中国",
        "www.deepseek.com",
        "https://www.deepseek.com/favicon.ico"
    ),
    target!(
        "yahoo_jp",
        "Yahoo Japan",
        "日本",
        "www.yahoo.co.jp",
        "https://www.yahoo.co.jp/favicon.ico"
    ),
    target!(
        "sony",
        "Sony",
        "日本",
        "www.sony.jp",
        "https://www.sony.jp/favicon.ico"
    ),
    target!(
        "line",
        "LINE",
        "日本",
        "line.me",
        "https://line.me/favicon.ico"
    ),
    target!(
        "google",
        "Google",
        "美国",
        "www.gstatic.com",
        "https://www.gstatic.com/generate_204"
    ),
    target!(
        "cloudflare",
        "Cloudflare",
        "美国",
        "1.1.1.1",
        "https://1.1.1.1/cdn-cgi/trace"
    ),
    target!(
        "github",
        "GitHub",
        "美国",
        "github.com",
        "https://github.com/generate_204"
    ),
    target!(
        "chatgpt",
        "ChatGPT",
        "美国",
        "chatgpt.com",
        "https://chatgpt.com/cdn-cgi/trace"
    ),
    target!(
        "anthropic",
        "Anthropic",
        "美国",
        "api.anthropic.com",
        "https://api.anthropic.com/cdn-cgi/trace"
    ),
    target!(
        "youtube",
        "YouTube",
        "美国",
        "www.youtube.com",
        "https://www.youtube.com/generate_204"
    ),
    target!(
        "apple",
        "Apple",
        "美国",
        "www.apple.com",
        "https://www.apple.com/favicon.ico"
    ),
    target!(
        "steam",
        "Steam",
        "美国",
        "store.steampowered.com",
        "https://store.steampowered.com/favicon.ico"
    ),
    target!(
        "npm",
        "npm",
        "全球",
        "registry.npmjs.org",
        "https://registry.npmjs.org/"
    ),
    target!(
        "jsdelivr",
        "jsDelivr",
        "全球",
        "cdn.jsdelivr.net",
        "https://cdn.jsdelivr.net/favicon.ico"
    ),
    target!(
        "wikipedia",
        "Wikipedia",
        "全球",
        "www.wikipedia.org",
        "https://www.wikipedia.org/static/favicon/wikipedia.ico"
    ),
    target!(
        "spotify",
        "Spotify",
        "全球",
        "open.spotify.com",
        "https://open.spotify.com/favicon.ico"
    ),
];

pub type Emit = Arc<dyn Fn(ConnProgress) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct ConnResult {
    pub id: String,
    pub name: String,
    pub group: String,
    pub host: String,
    pub reachable: bool,
    pub median_ms: Option<f64>,
    pub min_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub loss: f64,
    /// 仅记录成功轮的 RTT
    pub samples: Vec<f64>,
    pub status: Option<u16>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnProgress {
    /// running / done
    pub phase: String,
    pub completed: usize,
    pub total: usize,
    pub elapsed_ms: u64,
    pub results: Vec<ConnResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnReport {
    pub groups: Vec<String>,
    pub results: Vec<ConnResult>,
    pub total: usize,
    pub reachable: usize,
    pub avg_ms: Option<f64>,
    pub rating: String,
    pub duration_ms: u64,
    pub cancelled: bool,
    pub ts_ms: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// 探测客户端：桌面 UA + 固定超时，遵循系统代理（Clash 系统代理模式）
fn client() -> Client {
    super::proxy::apply(
        Client::builder()
            .user_agent(UA)
            .connect_timeout(Duration::from_millis(REQ_TIMEOUT_MS))
            .timeout(Duration::from_millis(REQ_TIMEOUT_MS))
            .redirect(reqwest::redirect::Policy::limited(5)),
    )
    .build()
    .unwrap_or_else(|_| Client::new())
}

/// 拼接 reqwest 错误链，便于按关键字归类
fn error_chain(err: &reqwest::Error) -> String {
    let mut detail = err.to_string();
    let mut cursor: Option<&(dyn StdError + 'static)> = StdError::source(err);
    while let Some(source) = cursor {
        detail.push_str("：");
        detail.push_str(&source.to_string());
        cursor = StdError::source(source);
    }
    detail
}

fn short_reason(err: &reqwest::Error) -> String {
    let mut cursor: Option<&(dyn StdError + 'static)> = StdError::source(err);
    let mut latest = err.to_string();
    while let Some(source) = cursor {
        latest = source.to_string();
        cursor = StdError::source(source);
    }
    let brief: String = latest.trim().chars().take(60).collect();
    if brief.is_empty() {
        "请求失败".to_string()
    } else {
        brief
    }
}

/// 失败原因归类：DNS / 超时 / TLS / 重置 / 其他
fn classify_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        return "连接超时".to_string();
    }
    let detail = error_chain(err);
    let low = detail.to_lowercase();
    if low.contains("dns")
        || low.contains("lookup")
        || low.contains("no such host")
        || low.contains("name or service not known")
        || low.contains("failed to resolve")
        || low.contains("getaddrinfo")
        || low.contains("os error 11001")
    {
        return "DNS 解析失败".to_string();
    }
    if low.contains("tls")
        || low.contains("ssl")
        || low.contains("certificate")
        || low.contains("handshake")
        || low.contains("invalid dnsname")
    {
        return "TLS 失败".to_string();
    }
    if low.contains("reset")
        || low.contains("broken pipe")
        || low.contains("connection closed")
        || low.contains("connection abort")
        || low.contains("forcibly closed")
        || low.contains("os error 10054")
        || low.contains("os error 10053")
    {
        return "连接被重置".to_string();
    }
    format!("其他：{}", short_reason(err))
}

/// 单轮探测：GET 目标，RTT 计到响应头到达；随后只读第一块（≤16KB）即丢弃
async fn probe_once(
    http: &Client,
    url: &str,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<(f64, u16), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("已取消".to_string());
    }
    let budget = (deadline.saturating_duration_since(Instant::now()))
        .as_millis()
        .min(REQ_TIMEOUT_MS as u128) as u64;
    if budget == 0 {
        return Err("其他：测试时长已用尽".to_string());
    }

    let started = Instant::now();
    let sent = tokio::time::timeout(Duration::from_millis(budget), http.get(url).send()).await;
    match sent {
        Ok(Ok(mut resp)) => {
            let status = resp.status().as_u16();
            let rtt = started.elapsed().as_secs_f64() * 1000.0;
            // 响应头已到达，读第一块即中断；读失败不影响本次可达判定
            let tail = (deadline.saturating_duration_since(Instant::now()))
                .as_millis()
                .min(300) as u64;
            if tail > 0 {
                let _ = tokio::time::timeout(Duration::from_millis(tail), resp.chunk()).await;
            }
            Ok((rtt, status))
        }
        Ok(Err(err)) => Err(classify_error(&err)),
        Err(_) => Err("连接超时".to_string()),
    }
}

/// 单个目标跑满 5 轮，轮间隔可取消；返回 (目标下标, 结果)
async fn probe_target(
    http: &Client,
    index: usize,
    target: &ConnTarget,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
) -> (usize, ConnResult) {
    let mut samples: Vec<f64> = Vec::with_capacity(ROUNDS);
    let mut last_status: Option<u16> = None;
    let mut last_error: Option<String> = None;
    let mut misses: u32 = 0;

    for round in 0..ROUNDS {
        if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
            break;
        }
        match probe_once(http, target.url, &cancel, deadline).await {
            Ok((rtt, status)) => {
                samples.push(round1(rtt));
                last_status = Some(status);
                misses = 0;
            }
            Err(err) => {
                last_error = Some(err);
                misses += 1;
                // 全程未成功的目标连续 3 次失败即止损，避免单站点拖慢整轮测试
                if samples.is_empty() && misses >= 3 {
                    break;
                }
            }
        }
        if round + 1 < ROUNDS {
            let gap_end = Instant::now() + Duration::from_millis(ROUND_GAP_MS);
            while Instant::now() < gap_end {
                if cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        }
    }

    let cancelled = cancel.load(Ordering::Relaxed);
    let reachable = !samples.is_empty();
    let error = if reachable {
        None
    } else if cancelled {
        Some("已取消".to_string())
    } else {
        Some(last_error.unwrap_or_else(|| "其他：未收到响应".to_string()))
    };

    let mut sorted = samples.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = if sorted.is_empty() {
        None
    } else if sorted.len() % 2 == 1 {
        Some(round1(sorted[sorted.len() / 2]))
    } else {
        let mid = sorted.len() / 2;
        Some(round1((sorted[mid - 1] + sorted[mid]) / 2.0))
    };
    let loss = round1(ROUNDS.saturating_sub(samples.len()) as f64 / ROUNDS as f64 * 100.0);

    (
        index,
        ConnResult {
            id: target.id.to_string(),
            name: target.name.to_string(),
            group: target.group.to_string(),
            host: target.host.to_string(),
            reachable,
            median_ms: median,
            min_ms: sorted.first().copied(),
            max_ms: sorted.last().copied(),
            loss,
            status: if reachable { last_status } else { None },
            samples,
            error,
        },
    )
}

/// 未参与探测的目标占位结果
fn placeholder(target: &ConnTarget, error: &str) -> ConnResult {
    ConnResult {
        id: target.id.to_string(),
        name: target.name.to_string(),
        group: target.group.to_string(),
        host: target.host.to_string(),
        reachable: false,
        median_ms: None,
        min_ms: None,
        max_ms: None,
        loss: 100.0,
        samples: Vec::new(),
        status: None,
        error: Some(error.to_string()),
    }
}

fn snapshot(slots: &[Option<ConnResult>]) -> Vec<ConnResult> {
    slots.iter().flatten().cloned().collect()
}

/// 评级：平均延迟分档，不可达比例超过 20% 一律降为「较差」
fn rating(avg: Option<f64>, reachable: usize, total: usize) -> String {
    let ratio = if total == 0 {
        0.0
    } else {
        (total - reachable) as f64 / total as f64
    };
    if ratio > 0.2 {
        return "较差".to_string();
    }
    match avg {
        Some(ms) if ms < 80.0 => "优".to_string(),
        Some(ms) if ms < 200.0 => "良".to_string(),
        Some(ms) if ms < 400.0 => "一般".to_string(),
        _ => "较差".to_string(),
    }
}

/// 执行连通性测试：并发探测 → 汇总评级，过程通过 `connectivity://progress` 推送
pub async fn run(cancel: Arc<AtomicBool>, emit: Emit) -> ConnReport {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(TOTAL_BUDGET_MS);
    let total = TARGETS.len();
    let mut slots: Vec<Option<ConnResult>> = vec![None; total];
    let mut completed = 0usize;
    // 整轮测试共用一个客户端：只在开始时读一次系统代理（兼容 Clash 代理/TUN 模式切换）
    let http = client();

    {
        let mut pending: Vec<Pin<Box<dyn Future<Output = (usize, ConnResult)> + Send>>> =
            Vec::with_capacity(total);
        for (index, target) in TARGETS.iter().enumerate() {
            pending.push(Box::pin(probe_target(
                &http,
                index,
                target,
                cancel.clone(),
                deadline,
            )));
        }
        let mut stream = stream::iter(pending).buffer_unordered(CONCURRENCY);
        while let Some((index, result)) = stream.next().await {
            completed += 1;
            slots[index] = Some(result);
            emit(ConnProgress {
                phase: "running".to_string(),
                completed,
                total,
                elapsed_ms: started.elapsed().as_millis() as u64,
                results: snapshot(&slots),
            });
        }
    }

    let cancelled = cancel.load(Ordering::Relaxed);
    for (index, slot) in slots.iter_mut().enumerate() {
        if slot.is_none() {
            *slot = Some(placeholder(
                &TARGETS[index],
                if cancelled {
                    "已取消"
                } else {
                    "其他：未收到响应"
                },
            ));
        }
    }

    let results = snapshot(&slots);
    let reachable = results.iter().filter(|r| r.reachable).count();
    let medians: Vec<f64> = results
        .iter()
        .filter(|r| r.reachable)
        .filter_map(|r| r.median_ms)
        .collect();
    let avg_ms = if medians.is_empty() {
        None
    } else {
        Some(round1(medians.iter().sum::<f64>() / medians.len() as f64))
    };
    let groups = GROUPS
        .iter()
        .filter(|group| results.iter().any(|r| r.group == **group))
        .map(|group| group.to_string())
        .collect();

    let report = ConnReport {
        groups,
        total,
        reachable,
        avg_ms,
        rating: rating(avg_ms, reachable, total),
        duration_ms: started.elapsed().as_millis() as u64,
        cancelled,
        ts_ms: now_ms(),
        results,
    };

    emit(ConnProgress {
        phase: "done".to_string(),
        completed: total,
        total,
        elapsed_ms: report.duration_ms,
        results: report.results.clone(),
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_falls_back_when_many_unreachable() {
        assert_eq!(rating(Some(30.0), 10, 10), "优");
        assert_eq!(rating(Some(120.0), 10, 10), "良");
        assert_eq!(rating(Some(300.0), 10, 10), "一般");
        assert_eq!(rating(Some(500.0), 10, 10), "较差");
        // 不可达比例 25% > 20%，即使延迟很低也降级
        assert_eq!(rating(Some(30.0), 15, 20), "较差");
        assert_eq!(rating(None, 0, 20), "较差");
    }

    #[test]
    fn target_manifest_is_complete() {
        assert_eq!(TARGETS.len(), 20);
        assert!(TARGETS.iter().all(|t| t.url.starts_with("https://")));
        assert_eq!(GROUPS.len(), 4);
    }
}
