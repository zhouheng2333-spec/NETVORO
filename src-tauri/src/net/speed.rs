use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockDecryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use futures_util::{Stream, StreamExt};
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, CONTENT_TYPE, RANGE, REFERER};
use reqwest::{Body, Client};
use serde::Serialize;
use serde_json::Value;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::task::JoinSet;

pub const EVENT_SPEED: &str = "speed://progress";

// ---------------- 测速时长允许范围（与设置页滑杆、settings_apply 保持一致） ----------------

/// 下载测速时长下限
pub const MIN_DOWN_MS: u64 = 4_000;
/// 下载测速时长上限
pub const MAX_DOWN_MS: u64 = 8_000;
/// 上传测速时长下限
pub const MIN_UP_MS: u64 = 3_000;
/// 上传测速时长上限
pub const MAX_UP_MS: u64 = 6_000;

// ---------------- speedtest.cn 协议参数（逆向确认） ----------------

/// 节点发现接口
const SF_NODES_API: &str =
    "https://nodes-api.speedtest.cn/?type=multi&https=1&browser=1&domainType=2&use_cdn=1";
/// AES-128-CBC 密钥 / IV，均为 16 字节 ASCII
const SF_AES_KEY: &[u8] = b"5ECC5D62140EC099";
const SF_AES_IV: &[u8] = b"E63EA892A702EEAA";
/// 桌面 Chrome UA，节点接口与节点测速都要求
const SF_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const SF_REFERER: &str = "https://www.speedtest.cn/";
const SF_DISCOVERY_TIMEOUT_MS: u64 = 5_000;
/// 探测单次超时
const SF_PING_TIMEOUT_MS: u64 = 900;
/// 单条下载连接请求的字节数（服务端按十进制解析，必须写 100000000，不支持 1e8 这类科学计数法）
const SF_DOWN_SIZE: u64 = 100_000_000;
/// 下载瞬时速率采样间隔
const SF_DOWN_SAMPLE_MS: u64 = 200;
/// 下载阶段连续收不到任何字节的容忍时间（含 TCP+TLS 握手与首字节），超过即判定节点不可用
const SF_DOWN_STALL_MS: u64 = 2_000;
/// TCP/TLS 协议开销补偿系数
const SF_OVERHEAD_FACTOR: f64 = 1.06;
/// 下载阶段最多切换的备用节点数
const SF_MAX_SWITCHES: usize = 2;
/// 候选节点展示上限：主节点 + 3 个备用
const SF_MAX_CANDIDATES: usize = 4;
/// 剩余预算低于该值时不再切换节点
const SF_DOWN_MIN_MS: u64 = 1_200;
/// 上传单块 1MB，流式循环发送；块过大会让请求只能等到整块写完才结束，
/// 慢速上行时会在统计窗口后仍长时间占线，甚至拿不到 2xx 而丢字节
const SF_UP_BLOCK_BYTES: usize = 1024 * 1024;
/// 单次测速上传总量上限
const SF_UP_MAX_BYTES: u64 = 200 * 1024 * 1024;
/// 上传阶段结束后等待在途请求收尾的宽限时间
const SF_UP_GRACE_MS: u64 = 1_500;
/// 上传请求提前收尾的余量：body 到期后还要等已写出的数据落到服务端并拿到 2xx
const SF_UP_TAIL_MS: u64 = 400;
/// 上传失败后的重试间隔
const SF_UP_RETRY_MS: u64 = 300;

// ---------------- 镜像节点 fallback 参数（旧实现，保留） ----------------

const DOWN_CONNECTIONS: usize = 4;
/// 单连接单次 Range 请求上限，仅作保险，实际由时间上限控制
const DOWN_LIMIT_PER_CONN: u64 = 800 * 1024 * 1024;
/// 节点切换总预算：下载阶段总时长不超过 down_ms + 该值
const DOWN_SWITCH_BUDGET_MS: u64 = 2_000;
/// 切换节点后剩余预算过少时不再重试
const DOWN_MIN_RETRY_MS: u64 = 600;
const UP_CONNECTIONS: usize = 3;
/// 单次 POST 的二进制体积
const UP_CHUNK_BYTES: usize = 2 * 1024 * 1024;
/// 上传阶段进度推送间隔
const UP_TICK_MS: u64 = 200;
const UP_PRIMARY_URL: &str = "https://speed.cloudflare.com/__up";
const UP_FALLBACK_URL: &str = "https://speedtest.tele2.net/upload.php";
/// 最后一级降级的公共下载端点（Cloudflare，支持 ?bytes= 指定体积）
const CF_DOWN_URL: &str = "https://speed.cloudflare.com/__down?bytes=100000000";
const EPSILON_BYTES: u64 = 128 * 1024;

/// AES-128-CBC 解密器
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

pub type Emit = Arc<dyn Fn(SpeedProgress) + Send + Sync>;

struct SpeedNode {
    id: &'static str,
    name: &'static str,
    operator: &'static str,
    region: &'static str,
    host: &'static str,
    url: &'static str,
}

const NODES: [SpeedNode; 5] = [
    SpeedNode {
        id: "nju",
        name: "南京大学镜像",
        operator: "CERNET",
        region: "华东 · 江苏",
        host: "mirrors.nju.edu.cn",
        url: "https://mirrors.nju.edu.cn/ubuntu-releases/22.04/ubuntu-22.04.5-live-server-amd64.iso",
    },
    SpeedNode {
        id: "bfsu",
        name: "北外镜像",
        operator: "CERNET",
        region: "华北 · 北京",
        host: "mirrors.bfsu.edu.cn",
        url: "https://mirrors.bfsu.edu.cn/ubuntu-releases/22.04/ubuntu-22.04.5-live-server-amd64.iso",
    },
    SpeedNode {
        id: "tuna",
        name: "清华 TUNA",
        operator: "CERNET",
        region: "华北 · 北京",
        host: "mirrors.tuna.tsinghua.edu.cn",
        url: "https://mirrors.tuna.tsinghua.edu.cn/ubuntu-releases/22.04/ubuntu-22.04.5-live-server-amd64.iso",
    },
    SpeedNode {
        id: "huawei",
        name: "华为云镜像",
        operator: "BGP",
        region: "华南 · 贵州",
        host: "mirrors.huaweicloud.com",
        url: "https://mirrors.huaweicloud.com/ubuntu-releases/22.04/ubuntu-22.04.5-live-server-amd64.iso",
    },
    SpeedNode {
        id: "netease",
        name: "网易镜像",
        operator: "BGP",
        region: "华东 · 杭州",
        host: "mirrors.163.com",
        url: "https://mirrors.163.com/ubuntu-releases/22.04/ubuntu-22.04.5-live-server-amd64.iso",
    },
];

#[derive(Debug, Clone, Serialize)]
pub struct NodeCandidate {
    pub id: String,
    pub name: String,
    pub operator: String,
    pub region: String,
    pub rtt_ms: Option<u64>,
    pub chosen: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpeedProgress {
    /// locate / nodes / latency / download / upload / done
    pub phase: String,
    pub message: String,
    pub down_mbps: f64,
    pub up_mbps: f64,
    pub samples: Vec<f64>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpeedReport {
    pub ip: String,
    pub isp: String,
    pub region: String,
    pub city: String,
    pub ip_source: String,
    pub node_id: String,
    pub node_name: String,
    pub node_operator: String,
    pub node_region: String,
    pub candidates: Vec<NodeCandidate>,
    pub latency_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub down_mbps: Option<f64>,
    pub up_mbps: Option<f64>,
    pub down_bytes: u64,
    pub up_bytes: u64,
    pub duration_ms: u64,
    pub degraded: Vec<String>,
    pub cancelled: bool,
    pub ts_ms: u64,
}

struct SharedBytes(AtomicU64);

/// speedtest.cn 节点
#[derive(Debug, Clone)]
struct SfNode {
    id: String,
    host: String,
    province: String,
    city: String,
    operator: String,
    sponsor: String,
    ping_url: String,
    download_url: String,
    upload_url: String,
}

/// 单轮下载的结果
struct SfDownloadOutcome {
    bytes: u64,
    mbps: f64,
    samples: Vec<f64>,
    /// 所有连接都连续失败，说明该节点不可用，需要切换
    failed: bool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// 轮询取消标记，供 select! 在长耗时阶段抢占（定位/节点发现都要能秒级响应取消）
async fn wait_cancel(cancel: &Arc<AtomicBool>) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 测速专用客户端：直连线路，不走系统代理。
/// 测速要反映本机真实带宽，若套上 Clash 系统代理，归属地会变成代理出口，
/// 上传流式 POST 也容易被代理切断（实测表现为上传超时）
fn client() -> Client {
    Client::builder()
        .user_agent("NETVORO/0.1 (speedtest)")
        .connect_timeout(Duration::from_millis(2000))
        .build()
        .unwrap_or_else(|_| Client::new())
}

/// speedtest.cn 专用客户端：桌面 UA + Referer，模拟浏览器测速
fn sf_client() -> Client {
    let mut headers = HeaderMap::new();
    headers.insert(REFERER, HeaderValue::from_static(SF_REFERER));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/plain, */*"),
    );
    Client::builder()
        .user_agent(SF_UA)
        .default_headers(headers)
        .connect_timeout(Duration::from_millis(1_500))
        .build()
        .unwrap_or_else(|_| Client::new())
}

async fn get_text(client: &Client, url: &str, timeout_ms: u64) -> Result<String, String> {
    let resp = tokio::time::timeout(Duration::from_millis(timeout_ms), client.get(url).send())
        .await
        .map_err(|_| "请求超时".to_string())?
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    resp.text().await.map_err(|e| e.to_string())
}

fn json_str(value: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(|v| v.as_str()) {
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

/// 解析公网 IP 归属：多个 provider 并发，按优先级取第一个成功的结果，
/// 单个 provider 卡住不再拖慢整个测速（最坏情况只等一个超时周期）
async fn locate(client: &Client) -> Result<(String, String, String, String, String), String> {
    let providers = [
        "http://ip-api.com/json/?fields=status,country,regionName,city,isp,query&lang=zh-CN",
        "https://ipapi.co/json/",
        "https://myip.ipip.net/",
    ];
    type Located = (String, String, String, String, String);
    let mut set: JoinSet<(usize, Result<Located, String>)> = JoinSet::new();
    for (index, url) in providers.iter().enumerate() {
        let probe = client.clone();
        let url = url.to_string();
        set.spawn(async move { (index, locate_one(&probe, index, &url).await) });
    }
    let mut results: Vec<Option<Result<Located, String>>> = vec![None; providers.len()];
    while let Some(joined) = set.join_next().await {
        if let Ok((index, result)) = joined {
            results[index] = Some(result);
        }
    }
    for result in results.into_iter().flatten() {
        if result.is_ok() {
            return result;
        }
    }
    Err("所有归属地服务均不可用".to_string())
}

/// 单个 provider 的归属地解析
async fn locate_one(
    client: &Client,
    index: usize,
    url: &str,
) -> Result<(String, String, String, String, String), String> {
    let text = get_text(client, url, 1_500).await?;
    if index < 2 {
        let value: Value = serde_json::from_str(&text).map_err(|e| format!("返回非 JSON：{e}"))?;
        if index == 0 && json_str(&value, &["status"]) != "success" {
            return Err("ip-api 返回失败状态".to_string());
        }
        let ip = json_str(&value, &["query", "ip"]);
        if ip.is_empty() {
            return Err("未解析到公网 IP".to_string());
        }
        let isp = json_str(&value, &["isp", "org"]);
        let region = json_str(&value, &["regionName", "region"]);
        let city = json_str(&value, &["city"]);
        let source = if index == 0 { "ip-api" } else { "ipapi.co" };
        Ok((ip, isp, region, city, source.to_string()))
    } else {
        // ipip.net 纯文本：IP：1.2.3.4 来自于：中国 浙江 杭州 电信
        let ip = text
            .split('：')
            .nth(1)
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or("")
            .trim()
            .to_string();
        if ip.is_empty() {
            return Err("未解析到公网 IP".to_string());
        }
        let tail = text
            .split("来自于：")
            .nth(1)
            .unwrap_or("")
            .trim()
            .to_string();
        let mut parts = tail.split_whitespace();
        let region = parts.next().unwrap_or("").to_string();
        let city = parts.next().unwrap_or("").to_string();
        let isp = parts.collect::<Vec<_>>().join(" ");
        Ok((ip, isp, region, city, "ipip.net".to_string()))
    }
}

// ================= speedtest.cn 节点发现 =================

/// AES-128-CBC / PKCS7 解密
fn aes_cbc_decrypt(cipher: &[u8]) -> Result<Vec<u8>, String> {
    if cipher.is_empty() || cipher.len() % 16 != 0 {
        return Err("密文长度非法".to_string());
    }
    let mut buf = cipher.to_vec();
    let decryptor = Aes128CbcDec::new_from_slices(SF_AES_KEY, SF_AES_IV)
        .map_err(|e| format!("AES 初始化失败：{e}"))?;
    let plain = decryptor
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .map_err(|e| format!("AES 解密失败：{e}"))?;
    Ok(plain.to_vec())
}

fn value_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn field_text(node: &Value, key: &str) -> String {
    value_text(node.get(key))
}

fn url_list_first(node: &Value, key: &str) -> String {
    node.get(key)
        .and_then(Value::as_array)
        .and_then(|list| list.first())
        .and_then(|first| first.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// 解析节点接口：`{"data":"<base64>"}` → AES 解密 → `{"data":[{...}]}`
fn parse_nodes(raw: &str) -> Result<Vec<SfNode>, String> {
    let envelope: Value =
        serde_json::from_str(raw).map_err(|e| format!("节点接口返回非 JSON：{e}"))?;
    let encoded = envelope
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| "节点接口缺少 data 字段".to_string())?;
    let cipher = BASE64
        .decode(encoded.trim())
        .map_err(|e| format!("节点密文 Base64 解码失败：{e}"))?;
    let plain = aes_cbc_decrypt(&cipher)?;
    let root: Value =
        serde_json::from_slice(&plain).map_err(|e| format!("节点明文解析失败：{e}"))?;
    let list = root
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "节点明文缺少 data 数组".to_string())?;

    let mut nodes: Vec<SfNode> = Vec::new();
    for item in list {
        let download_url = {
            let primary = field_text(item, "downloadUrl");
            if primary.is_empty() {
                url_list_first(item, "download_urls")
            } else {
                primary
            }
        };
        let node = SfNode {
            id: value_text(item.get("id")),
            host: field_text(item, "host"),
            province: field_text(item, "province"),
            city: field_text(item, "city"),
            operator: field_text(item, "operator"),
            sponsor: field_text(item, "sponsor"),
            ping_url: field_text(item, "pingUrl"),
            download_url,
            upload_url: field_text(item, "uploadUrl"),
        };
        if node.download_url.is_empty() && node.ping_url.is_empty() {
            continue;
        }
        nodes.push(node);
    }
    Ok(nodes)
}

async fn discover_nodes(client: &Client) -> Result<Vec<SfNode>, String> {
    let raw = get_text(client, SF_NODES_API, SF_DISCOVERY_TIMEOUT_MS).await?;
    let nodes = parse_nodes(&raw)?;
    if nodes.is_empty() {
        return Err("解密后节点列表为空".to_string());
    }
    Ok(nodes)
}

// ================= 节点选择与降级判定（纯函数，便于单测） =================

/// 测速降级阶梯：主引擎 → 镜像节点 → Cloudflare 公共测速 → 失败
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpeedTier {
    /// speedtest.cn 节点引擎
    Primary,
    /// 内置镜像节点 NODES
    Mirror,
    /// Cloudflare 公共测速（仅下行可信）
    Cloudflare,
    /// 无可用方案
    Failed,
}

/// 主引擎是否还有可测候选：节点接口失败、解密失败、列表为空都算不可用
fn primary_available(discovery: &Result<Vec<SfNode>, String>) -> bool {
    matches!(discovery, Ok(nodes) if !nodes.is_empty())
}

/// 降级判定：当前阶梯的候选可用则原地不动，否则按固定顺序前进一级
fn next_tier(current: SpeedTier, candidates_available: bool) -> SpeedTier {
    if candidates_available {
        return current;
    }
    match current {
        SpeedTier::Primary => SpeedTier::Mirror,
        SpeedTier::Mirror => SpeedTier::Cloudflare,
        SpeedTier::Cloudflare | SpeedTier::Failed => SpeedTier::Failed,
    }
}

/// 组装候选池：命中用户指定节点时把它排到首位，其余按接口顺序补齐；
/// 返回（候选下标, 是否命中指定节点）
fn build_node_pool(nodes: &[SfNode], pinned: Option<&str>) -> (Vec<usize>, bool) {
    let mut pool: Vec<usize> = Vec::new();
    let mut hit = false;
    if let Some(key) = pinned.map(str::trim).filter(|key| !key.is_empty()) {
        if let Some(index) = nodes.iter().position(|node| node.id == key) {
            pool.push(index);
            hit = true;
        }
    }
    for index in 0..nodes.len() {
        if pool.len() >= SF_MAX_CANDIDATES {
            break;
        }
        if !pool.contains(&index) {
            pool.push(index);
        }
    }
    (pool, hit)
}

fn sf_node_label(node: &SfNode) -> String {
    if !node.sponsor.is_empty() {
        node.sponsor.clone()
    } else if !node.host.is_empty() {
        node.host.clone()
    } else {
        "speedtest.cn 节点".to_string()
    }
}

fn sf_node_region(node: &SfNode) -> String {
    let text = format!("{} {}", node.province, node.city);
    let text = text.trim().to_string();
    if text.is_empty() {
        "未知地区".to_string()
    } else {
        text
    }
}

/// 追加查询串，兼容 URL 自带 `?`
fn with_query(url: &str, query: &str) -> String {
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}{query}")
}

// ================= speedtest.cn 延迟 =================

/// 单次 ping：GET 节点 pingUrl，只等响应头
async fn sf_ping_once(client: &Client, url: &str, cancel: &AtomicBool) -> Option<f64> {
    if url.is_empty() || cancel.load(Ordering::Relaxed) {
        return None;
    }
    let target = with_query(url, &format!("r={:.6}", rand::random::<f64>()));
    let started = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_millis(SF_PING_TIMEOUT_MS),
        client.get(&target).send(),
    )
    .await;
    match result {
        Ok(Ok(resp)) if resp.status().is_success() => {
            Some(started.elapsed().as_secs_f64() * 1000.0)
        }
        _ => None,
    }
}

// ================= speedtest.cn 下载 =================

/// 单次下载：拉满 size 字节或到期为止，收到的字节即时累加
async fn sf_download_once(
    client: &Client,
    url: &str,
    deadline: Instant,
    cancel: &AtomicBool,
    counter: &AtomicU64,
) -> Result<u64, String> {
    let budget = deadline.saturating_duration_since(Instant::now());
    if budget.is_zero() {
        return Err("下载阶段时间已用尽".to_string());
    }
    let target = with_query(
        url,
        &format!("size={}&r={:.6}", SF_DOWN_SIZE, rand::random::<f64>()),
    );
    let attempt = async {
        let resp = client
            .get(&target)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status().as_u16()));
        }
        let mut stream = resp.bytes_stream();
        let mut got: u64 = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| e.to_string())?;
            let len = chunk.len() as u64;
            got += len;
            counter.fetch_add(len, Ordering::Relaxed);
            if Instant::now() >= deadline || cancel.load(Ordering::Relaxed) {
                break;
            }
        }
        Ok(got)
    };
    // 单请求超时即阶段剩余时间，保证不会超出下载阶段
    match tokio::time::timeout(budget, attempt).await {
        Ok(result) => result,
        Err(_) => Err("下载请求超时".to_string()),
    }
}

/// 连接级协程：读满或超时后立刻重新发起，连续失败 3 次判定节点不可用
async fn sf_download_worker(
    client: Client,
    url: String,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    counter: Arc<AtomicU64>,
) -> bool {
    let mut failures = 0u32;
    while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
        match sf_download_once(&client, &url, deadline, &cancel, &counter).await {
            Ok(got) if got > 0 => failures = 0,
            Ok(_) => {
                failures += 1;
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            Err(_) => {
                failures += 1;
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }
        if failures >= 3 {
            return false;
        }
    }
    true
}

/// 4 路并发流式下载，每 200ms 采样瞬时速率并推送
async fn sf_measure_download(
    client: &Client,
    url: &str,
    duration_ms: u64,
    cancel: Arc<AtomicBool>,
    emit: &Emit,
    base: &SpeedProgress,
) -> SfDownloadOutcome {
    let counter = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let deadline = started + Duration::from_millis(duration_ms);

    let mut set: JoinSet<bool> = JoinSet::new();
    for _ in 0..DOWN_CONNECTIONS {
        set.spawn(sf_download_worker(
            client.clone(),
            url.to_string(),
            deadline,
            cancel.clone(),
            counter.clone(),
        ));
    }

    let mut samples: Vec<f64> = Vec::new();
    let mut last: u64 = 0;
    let mut dead: usize = 0;
    let mut stalled = false;
    let tick_ms = SF_DOWN_SAMPLE_MS as f64 / 1000.0;
    let mut ticker = tokio::time::interval(Duration::from_millis(SF_DOWN_SAMPLE_MS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let now = counter.load(Ordering::Relaxed);
                // 一条连接都没拿到数据且已超出容忍时间：节点不可用，立刻收尾让位给备用节点
                if now == 0 && started.elapsed().as_millis() as u64 >= SF_DOWN_STALL_MS {
                    stalled = true;
                }
                let instant = round2((now - last) as f64 * 8.0 / tick_ms / 1_000_000.0);
                last = now;
                samples.push(instant);
                if samples.len() > 120 {
                    samples.remove(0);
                }
                emit(SpeedProgress {
                    phase: "download".to_string(),
                    message: format!("多连接下行中 · 已接收 {:.1} MB", now as f64 / 1_048_576.0),
                    down_mbps: instant,
                    up_mbps: base.up_mbps,
                    samples: samples.clone(),
                    elapsed_ms: base.elapsed_ms + started.elapsed().as_millis() as u64,
                });
            }
            joined = set.join_next() => {
                match joined {
                    None => break,
                    Some(Ok(true)) => {}
                    Some(Ok(false)) => dead += 1,
                    Some(Err(_)) => dead += 1,
                }
                if set.is_empty() {
                    break;
                }
            }
        }
        if stalled || Instant::now() >= deadline || cancel.load(Ordering::Relaxed) {
            break;
        }
    }
    set.abort_all();
    while set.join_next().await.is_some() {}

    let elapsed = started.elapsed().as_secs_f64().max(0.2);
    let total = counter.load(Ordering::Relaxed);
    let mbps = total as f64 * 8.0 / elapsed * SF_OVERHEAD_FACTOR / 1_000_000.0;
    SfDownloadOutcome {
        bytes: total,
        mbps,
        samples,
        failed: dead >= DOWN_CONNECTIONS || total == 0,
    }
}

// ================= speedtest.cn 上传 =================

/// 上传流：按需生成 8MB 零字节块，到时间/取消/达上限即自然结束，
/// 这样在途请求能正常收尾并拿到 2xx，已发送字节不会白丢。
struct UploadBody {
    block: usize,
    remaining: u64,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    offered: Arc<AtomicU64>,
}

impl Stream for UploadBody {
    type Item = Result<Vec<u8>, std::io::Error>;

    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if this.remaining == 0 {
            return Poll::Ready(None);
        }
        if Instant::now() >= this.deadline || this.cancel.load(Ordering::Relaxed) {
            this.remaining = 0;
            return Poll::Ready(None);
        }
        let size = (this.block as u64).min(this.remaining) as usize;
        this.remaining -= size as u64;
        this.offered.fetch_add(size as u64, Ordering::Relaxed);
        Poll::Ready(Some(Ok(vec![0u8; size])))
    }
}

/// 单次流式 POST：2xx 视为成功并返回本次实际发送字节
async fn sf_upload_once(
    client: &Client,
    url: &str,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    offered: Arc<AtomicU64>,
    limit: u64,
) -> Result<u64, String> {
    offered.store(0, Ordering::Relaxed);
    // 请求体提前 SF_UP_TAIL_MS 收尾，留出把在途字节写完并等到 2xx 的时间
    let body_deadline = deadline
        .checked_sub(Duration::from_millis(SF_UP_TAIL_MS))
        .unwrap_or(deadline);
    let budget = body_deadline.saturating_duration_since(Instant::now());
    if budget.is_zero() {
        return Err("上传阶段时间已用尽".to_string());
    }
    let target = with_query(url, &format!("r={:.6}", rand::random::<f64>()));
    let body = UploadBody {
        block: SF_UP_BLOCK_BYTES,
        remaining: limit,
        deadline: body_deadline,
        cancel: cancel.clone(),
        offered: offered.clone(),
    };
    let request = client
        .post(&target)
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(Body::wrap_stream(body))
        .send();
    // 宽限一段时间等服务端对已结束的请求体作出响应
    let grace = budget + Duration::from_millis(SF_UP_GRACE_MS);
    match tokio::time::timeout(grace, request).await {
        Ok(Ok(resp)) if resp.status().is_success() => Ok(offered.load(Ordering::Relaxed)),
        Ok(Ok(resp)) => Err(format!("HTTP {}", resp.status().as_u16())),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("上传请求超时".to_string()),
    }
}

async fn sf_upload_worker(
    client: Client,
    url: String,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    committed: Arc<AtomicU64>,
    offered: Arc<AtomicU64>,
    last_error: Arc<Mutex<Option<String>>>,
) {
    while Instant::now() + Duration::from_millis(SF_UP_TAIL_MS) < deadline
        && !cancel.load(Ordering::Relaxed)
    {
        let sent = committed.load(Ordering::Relaxed);
        if sent >= SF_UP_MAX_BYTES {
            break;
        }
        let limit = SF_UP_MAX_BYTES - sent;
        let result = sf_upload_once(
            &client,
            &url,
            deadline,
            cancel.clone(),
            offered.clone(),
            limit,
        )
        .await;
        match result {
            Ok(bytes) if bytes > 0 => {
                committed.fetch_add(bytes, Ordering::Relaxed);
            }
            Ok(_) => {
                tokio::time::sleep(Duration::from_millis(SF_UP_RETRY_MS)).await;
            }
            Err(err) => {
                if let Ok(mut guard) = last_error.lock() {
                    *guard = Some(err);
                }
                tokio::time::sleep(Duration::from_millis(SF_UP_RETRY_MS)).await;
            }
        }
        offered.store(0, Ordering::Relaxed);
    }
}

/// 1 路流式上传，跑满 up_ms 或 200MB，每 200ms 推送进度
async fn sf_measure_upload(
    client: &Client,
    url: &str,
    duration_ms: u64,
    cancel: Arc<AtomicBool>,
    emit: &Emit,
    base: &SpeedProgress,
) -> (u64, Option<f64>, Option<String>) {
    if url.is_empty() {
        return (0, None, Some("节点未提供上传地址".to_string()));
    }
    let started = Instant::now();
    let deadline = started + Duration::from_millis(duration_ms);
    let committed = Arc::new(AtomicU64::new(0));
    let offered = Arc::new(AtomicU64::new(0));
    let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let mut set: JoinSet<()> = JoinSet::new();
    set.spawn(sf_upload_worker(
        client.clone(),
        url.to_string(),
        deadline,
        cancel.clone(),
        committed.clone(),
        offered.clone(),
        last_error.clone(),
    ));

    let mut ticker = tokio::time::interval(Duration::from_millis(UP_TICK_MS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let total = committed.load(Ordering::Relaxed) + offered.load(Ordering::Relaxed);
                let elapsed = started.elapsed().as_secs_f64().max(0.2);
                let mbps = round2(total as f64 * 8.0 / elapsed * SF_OVERHEAD_FACTOR / 1_000_000.0);
                emit(SpeedProgress {
                    phase: "upload".to_string(),
                    message: format!("上行测试中 · 已发送 {:.1} MB", total as f64 / 1_048_576.0),
                    down_mbps: base.down_mbps,
                    up_mbps: mbps,
                    samples: base.samples.clone(),
                    elapsed_ms: base.elapsed_ms + started.elapsed().as_millis() as u64,
                });
            }
            joined = set.join_next() => {
                if joined.is_none() {
                    break;
                }
            }
        }
        if Instant::now() >= deadline || cancel.load(Ordering::Relaxed) {
            break;
        }
    }

    // 给在途请求一点收尾时间，尽量把已发送字节计入
    let grace = Duration::from_millis(SF_UP_GRACE_MS + 300);
    let _ = tokio::time::timeout(grace, async { while set.join_next().await.is_some() {} }).await;
    set.abort_all();
    while set.join_next().await.is_some() {}

    let total = committed.load(Ordering::Relaxed);
    let elapsed = started.elapsed().as_secs_f64().max(0.2);
    let mbps = if total == 0 {
        None
    } else {
        Some(round2(
            total as f64 * 8.0 / elapsed * SF_OVERHEAD_FACTOR / 1_000_000.0,
        ))
    };
    let err = last_error.lock().ok().and_then(|guard| guard.clone());
    (total, mbps, err)
}

// ================= speedtest.cn 主流程 =================

/// speedtest.cn 测速：节点探测 → 延迟 → 下载（失败切 spare，最多 2 次）→ 上传
/// 返回 None 表示所有节点均不可用，调用方应回退镜像方案
async fn run_speedtest_cn(
    client: &Client,
    nodes: &[SfNode],
    pinned: Option<&str>,
    located: Option<(String, String, String, String, String)>,
    cancel: Arc<AtomicBool>,
    emit: &Emit,
    down_ms: u64,
    up_ms: u64,
    started: Instant,
    degraded: &mut Vec<String>,
) -> Option<SpeedReport> {
    let (pool_index, pinned_hit) = build_node_pool(nodes, pinned);
    if pool_index.is_empty() {
        degraded.push("speedtest.cn 未返回可用节点".to_string());
        return None;
    }
    let pool: Vec<&SfNode> = pool_index.iter().map(|&index| &nodes[index]).collect();

    // 各候选节点做一次并行 ping，填充 rtt_ms
    let mut rtts: Vec<Option<u64>> = vec![None; pool.len()];
    let mut probes: JoinSet<(usize, Option<f64>)> = JoinSet::new();
    for (index, node) in pool.iter().enumerate() {
        let probe_client = client.clone();
        let url = node.ping_url.clone();
        let probe_cancel = cancel.clone();
        probes.spawn(async move {
            let ms = sf_ping_once(&probe_client, &url, &probe_cancel).await;
            (index, ms)
        });
    }
    while let Some(joined) = probes.join_next().await {
        if let Ok((index, Some(ms))) = joined {
            rtts[index] = Some(ms.round() as u64);
        }
    }

    // 节点优选：能 ping 通的优先，RTT 越小越靠前；全部不通时保留接口原始顺序
    let mut order: Vec<usize> = (0..pool.len()).collect();
    order.sort_by_key(|&index| (rtts[index].is_none(), rtts[index].unwrap_or(u64::MAX)));
    // 指定节点只有探测可达时才抢占首位；连 ping 都不通的节点排首位只会白耗下行预算，
    // 让真正可用的节点失去测量时间（实测会把整轮直接拖进镜像降级）
    let pinned_live = pinned_hit && rtts[0].is_some();
    if pinned_live {
        order.retain(|&index| index != 0);
        order.insert(0, 0);
    }

    let mut candidates: Vec<NodeCandidate> = pool
        .iter()
        .enumerate()
        .map(|(index, node)| NodeCandidate {
            id: node.id.clone(),
            name: sf_node_label(node),
            operator: if node.operator.is_empty() {
                "未知运营商".to_string()
            } else {
                node.operator.clone()
            },
            region: sf_node_region(node),
            rtt_ms: rtts[index],
            chosen: index == order[0],
        })
        .collect();

    let primary = order[0];
    // 指定节点未命中 / 不可达：回落到延迟最优节点，并在报告里说明
    if let Some(key) = pinned.map(str::trim).filter(|key| !key.is_empty()) {
        if !pinned_hit {
            degraded.push(format!(
                "指定节点 {key} 不可用，已回落到 {}",
                candidates[primary].name
            ));
        } else if !pinned_live {
            degraded.push(format!(
                "指定节点 {} 未响应探测，已回落到 {}",
                candidates[0].name, candidates[primary].name
            ));
        }
    }
    emit(SpeedProgress {
        phase: "nodes".to_string(),
        message: if pinned_live {
            format!(
                "已锁定指定节点 {} · 候选 {} 个",
                candidates[primary].name,
                candidates.len()
            )
        } else {
            format!(
                "speedtest.cn 返回 {} 个节点 · 主节点 {}",
                candidates.len(),
                candidates[primary].name
            )
        },
        down_mbps: 0.0,
        up_mbps: 0.0,
        samples: Vec::new(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    });

    // 延迟：主节点连续 3 次 ping
    emit(SpeedProgress {
        phase: "latency".to_string(),
        message: format!("测量 {} 延迟与抖动…", candidates[primary].name),
        down_mbps: 0.0,
        up_mbps: 0.0,
        samples: Vec::new(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    });
    let (latency, jitter) = measure_latency(&pool[primary].ping_url, &cancel).await;

    // 下载：从延迟最优节点开始，失败则切 spare，最多 2 次，整体不超出 down_ms
    let mut attempt = 0usize;
    let mut switches = 0usize;
    let mut best: Option<(usize, u64, f64, Vec<f64>)> = None;
    let down_deadline = Instant::now() + Duration::from_millis(down_ms);

    loop {
        let index = order[attempt];
        let node = pool[index];
        let remaining = down_deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        if remaining < SF_DOWN_MIN_MS {
            degraded.push("下行阶段剩余时间不足，未继续重试".to_string());
            break;
        }
        let base = SpeedProgress {
            phase: "download".to_string(),
            message: format!("通过 {} 测试下行吞吐…", sf_node_label(node)),
            down_mbps: 0.0,
            up_mbps: 0.0,
            samples: Vec::new(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        };
        emit(base.clone());
        // 指定节点被强制排首位时只给它一部分下行预算：坏节点失败后，
        // 延迟最优节点仍留有足够时间完成测量，不至于整轮直接降级到镜像
        let budget = if pinned_live && attempt == 0 && order.len() > 1 {
            ((remaining as f64 * 0.45) as u64).max(SF_DOWN_MIN_MS)
        } else {
            remaining
        };
        let outcome = sf_measure_download(
            client,
            &node.download_url,
            budget,
            cancel.clone(),
            emit,
            &base,
        )
        .await;
        if outcome.bytes > EPSILON_BYTES {
            best = Some((index, outcome.bytes, outcome.mbps, outcome.samples));
        }
        if !outcome.failed || cancel.load(Ordering::Relaxed) {
            break;
        }
        if switches >= SF_MAX_SWITCHES || attempt + 1 >= order.len() {
            degraded.push("备用节点已用尽，下行结果可能不可用".to_string());
            break;
        }
        switches += 1;
        attempt += 1;
        let next = order[attempt];
        degraded.push(format!(
            "{} 连续失败，切换至 {} 重试",
            sf_node_label(node),
            sf_node_label(pool[next])
        ));
        candidates[index].chosen = false;
        candidates[next].chosen = true;
    }

    let Some((chosen, down_bytes, down_mbps, samples)) = best else {
        // 指定节点排在首位时，失败不代表全部节点不可用，文案要指向真正的责任方
        degraded.push(match pinned.map(str::trim).filter(|key| !key.is_empty()) {
            Some(key) => format!("指定节点 {key} 及备用节点均未完成下载，已降级到镜像方案"),
            None => "speedtest.cn 全部节点均无法测速".to_string(),
        });
        return None;
    };
    let node = pool[chosen];

    // 归属地：locate 缺失的字段用节点信息补齐
    let (ip, mut isp, mut region, mut city, mut ip_source) = match located {
        Some(info) => info,
        None => (
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            "node".to_string(),
        ),
    };
    if isp.is_empty() {
        isp = if node.operator.is_empty() {
            "未知运营商".to_string()
        } else {
            node.operator.clone()
        };
        if !ip.is_empty() {
            ip_source = "node".to_string();
        }
    }
    if region.is_empty() {
        region = node.province.clone();
    }
    if city.is_empty() {
        city = node.city.clone();
    }

    // 上传
    let base = SpeedProgress {
        phase: "upload".to_string(),
        message: format!("通过 {} 测试上行吞吐…", sf_node_label(node)),
        down_mbps,
        up_mbps: 0.0,
        samples: samples.clone(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    };
    emit(base.clone());
    let (up_bytes, up_mbps, up_err) =
        sf_measure_upload(client, &node.upload_url, up_ms, cancel.clone(), emit, &base).await;
    if up_mbps.is_none() {
        degraded.push(format!(
            "上行测速失败：{}",
            up_err.unwrap_or_else(|| "未收到任何成功响应".to_string())
        ));
    }

    let report = SpeedReport {
        ip,
        isp,
        region,
        city,
        ip_source,
        node_id: node.id.clone(),
        node_name: candidates[chosen].name.clone(),
        node_operator: candidates[chosen].operator.clone(),
        node_region: candidates[chosen].region.clone(),
        candidates,
        latency_ms: latency,
        jitter_ms: jitter,
        down_mbps: Some(round2(down_mbps)),
        up_mbps,
        down_bytes,
        up_bytes,
        duration_ms: started.elapsed().as_millis() as u64,
        degraded: std::mem::take(degraded),
        cancelled: cancel.load(Ordering::Relaxed),
        ts_ms: now_ms(),
    };

    emit(SpeedProgress {
        phase: "done".to_string(),
        message: "测速完成".to_string(),
        down_mbps: report.down_mbps.unwrap_or(0.0),
        up_mbps: report.up_mbps.unwrap_or(0.0),
        samples,
        elapsed_ms: report.duration_ms,
    });
    Some(report)
}

// ================= 镜像节点 fallback（原实现，保留） =================

async fn probe_node(host: &'static str) -> Option<u64> {
    let lookup = tokio::time::timeout(
        Duration::from_millis(700),
        tokio::net::lookup_host((host, 443)),
    )
    .await
    .ok()?
    .ok()?;
    for addr in lookup.take(3) {
        let started = Instant::now();
        let connected = tokio::time::timeout(
            Duration::from_millis(700),
            tokio::net::TcpStream::connect(addr),
        )
        .await;
        if let Ok(Ok(_stream)) = connected {
            return Some(started.elapsed().as_millis() as u64);
        }
    }
    None
}

fn pick_node(rtts: &[(usize, u64)], isp: &str) -> Option<usize> {
    if rtts.is_empty() {
        return None;
    }
    let edu = isp.contains("教育") || isp.to_uppercase().contains("CERNET");
    let prefer = |index: usize| {
        let node = &NODES[index];
        if edu {
            node.operator == "CERNET"
        } else {
            node.operator == "BGP"
        }
    };
    let filtered: Vec<&(usize, u64)> = rtts.iter().filter(|(i, _)| prefer(*i)).collect();
    let pool: Vec<&(usize, u64)> = if filtered.is_empty() {
        rtts.iter().collect()
    } else {
        filtered
    };
    pool.iter().min_by_key(|(_, ms)| *ms).map(|(i, _)| *i)
}

/// 单连接单次下载，最多取 limit 字节，到期或被取消即停止
async fn download_once(
    client: Client,
    url: String,
    limit: u64,
    cancel: Arc<AtomicBool>,
    bytes: Arc<SharedBytes>,
    deadline: Instant,
) -> Result<u64, String> {
    let resp = client
        .get(&url)
        .header(RANGE, format!("bytes=0-{}", limit.saturating_sub(1)))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let mut stream = resp.bytes_stream();
    let mut got: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        let len = chunk.len() as u64;
        got += len;
        bytes.0.fetch_add(len, Ordering::Relaxed);
        if got >= limit || cancel.load(Ordering::Relaxed) || Instant::now() >= deadline {
            break;
        }
    }
    Ok(got)
}

/// 连接级下载协程：预算内反复拉取，直到到期/取消，或连续失败 3 次
async fn download_worker(
    client: Client,
    url: String,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    bytes: Arc<SharedBytes>,
) {
    let mut failures = 0u32;
    while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
        match download_once(
            client.clone(),
            url.clone(),
            DOWN_LIMIT_PER_CONN,
            cancel.clone(),
            bytes.clone(),
            deadline,
        )
        .await
        {
            Ok(got) => failures = if got > 0 { 0 } else { failures + 1 },
            Err(_) => failures += 1,
        }
        if failures >= 3 {
            break;
        }
        if failures > 0 {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// 下载测速：4 连接并发跑满 duration_ms，到时间才收尾
async fn measure_download(
    client: &Client,
    url: &str,
    duration_ms: u64,
    cancel: Arc<AtomicBool>,
    emit: &Emit,
    base: &SpeedProgress,
) -> (u64, f64, Vec<f64>) {
    let bytes = Arc::new(SharedBytes(AtomicU64::new(0)));
    let deadline = Instant::now() + Duration::from_millis(duration_ms);

    let mut set: JoinSet<()> = JoinSet::new();
    for _ in 0..DOWN_CONNECTIONS {
        set.spawn(download_worker(
            client.clone(),
            url.to_string(),
            deadline,
            cancel.clone(),
            bytes.clone(),
        ));
    }

    let started = Instant::now();
    let mut last = 0u64;
    let mut samples: Vec<f64> = Vec::new();
    let mut ticker = tokio::time::interval(Duration::from_millis(100));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let now = bytes.0.load(Ordering::Relaxed);
                let instant = (now - last) as f64 * 8.0 / 0.1 / 1_000_000.0;
                last = now;
                samples.push(round2(instant));
                if samples.len() > 80 {
                    samples.remove(0);
                }
                let elapsed = started.elapsed().as_millis() as u64;
                emit(SpeedProgress {
                    phase: "download".to_string(),
                    message: format!(
                        "多连接下载中 · 已接收 {:.1} MB",
                        now as f64 / 1_048_576.0
                    ),
                    down_mbps: instant,
                    up_mbps: base.up_mbps,
                    samples: samples.clone(),
                    elapsed_ms: base.elapsed_ms + elapsed,
                });
            }
            joined = set.join_next() => {
                // 所有下载协程都已退出（节点不可用），提前收尾以便切换到备用节点
                if joined.is_none() {
                    break;
                }
            }
        }
        if Instant::now() >= deadline || cancel.load(Ordering::Relaxed) {
            break;
        }
    }
    set.abort_all();
    while set.join_next().await.is_some() {}

    let elapsed = started.elapsed().as_secs_f64().max(0.05);
    let total = bytes.0.load(Ordering::Relaxed);
    let mbps = total as f64 * 8.0 / elapsed / 1_000_000.0;
    (total, mbps, samples)
}

async fn post_chunk(client: &Client, url: &str, payload: &[u8]) -> Result<(), String> {
    let resp = client
        .post(url)
        .body(payload.to_vec())
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("HTTP {}", resp.status().as_u16()))
    }
}

/// 单次上传：主端点失败时改用备选端点，成功才计入字节数
async fn upload_once(client: &Client, payload: &[u8], bytes: &AtomicU64) -> Result<(), String> {
    match post_chunk(client, UP_PRIMARY_URL, payload).await {
        Ok(()) => {
            bytes.fetch_add(UP_CHUNK_BYTES as u64, Ordering::Relaxed);
            Ok(())
        }
        Err(primary_err) => match post_chunk(client, UP_FALLBACK_URL, payload).await {
            Ok(()) => {
                bytes.fetch_add(UP_CHUNK_BYTES as u64, Ordering::Relaxed);
                Ok(())
            }
            Err(fallback_err) => Err(format!("主端点 {primary_err}，备选 {fallback_err}")),
        },
    }
}

async fn upload_worker(
    client: Client,
    payload: Arc<Vec<u8>>,
    bytes: Arc<AtomicU64>,
    last_error: Arc<Mutex<Option<String>>>,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
) {
    while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
        if let Err(err) = upload_once(&client, payload.as_slice(), &bytes).await {
            if let Ok(mut guard) = last_error.lock() {
                *guard = Some(err);
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
}

/// 上传测速：3 连接循环 POST 2MB 跑满 duration_ms，每 200ms 推送累计进度
async fn measure_upload(
    client: &Client,
    duration_ms: u64,
    cancel: Arc<AtomicBool>,
    emit: &Emit,
    base: &SpeedProgress,
) -> (u64, Option<f64>, Option<String>) {
    let payload = Arc::new(vec![0u8; UP_CHUNK_BYTES]);
    let bytes = Arc::new(AtomicU64::new(0));
    let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let started = Instant::now();
    let deadline = started + Duration::from_millis(duration_ms);

    let mut set: JoinSet<()> = JoinSet::new();
    for _ in 0..UP_CONNECTIONS {
        set.spawn(upload_worker(
            client.clone(),
            payload.clone(),
            bytes.clone(),
            last_error.clone(),
            cancel.clone(),
            deadline,
        ));
    }

    let mut ticker = tokio::time::interval(Duration::from_millis(UP_TICK_MS));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let total = bytes.load(Ordering::Relaxed);
                let elapsed = started.elapsed().as_secs_f64().max(0.05);
                // 当前累计平均值，避免进度跳变
                let mbps = round2(total as f64 * 8.0 / elapsed / 1_000_000.0);
                emit(SpeedProgress {
                    phase: "upload".to_string(),
                    message: format!(
                        "上传测试中 · 已发送 {:.1} MB",
                        total as f64 / 1_048_576.0
                    ),
                    down_mbps: base.down_mbps,
                    up_mbps: mbps,
                    samples: base.samples.clone(),
                    elapsed_ms: base.elapsed_ms + started.elapsed().as_millis() as u64,
                });
            }
            joined = set.join_next() => {
                if joined.is_none() {
                    break;
                }
            }
        }
        if Instant::now() >= deadline || cancel.load(Ordering::Relaxed) {
            break;
        }
    }
    set.abort_all();
    while set.join_next().await.is_some() {}

    let total = bytes.load(Ordering::Relaxed);
    let elapsed = started.elapsed().as_secs_f64().max(0.05);
    let mbps = if total == 0 {
        None
    } else {
        Some(round2(total as f64 * 8.0 / elapsed / 1_000_000.0))
    };
    let err = last_error.lock().ok().and_then(|guard| guard.clone());
    (total, mbps, err)
}

/// 延迟采样：对测试节点做多次 TCP 握手，取最小值；抖动取相邻差值绝对均值。
/// 只统计 TCP 建连耗时，不含 DNS 解析与 TLS/HTTP 往返。
async fn measure_latency(url: &str, cancel: &AtomicBool) -> (Option<f64>, Option<f64>) {
    const SAMPLES: usize = 5;
    const CONNECT_TIMEOUT_MS: u64 = 900;

    let Ok(parsed) = reqwest::Url::parse(url) else {
        return (None, None);
    };
    let Some(host) = parsed.host_str() else {
        return (None, None);
    };
    let port = parsed.port_or_known_default().unwrap_or(443);
    let Ok(mut addrs) = tokio::net::lookup_host((host, port)).await else {
        return (None, None);
    };
    let Some(addr) = addrs.next() else {
        return (None, None);
    };

    let mut samples: Vec<f64> = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let started = Instant::now();
        if let Ok(Ok(stream)) = tokio::time::timeout(
            Duration::from_millis(CONNECT_TIMEOUT_MS),
            tokio::net::TcpStream::connect(addr),
        )
        .await
        {
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
            drop(stream);
        }
    }
    if samples.is_empty() {
        return (None, None);
    }
    // 取最小值：平均值会把偶发排队与重传算进去
    let best = samples.iter().cloned().fold(f64::INFINITY, f64::min);
    let jitter = if samples.len() > 1 {
        samples.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (samples.len() - 1) as f64
    } else {
        0.0
    };
    (
        Some((best * 10.0).round() / 10.0),
        Some((jitter * 10.0).round() / 10.0),
    )
}

/// 镜像节点方案：TCP 探测优选 → 延迟 → 下载 → 上传（节点发现失败或 speedtest.cn 节点全挂时使用）
async fn run_mirror_fallback(
    client: Client,
    located: Option<(String, String, String, String, String)>,
    cancel: Arc<AtomicBool>,
    emit: Emit,
    down_ms: u64,
    up_ms: u64,
    total_started: Instant,
    mut degraded: Vec<String>,
) -> SpeedReport {
    // 这里先克隆一份归属地信息：镜像节点全挂时还要把它交给 Cloudflare 兜底流程
    let (ip, isp, region, city, ip_source) = match located.clone() {
        Some(info) => info,
        None => (
            String::new(),
            "未知运营商".to_string(),
            "未知地区".to_string(),
            String::new(),
            "none".to_string(),
        ),
    };

    // 节点探测（并行 TCP 握手）
    let mut base = SpeedProgress {
        phase: "nodes".to_string(),
        message: "探测镜像节点延迟…".to_string(),
        down_mbps: 0.0,
        up_mbps: 0.0,
        samples: Vec::new(),
        elapsed_ms: total_started.elapsed().as_millis() as u64,
    };
    emit(base.clone());

    let mut rtt_set: JoinSet<(usize, Option<u64>)> = JoinSet::new();
    for (index, node) in NODES.iter().enumerate() {
        rtt_set.spawn(async move { (index, probe_node(node.host).await) });
    }
    let mut rtts: Vec<(usize, u64)> = Vec::new();
    while let Some(joined) = rtt_set.join_next().await {
        if let Ok((index, Some(ms))) = joined {
            rtts.push((index, ms));
        }
    }
    let mut candidates: Vec<NodeCandidate> = NODES
        .iter()
        .enumerate()
        .map(|(index, node)| NodeCandidate {
            id: node.id.to_string(),
            name: node.name.to_string(),
            operator: node.operator.to_string(),
            region: node.region.to_string(),
            rtt_ms: rtts.iter().find(|(i, _)| *i == index).map(|(_, ms)| *ms),
            chosen: false,
        })
        .collect();

    let chosen_index = pick_node(&rtts, &isp);
    let mut node_index = match chosen_index {
        Some(index) => index,
        // 镜像节点全部不可达：继续沿降级阶梯退到 Cloudflare 公共测速
        None => {
            degraded.push("镜像节点均不可达，已降级为 Cloudflare 公共测速".to_string());
            return run_cloudflare_fallback(
                client,
                located.clone(),
                cancel,
                emit,
                down_ms,
                up_ms,
                total_started,
                degraded,
            )
            .await;
        }
    };
    candidates[node_index].chosen = true;
    let node = &NODES[node_index];

    // 延迟采样
    base.phase = "latency".to_string();
    base.message = format!("测量 {} 延迟与抖动…", node.name);
    base.elapsed_ms = total_started.elapsed().as_millis() as u64;
    emit(base.clone());
    let (latency, jitter) = measure_latency(node.url, &cancel).await;

    // 下载吞吐：跑满 down_ms，失败时在固定预算内切换一次备用节点
    base.phase = "download".to_string();
    base.message = format!("通过 {} 测试下载吞吐…", node.name);
    base.elapsed_ms = total_started.elapsed().as_millis() as u64;
    emit(base.clone());
    let mut down_total: u64 = 0;
    let mut down_mbps: f64 = 0.0;
    let mut samples: Vec<f64> = Vec::new();
    let mut tried: Vec<usize> = Vec::new();
    // 首次下载跑满 down_ms；失败后才开启 2s 切换预算，保证下载阶段总时长 ≤ down_ms + 2s
    let mut switch_deadline: Option<Instant> = None;
    loop {
        tried.push(node_index);
        let target = &NODES[node_index];
        let duration = match switch_deadline {
            Some(deadline) => deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u64,
            None => down_ms,
        };
        if tried.len() > 1 && duration < DOWN_MIN_RETRY_MS {
            degraded.push("备用节点重试预算不足，下载结果可能偏低".to_string());
            break;
        }
        let (bytes, mbps, points) =
            measure_download(&client, target.url, duration, cancel.clone(), &emit, &base).await;
        if bytes > EPSILON_BYTES {
            down_total = bytes;
            down_mbps = mbps;
            samples = points;
            break;
        }
        if switch_deadline.is_none() {
            switch_deadline = Some(Instant::now() + Duration::from_millis(DOWN_SWITCH_BUDGET_MS));
        }
        let next = rtts
            .iter()
            .filter(|(i, _)| !tried.contains(i))
            .min_by_key(|(_, ms)| *ms)
            .map(|(i, _)| *i);
        match next {
            Some(next) => {
                degraded.push(format!(
                    "{} 无有效数据，已切换至 {} 重试",
                    target.name, NODES[next].name
                ));
                candidates[next].chosen = true;
                candidates[*tried.last().unwrap()].chosen = false;
                node_index = next;
                base.message = format!("切换至 {} 重试…", NODES[next].name);
                base.elapsed_ms = total_started.elapsed().as_millis() as u64;
                emit(base.clone());
            }
            None => {
                degraded.push("所有候选节点均无法测速，下载结果为空".to_string());
                break;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
    }
    let node = &NODES[node_index];

    // 镜像节点也没拿到下行数据：给出可操作提示，下行结果标记为空而不是 0
    if next_tier(SpeedTier::Mirror, down_total > EPSILON_BYTES) == SpeedTier::Cloudflare {
        degraded.push("镜像节点未取得下行数据，请检查网络连接、系统代理或防火墙后重试".to_string());
    }
    let down_mbps_opt = if down_total > 0 {
        Some((down_mbps * 10.0).round() / 10.0)
    } else {
        None
    };

    // 上传吞吐：持续 up_ms，每 200ms 推送累计进度
    base.phase = "upload".to_string();
    base.message = "测试上传吞吐…".to_string();
    base.down_mbps = down_mbps;
    base.samples = samples.clone();
    base.elapsed_ms = total_started.elapsed().as_millis() as u64;
    emit(base.clone());
    let (up_bytes, up_mbps, up_err) =
        measure_upload(&client, up_ms, cancel.clone(), &emit, &base).await;
    if up_mbps.is_none() {
        degraded.push(format!(
            "上传测速失败：{}",
            up_err.unwrap_or_else(|| "未收到任何成功响应".to_string())
        ));
    }

    let report = SpeedReport {
        ip,
        isp,
        region,
        city,
        ip_source,
        node_id: node.id.to_string(),
        node_name: node.name.to_string(),
        node_operator: node.operator.to_string(),
        node_region: node.region.to_string(),
        candidates,
        latency_ms: latency,
        jitter_ms: jitter,
        down_mbps: down_mbps_opt,
        up_mbps,
        down_bytes: down_total,
        up_bytes,
        duration_ms: total_started.elapsed().as_millis() as u64,
        degraded,
        cancelled: cancel.load(Ordering::Relaxed),
        ts_ms: now_ms(),
    };

    emit(SpeedProgress {
        phase: "done".to_string(),
        message: "测速完成".to_string(),
        down_mbps,
        up_mbps: report.up_mbps.unwrap_or(0.0),
        samples: samples.clone(),
        elapsed_ms: report.duration_ms,
    });
    report
}

/// 最后一级降级：Cloudflare 公共测速（下行 + 现有上传端点），
/// 仍然拿不到数据时在 degraded 里写入可操作提示，避免静默失败
async fn run_cloudflare_fallback(
    client: Client,
    located: Option<(String, String, String, String, String)>,
    cancel: Arc<AtomicBool>,
    emit: Emit,
    down_ms: u64,
    up_ms: u64,
    total_started: Instant,
    mut degraded: Vec<String>,
) -> SpeedReport {
    let (ip, isp, region, city, ip_source) = located.unwrap_or_else(|| {
        (
            String::new(),
            "未知运营商".to_string(),
            "未知地区".to_string(),
            String::new(),
            "none".to_string(),
        )
    });

    let mut base = SpeedProgress {
        phase: "latency".to_string(),
        message: "测量 Cloudflare 公共测速节点延迟…".to_string(),
        down_mbps: 0.0,
        up_mbps: 0.0,
        samples: Vec::new(),
        elapsed_ms: total_started.elapsed().as_millis() as u64,
    };
    emit(base.clone());
    let (latency, jitter) = measure_latency(CF_DOWN_URL, &cancel).await;

    base.phase = "download".to_string();
    base.message = "通过 Cloudflare 测试下行吞吐…".to_string();
    base.elapsed_ms = total_started.elapsed().as_millis() as u64;
    emit(base.clone());
    let (down_bytes, down_mbps, samples) = if cancel.load(Ordering::Relaxed) {
        (0u64, 0.0f64, Vec::new())
    } else {
        measure_download(&client, CF_DOWN_URL, down_ms, cancel.clone(), &emit, &base).await
    };

    // Cloudflare 也拿不到数据：阶梯走到 Failed，报告里给出可操作提示
    if next_tier(SpeedTier::Cloudflare, down_bytes > EPSILON_BYTES) == SpeedTier::Failed {
        degraded.push("所有测速方案均不可用，请检查网络连接、系统代理或防火墙后重试".to_string());
    }

    base.phase = "upload".to_string();
    base.message = "测试上传吞吐…".to_string();
    base.down_mbps = down_mbps;
    base.samples = samples.clone();
    base.elapsed_ms = total_started.elapsed().as_millis() as u64;
    emit(base.clone());
    let (up_bytes, up_mbps, up_err) = if cancel.load(Ordering::Relaxed) {
        (0u64, None, None)
    } else {
        measure_upload(&client, up_ms, cancel.clone(), &emit, &base).await
    };
    if up_mbps.is_none() {
        degraded.push(format!(
            "上传测速失败：{}",
            up_err.unwrap_or_else(|| "未收到任何成功响应".to_string())
        ));
    }

    let down_mbps = if down_bytes > 0 {
        Some((down_mbps * 10.0).round() / 10.0)
    } else {
        None
    };
    let report = SpeedReport {
        ip,
        isp,
        region,
        city,
        ip_source,
        node_id: "cloudflare".to_string(),
        node_name: "Cloudflare 公共测速".to_string(),
        node_operator: "Cloudflare".to_string(),
        node_region: "境外".to_string(),
        candidates: Vec::new(),
        latency_ms: latency,
        jitter_ms: jitter,
        down_mbps,
        up_mbps,
        down_bytes,
        up_bytes,
        duration_ms: total_started.elapsed().as_millis() as u64,
        degraded,
        cancelled: cancel.load(Ordering::Relaxed),
        ts_ms: now_ms(),
    };

    emit(SpeedProgress {
        phase: "done".to_string(),
        message: "测速完成".to_string(),
        down_mbps: report.down_mbps.unwrap_or(0.0),
        up_mbps: report.up_mbps.unwrap_or(0.0),
        samples,
        elapsed_ms: report.duration_ms,
    });
    report
}

/// 测速主流程：归属地 → speedtest.cn 节点发现 → 延迟 → 下载 → 上传
/// 节点发现失败或节点全部不可用时，回退到镜像节点方案
/// `node_id` 为用户指定/锁定的 speedtest.cn 节点 id，命中则优先使用，未命中回落到延迟最优节点
pub async fn run(
    cancel: Arc<AtomicBool>,
    emit: Emit,
    down_ms: u64,
    up_ms: u64,
    node_id: Option<String>,
) -> SpeedReport {
    let started = Instant::now();
    // 与命令层共用同一组上下限，避免设置值在这一层被静默放大
    let down_ms = down_ms.clamp(MIN_DOWN_MS, MAX_DOWN_MS);
    let up_ms = up_ms.clamp(MIN_UP_MS, MAX_UP_MS);
    let pinned = node_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let mirror_client = client();

    let sf = sf_client();
    let mut degraded: Vec<String> = Vec::new();

    // 1) 归属地：与节点发现并行，避免归属地接口慢时白白推迟测速开始
    emit(SpeedProgress {
        phase: "locate".to_string(),
        message: "解析公网 IP 与运营商…".to_string(),
        down_mbps: 0.0,
        up_mbps: 0.0,
        samples: Vec::new(),
        elapsed_ms: 0,
    });
    let locate_client = mirror_client.clone();
    let mut locate_task = tokio::spawn(async move { locate(&locate_client).await });

    // 2) speedtest.cn 节点发现
    emit(SpeedProgress {
        phase: "nodes".to_string(),
        message: "从 speedtest.cn 获取就近测速节点…".to_string(),
        down_mbps: 0.0,
        up_mbps: 0.0,
        samples: Vec::new(),
        elapsed_ms: started.elapsed().as_millis() as u64,
    });
    let discovered = match tokio::select! {
        result = discover_nodes(&sf) => Some(result),
        _ = wait_cancel(&cancel) => None,
    } {
        Some(result) => result,
        None => {
            locate_task.abort();
            degraded.push("测速已取消（节点发现阶段）".to_string());
            return cancelled_report(None, started, degraded);
        }
    };

    // 归属地结果：节点发现期间已在后台跑完，这里只取回结果
    let located = match tokio::select! {
        joined = &mut locate_task => Some(joined),
        _ = wait_cancel(&cancel) => None,
    } {
        Some(Ok(Ok(info))) => Some(info),
        Some(Ok(Err(err))) => {
            degraded.push(format!("归属地解析失败：{err}，改用节点信息补齐"));
            None
        }
        Some(Err(err)) => {
            degraded.push(format!("归属地解析任务异常：{err}，改用节点信息补齐"));
            None
        }
        None => {
            locate_task.abort();
            degraded.push("测速已取消".to_string());
            return cancelled_report(None, started, degraded);
        }
    };

    // 3) 降级判定：节点接口失败 / 解密失败 / 列表为空都直接退到镜像节点
    if next_tier(SpeedTier::Primary, primary_available(&discovered)) == SpeedTier::Mirror {
        match &discovered {
            Ok(_) => degraded.push("节点服务未返回可用节点，已降级为镜像节点".to_string()),
            Err(err) => degraded.push(format!("节点服务不可用（{err}），已降级为镜像节点")),
        }
    } else if let Ok(nodes) = &discovered {
        if let Some(report) = run_speedtest_cn(
            &sf,
            nodes,
            pinned,
            located.clone(),
            cancel.clone(),
            &emit,
            down_ms,
            up_ms,
            started,
            &mut degraded,
        )
        .await
        {
            return report;
        }
        degraded.push("speedtest.cn 全部节点不可达，已降级为镜像节点".to_string());
    }

    // 用户已取消时不再启动镜像回退，避免继续占用带宽
    if cancel.load(Ordering::Relaxed) {
        degraded.push("测速已取消".to_string());
        return cancelled_report(located, started, degraded);
    }

    run_mirror_fallback(
        mirror_client,
        located,
        cancel,
        emit,
        down_ms,
        up_ms,
        started,
        degraded,
    )
    .await
}

/// 取消时返回的空报告：只保留已解析到的归属地信息
fn cancelled_report(
    located: Option<(String, String, String, String, String)>,
    started: Instant,
    degraded: Vec<String>,
) -> SpeedReport {
    let (ip, isp, region, city, ip_source) = located.unwrap_or_else(|| {
        (
            String::new(),
            "未知运营商".to_string(),
            "未知地区".to_string(),
            String::new(),
            "none".to_string(),
        )
    });
    SpeedReport {
        ip,
        isp,
        region,
        city,
        ip_source,
        node_id: String::new(),
        node_name: String::new(),
        node_operator: String::new(),
        node_region: String::new(),
        candidates: Vec::new(),
        latency_ms: None,
        jitter_ms: None,
        down_mbps: None,
        up_mbps: None,
        down_bytes: 0,
        up_bytes: 0,
        duration_ms: started.elapsed().as_millis() as u64,
        degraded,
        cancelled: true,
        ts_ms: now_ms(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_emit() -> Emit {
        Arc::new(|_progress: SpeedProgress| {})
    }

    fn sf_node(id: &str, operator: &str) -> SfNode {
        SfNode {
            id: id.to_string(),
            host: format!("{id}.speedtest.cn"),
            province: "浙江".to_string(),
            city: "杭州".to_string(),
            operator: operator.to_string(),
            sponsor: id.to_string(),
            ping_url: format!("https://{id}.speedtest.cn/ping"),
            download_url: format!("https://{id}.speedtest.cn/down"),
            upload_url: format!("https://{id}.speedtest.cn/up"),
        }
    }

    fn sample_nodes(count: usize) -> Vec<SfNode> {
        (0..count)
            .map(|index| sf_node(&format!("node-{index}"), "电信"))
            .collect()
    }

    /// 指定节点命中：排到候选池首位，候选数不超过上限
    #[test]
    fn pinned_node_hit_moves_to_front() {
        let nodes = sample_nodes(6);
        let (pool, hit) = build_node_pool(&nodes, Some("node-4"));
        assert!(hit, "指定节点应命中");
        assert_eq!(pool.first().copied(), Some(4), "指定节点应排首位");
        assert_eq!(pool.len(), SF_MAX_CANDIDATES, "候选数应被上限截断");
        assert!(!pool[1..].contains(&4), "指定节点不应重复出现");
    }

    /// 指定节点不存在：候选池保持接口顺序，hit=false 由主流程写回落说明
    #[test]
    fn pinned_node_missing_falls_back_to_auto() {
        let nodes = sample_nodes(6);
        let (pool, hit) = build_node_pool(&nodes, Some("not-exist"));
        assert!(!hit, "不存在的节点不应命中");
        assert_eq!(pool, vec![0, 1, 2, 3]);
        // 空白 id 等同于未指定
        let (pool, hit) = build_node_pool(&nodes, Some("   "));
        assert!(!hit);
        assert_eq!(pool, vec![0, 1, 2, 3]);
        // 未指定节点时同样走自动优选
        let (_, hit) = build_node_pool(&nodes, None);
        assert!(!hit);
    }

    /// 候选为空：主引擎不可用，降级到镜像节点
    #[test]
    fn empty_candidates_degrade_to_mirror() {
        let empty: Result<Vec<SfNode>, String> = Ok(Vec::new());
        assert!(!primary_available(&empty));
        assert_eq!(
            next_tier(SpeedTier::Primary, primary_available(&empty)),
            SpeedTier::Mirror
        );
        // 有候选时停留在主引擎
        let ok: Result<Vec<SfNode>, String> = Ok(sample_nodes(1));
        assert_eq!(
            next_tier(SpeedTier::Primary, primary_available(&ok)),
            SpeedTier::Primary
        );
    }

    /// 节点接口失败（超时/非 JSON/解密异常）同样降级到镜像节点
    #[test]
    fn nodes_api_failure_degrades_to_mirror() {
        let failed: Result<Vec<SfNode>, String> = Err("节点接口返回非 JSON".to_string());
        assert!(!primary_available(&failed));
        assert_eq!(
            next_tier(SpeedTier::Primary, primary_available(&failed)),
            SpeedTier::Mirror
        );
        // 真实解析失败路径也返回 Err，不会得到可用候选
        assert!(parse_nodes("{\"data\":\"bm90LWFlcw==\"}").is_err());
    }

    /// 降级顺序：主引擎 → 镜像 → Cloudflare → 失败，逐级前进；候选可用时原地停留
    #[test]
    fn fallback_order_is_primary_mirror_cloudflare_failed() {
        assert_eq!(next_tier(SpeedTier::Primary, false), SpeedTier::Mirror);
        assert_eq!(next_tier(SpeedTier::Mirror, false), SpeedTier::Cloudflare);
        assert_eq!(next_tier(SpeedTier::Cloudflare, false), SpeedTier::Failed);
        assert_eq!(next_tier(SpeedTier::Failed, false), SpeedTier::Failed);
        assert_eq!(next_tier(SpeedTier::Primary, true), SpeedTier::Primary);
        assert_eq!(next_tier(SpeedTier::Mirror, true), SpeedTier::Mirror);
        assert_eq!(
            next_tier(SpeedTier::Cloudflare, true),
            SpeedTier::Cloudflare
        );
    }

    #[tokio::test]
    #[ignore]
    async fn speed_selftest() {
        let cancel = Arc::new(AtomicBool::new(false));
        let report = run(cancel, empty_emit(), 5_000, 3_000, None).await;

        println!("===== speed_selftest report =====");
        println!("{report:#?}");
        println!(
            "SUMMARY node={} operator={} region={} latency={:?} jitter={:?} down={:?} up={:?} down_bytes={} up_bytes={} duration={} cancelled={} degraded={:?}",
            report.node_name,
            report.node_operator,
            report.node_region,
            report.latency_ms,
            report.jitter_ms,
            report.down_mbps,
            report.up_mbps,
            report.down_bytes,
            report.up_bytes,
            report.duration_ms,
            report.cancelled,
            report.degraded
        );
        assert!(
            (4_000..=15_000).contains(&report.duration_ms),
            "duration_ms 越界：{}",
            report.duration_ms
        );
        assert!(
            report.down_mbps.unwrap_or(0.0) > 0.0,
            "下行速率为空：{:?}",
            report.down_mbps
        );
        assert!(report.down_bytes > 0, "下行字节为 0");
        assert!(!report.node_name.is_empty(), "节点名称为空");
        assert!(!report.cancelled, "未取消却报告 cancelled");
    }

    #[tokio::test]
    #[ignore]
    async fn speed_cancel_selftest() {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            flag.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let report = run(cancel, empty_emit(), 5_000, 3_000, None).await;
        let wall = started.elapsed().as_millis() as u64;
        println!("===== speed_cancel_selftest report =====");
        println!("{report:#?}");
        println!("wall_clock_ms = {wall}");
        assert!(wall < 2_000, "取消耗时 {wall} ms，超过 2 秒");
        assert!(
            report.duration_ms < 8_000,
            "duration_ms = {}，取消未生效",
            report.duration_ms
        );
    }
}
