use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::task::JoinSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DnsCandidate {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub group: String,
}

impl DnsCandidate {
    fn new(name: &str, ip: &str, group: &str) -> Self {
        Self {
            id: ip.to_string(),
            name: name.to_string(),
            ip: ip.to_string(),
            group: group.to_string(),
        }
    }
}

/// 内置国内主流公共 DNS。分组仅用于界面展示与筛选，不影响测试逻辑。
pub fn builtin_candidates() -> Vec<DnsCandidate> {
    vec![
        DnsCandidate::new("阿里公共 DNS", "223.5.5.5", "国内公共"),
        DnsCandidate::new("阿里公共 DNS · 备", "223.6.6.6", "国内公共"),
        DnsCandidate::new("腾讯 DNSPod", "119.29.29.29", "国内公共"),
        DnsCandidate::new("腾讯 DNSPod · 备", "182.254.116.116", "国内公共"),
        DnsCandidate::new("114DNS", "114.114.114.114", "国内公共"),
        DnsCandidate::new("114DNS · 备", "114.114.115.115", "国内公共"),
        DnsCandidate::new("百度 DNS", "180.76.76.76", "国内公共"),
        DnsCandidate::new("CNNIC sDNS", "1.2.4.8", "国内公共"),
        DnsCandidate::new("CNNIC sDNS · 备", "210.2.4.8", "国内公共"),
        DnsCandidate::new("火山引擎 DNS", "180.184.1.1", "国内公共"),
        DnsCandidate::new("Cloudflare", "1.1.1.1", "国际对照"),
        DnsCandidate::new("Google Public DNS", "8.8.8.8", "国际对照"),
    ]
}

fn default_domains() -> Vec<String> {
    vec![
        "www.baidu.com".to_string(),
        "www.qq.com".to_string(),
        "www.taobao.com".to_string(),
        "www.jd.com".to_string(),
        "www.bilibili.com".to_string(),
    ]
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsScore {
    pub id: String,
    pub name: String,
    pub ip: String,
    pub group: String,
    pub min_ms: f64,
    pub avg_ms: f64,
    pub jitter_ms: f64,
    pub loss: f64,
    pub score: f64,
    pub success: u32,
    pub total: u32,
    pub sample_answer: Option<String>,
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchProgress {
    pub phase: String,
    pub round: u32,
    pub total_rounds: u32,
    pub completed: usize,
    pub total: usize,
    pub elapsed_ms: u64,
    pub results: Vec<DnsScore>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub results: Vec<DnsScore>,
    pub recommended_id: Option<String>,
    pub duration_ms: u64,
    pub total_queries: usize,
    pub failed_queries: usize,
    pub cancelled: bool,
}

#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub rounds: u32,
    pub timeout_ms: u64,
    pub domains: Vec<String>,
    pub candidates: Vec<DnsCandidate>,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            rounds: DEFAULT_ROUNDS,
            timeout_ms: 800,
            domains: default_domains(),
            candidates: builtin_candidates(),
        }
    }
}

#[derive(Default, Clone)]
struct Agg {
    samples: Vec<f64>,
    failures: u32,
    sample_answer: Option<String>,
}

pub const DEFAULT_ROUNDS: u32 = 5;
pub const MIN_ROUNDS: u32 = 3;
pub const MAX_ROUNDS: u32 = 9;
/// 轮间固定间隔
const ROUND_GAP_MS: u64 = 250;
/// 单轮最短时长：与轮间间隔共同保证 5 轮总耗时 ≥3s，避免测速瞬间结束
const ROUND_MIN_MS: u64 = 800;

/// 可取消的等待，返回 true 表示期间被取消
async fn sleep_cancelable(ms: u64, cancel: &Arc<AtomicBool>) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return true;
        }
        let remain = deadline.saturating_duration_since(Instant::now());
        if remain.is_zero() {
            return false;
        }
        tokio::time::sleep(remain.min(Duration::from_millis(50))).await;
    }
}

/// 并行执行 DNS 基准测试。每轮内所有 (解析器 × 域名) 组合并发发起，
/// 轮次之间固定间隔 250ms 并保证单轮最短时长，使多轮结果能体现真实稳定性。
pub async fn run_benchmark(
    cfg: BenchConfig,
    cancel: Arc<AtomicBool>,
    emit: Arc<dyn Fn(BenchProgress) + Send + Sync>,
) -> BenchReport {
    let started = Instant::now();
    let candidates = if cfg.candidates.is_empty() {
        builtin_candidates()
    } else {
        cfg.candidates
    };
    let domains = if cfg.domains.is_empty() {
        default_domains()
    } else {
        cfg.domains
    };
    let rounds = cfg.rounds.clamp(MIN_ROUNDS, MAX_ROUNDS);
    let total = candidates.len() * domains.len() * rounds as usize;

    let aggs: Arc<Mutex<Vec<Agg>>> = Arc::new(Mutex::new(vec![Agg::default(); candidates.len()]));
    let mut completed = 0usize;
    let mut last_emit = Instant::now();
    let mut cancelled = false;

    for round in 1..=rounds {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let round_started = Instant::now();

        let mut set: JoinSet<(usize, bool, f64, Option<String>)> = JoinSet::new();
        for (idx, srv) in candidates.iter().enumerate() {
            let Ok(ip) = srv.ip.parse::<Ipv4Addr>() else {
                continue;
            };
            for domain in &domains {
                let domain = domain.clone();
                let timeout_ms = cfg.timeout_ms;
                set.spawn(async move {
                    let first = query_with_retry(ip, &domain, timeout_ms).await;
                    match first {
                        Ok((rtt, answer)) => (idx, true, rtt, answer),
                        Err(_) => (idx, false, 0.0, None),
                    }
                });
            }
        }

        while let Some(joined) = set.join_next().await {
            if let Ok((idx, ok, rtt, answer)) = joined {
                completed += 1;
                if let Ok(mut guard) = aggs.lock() {
                    if let Some(agg) = guard.get_mut(idx) {
                        if ok {
                            agg.samples.push(rtt);
                            if agg.sample_answer.is_none() {
                                agg.sample_answer = answer;
                            }
                        } else {
                            agg.failures += 1;
                        }
                    }
                }
            }
            if last_emit.elapsed() >= Duration::from_millis(140) {
                last_emit = Instant::now();
                emit(BenchProgress {
                    phase: "running".into(),
                    round,
                    total_rounds: rounds,
                    completed,
                    total,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    results: snapshot(&candidates, &aggs),
                });
            }
            if cancel.load(Ordering::Relaxed) {
                set.abort_all();
                cancelled = true;
                break;
            }
        }

        if cancelled {
            break;
        }

        // 每轮结束都推送一次，前端据此推进轮次进度
        emit(BenchProgress {
            phase: "running".into(),
            round,
            total_rounds: rounds,
            completed,
            total,
            elapsed_ms: started.elapsed().as_millis() as u64,
            results: snapshot(&candidates, &aggs),
        });

        if round < rounds {
            if sleep_cancelable(ROUND_GAP_MS, &cancel).await {
                cancelled = true;
                break;
            }
            let spent = round_started.elapsed().as_millis() as u64;
            if spent < ROUND_MIN_MS && sleep_cancelable(ROUND_MIN_MS - spent, &cancel).await {
                cancelled = true;
                break;
            }
        }
    }

    if cancel.load(Ordering::Relaxed) {
        cancelled = true;
    }

    let results = snapshot(&candidates, &aggs);
    let recommended_id = results.iter().find(|r| r.recommended).map(|r| r.id.clone());
    let failed_queries = results.iter().map(|r| (r.total - r.success) as usize).sum();

    let report = BenchReport {
        results,
        recommended_id,
        duration_ms: started.elapsed().as_millis() as u64,
        total_queries: total,
        failed_queries,
        cancelled,
    };

    emit(BenchProgress {
        phase: if cancelled {
            "cancelled".into()
        } else {
            "done".into()
        },
        round: rounds,
        total_rounds: rounds,
        completed,
        total,
        elapsed_ms: report.duration_ms,
        results: report.results.clone(),
    });

    report
}

fn snapshot(candidates: &[DnsCandidate], aggs: &Arc<Mutex<Vec<Agg>>>) -> Vec<DnsScore> {
    let guard = match aggs.lock() {
        Ok(g) => g,
        Err(_) => return Vec::new(),
    };
    let mut rows: Vec<DnsScore> = candidates
        .iter()
        .zip(guard.iter())
        .map(|(cand, agg)| {
            let total = (agg.samples.len() + agg.failures as usize) as u32;
            let success = agg.samples.len() as u32;
            let (min_ms, avg_ms, jitter_ms) = match agg.samples.len() {
                0 => (0.0, 0.0, 0.0),
                _ => {
                    let min = agg.samples.iter().cloned().fold(f64::INFINITY, f64::min);
                    let avg = agg.samples.iter().sum::<f64>() / agg.samples.len() as f64;
                    let var = agg
                        .samples
                        .iter()
                        .map(|s| (s - avg) * (s - avg))
                        .sum::<f64>()
                        / agg.samples.len() as f64;
                    (round2(min), round2(avg), round2(var.sqrt()))
                }
            };
            let loss = if total == 0 {
                0.0
            } else {
                round2(agg.failures as f64 / total as f64 * 100.0)
            };
            let score = if success == 0 {
                0.0
            } else {
                round2(score_of(avg_ms, jitter_ms, loss))
            };
            DnsScore {
                id: cand.id.clone(),
                name: cand.name.clone(),
                ip: cand.ip.clone(),
                group: cand.group.clone(),
                min_ms,
                avg_ms,
                jitter_ms,
                loss,
                score,
                success,
                total,
                sample_answer: agg.sample_answer.clone(),
                recommended: false,
            }
        })
        .collect();

    rows.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.avg_ms
                    .partial_cmp(&b.avg_ms)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    // 推荐规则：丢包率 ≤ 2% 中评分最高者；全部丢包时退化为评分最高者并保持可用
    let best_index = rows
        .iter()
        .position(|r| r.total > 0 && r.success > 0 && r.loss <= 2.0)
        .or_else(|| rows.iter().position(|r| r.success > 0));
    if let Some(index) = best_index {
        rows[index].recommended = true;
    }
    rows
}

fn score_of(avg_ms: f64, jitter_ms: f64, loss_pct: f64) -> f64 {
    let latency = (100.0 - (avg_ms - 6.0).max(0.0) * 1.35).clamp(0.0, 100.0);
    let jitter = (100.0 - jitter_ms * 9.0).clamp(0.0, 100.0);
    let loss = (100.0 - loss_pct * 2.0).clamp(0.0, 100.0);
    latency * 0.55 + jitter * 0.25 + loss * 0.20
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

async fn query_with_retry(
    server: Ipv4Addr,
    domain: &str,
    timeout_ms: u64,
) -> Result<(f64, Option<String>), String> {
    let mut last_err = String::from("timeout");
    for _ in 0..2 {
        match query_once(server, domain, timeout_ms).await {
            Ok(v) => return Ok(v),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

pub(crate) async fn query_once(
    server: Ipv4Addr,
    domain: &str,
    timeout_ms: u64,
) -> Result<(f64, Option<String>), String> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))
        .await
        .map_err(|e| format!("bind 失败: {e}"))?;
    let txid: u16 = rand::random();
    let packet = build_query(txid, domain)?;
    let target = SocketAddr::new(IpAddr::V4(server), 53);
    let started = Instant::now();
    socket
        .send_to(&packet, target)
        .await
        .map_err(|e| format!("发送失败: {e}"))?;

    let budget = Duration::from_millis(timeout_ms);
    let mut buf = [0u8; 1500];
    loop {
        let remaining = match budget.checked_sub(started.elapsed()) {
            Some(d) if !d.is_zero() => d,
            _ => return Err("timeout".into()),
        };
        match tokio::time::timeout(remaining, socket.recv_from(&mut buf)).await {
            Ok(Ok((n, from))) => {
                if from.ip() != IpAddr::V4(server) {
                    continue;
                }
                let rtt = started.elapsed().as_secs_f64() * 1000.0;
                match parse_response(&buf[..n], txid)? {
                    Some(answer) => return Ok((rtt, Some(answer))),
                    None => return Err("no-answer".into()),
                }
            }
            Ok(Err(e)) => return Err(format!("接收失败: {e}")),
            Err(_) => return Err("timeout".into()),
        }
    }
}

fn build_query(txid: u16, domain: &str) -> Result<Vec<u8>, String> {
    let mut packet = Vec::with_capacity(64);
    packet.extend_from_slice(&txid.to_be_bytes());
    packet.extend_from_slice(&0x0100u16.to_be_bytes()); // RD = 1
    packet.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes());

    let trimmed = domain.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err("非法域名".into());
    }
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err("非法域名标签".into());
        }
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&1u16.to_be_bytes()); // A
    packet.extend_from_slice(&1u16.to_be_bytes()); // IN
    Ok(packet)
}

fn parse_response(buf: &[u8], txid: u16) -> Result<Option<String>, String> {
    if buf.len() < 12 {
        return Err("响应过短".into());
    }
    if u16::from_be_bytes([buf[0], buf[1]]) != txid {
        return Err("事务 ID 不匹配".into());
    }
    let flags = u16::from_be_bytes([buf[2], buf[3]]);
    if flags & 0x8000 == 0 {
        return Err("非响应报文".into());
    }
    let rcode = flags & 0x000F;
    if rcode != 0 {
        return Err(format!("DNS 返回码 {rcode}"));
    }
    let qdcount = u16::from_be_bytes([buf[4], buf[5]]) as usize;
    let ancount = u16::from_be_bytes([buf[6], buf[7]]) as usize;
    if ancount == 0 {
        return Ok(None);
    }

    let mut offset = 12usize;
    for _ in 0..qdcount {
        offset = skip_name(buf, offset)?;
        offset = offset.checked_add(4).ok_or("越界")?;
        if offset > buf.len() {
            return Err("越界".into());
        }
    }

    let mut first_a: Option<String> = None;
    for _ in 0..ancount {
        offset = skip_name(buf, offset)?;
        if offset + 10 > buf.len() {
            return Err("答案越界".into());
        }
        let rtype = u16::from_be_bytes([buf[offset], buf[offset + 1]]);
        let rdlen = u16::from_be_bytes([buf[offset + 8], buf[offset + 9]]) as usize;
        offset += 10;
        if offset + rdlen > buf.len() {
            return Err("rdata 越界".into());
        }
        if rtype == 1 && rdlen == 4 && first_a.is_none() {
            first_a = Some(format!(
                "{}.{}.{}.{}",
                buf[offset],
                buf[offset + 1],
                buf[offset + 2],
                buf[offset + 3]
            ));
        }
        offset += rdlen;
    }
    Ok(first_a)
}

fn skip_name(buf: &[u8], mut offset: usize) -> Result<usize, String> {
    loop {
        let len = *buf.get(offset).ok_or("名称越界")? as usize;
        if len == 0 {
            return Ok(offset + 1);
        }
        if len & 0xC0 == 0xC0 {
            return Ok(offset + 2);
        }
        offset += 1 + len;
    }
}

/// 用当前系统 DNS 配置构造候选（标注为「当前配置」，便于对比）
pub fn system_candidates(system_dns: &[String]) -> Vec<DnsCandidate> {
    let mut seen: HashMap<String, ()> = HashMap::new();
    let mut out = Vec::new();
    for ip in system_dns {
        if seen.insert(ip.clone(), ()).is_some() {
            continue;
        }
        if ip.parse::<Ipv4Addr>().is_err() {
            continue;
        }
        out.push(DnsCandidate::new(
            &format!("当前配置 · {ip}"),
            ip,
            "当前配置",
        ));
    }
    out
}
