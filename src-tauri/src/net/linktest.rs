use serde::Serialize;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::task::JoinSet;

pub const EVENT_LINKTEST: &str = "linktest://progress";
pub const DEFAULT_PORT: u16 = 45201;
/// 同网段连接码发现使用的固定 UDP 端口
pub const DISCOVERY_PORT: u16 = 45299;
pub const MAX_DURATION_MS: u64 = 60_000;

const MIN_DURATION_MS: u64 = 1_000;
const MAX_CONNECTIONS: usize = 4;
const MAX_HEADER_BYTES: usize = 128;
const MAX_HOST_BYTES: usize = 253;
const CHUNK_BYTES: usize = 128 * 1024;
/// 上传数据帧头：4 字节大端长度，长度 0 表示上传结束
const FRAME_HEADER_BYTES: usize = 4;
const PING_SAMPLES: usize = 5;
const PROTOCOL: &str = "netvoro-tcp/2";
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(3);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
const RECEIVE_GRACE: Duration = Duration::from_secs(3);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

const DISCOVERY_PREFIX: &str = "NPDISC/1";
pub const DISCOVERY_TIMEOUT: Duration = Duration::from_millis(1600);
const DISCOVERY_PROBE_INTERVAL: Duration = Duration::from_millis(250);
const MAX_DISCOVERY_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LinkDirection {
    Upload,
    Download,
    Bidirectional,
}

impl LinkDirection {
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("upload") => Self::Upload,
            Some("download") => Self::Download,
            _ => Self::Bidirectional,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
            Self::Bidirectional => "bidirectional",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LinkTestProgress {
    pub phase: String,
    pub direction: String,
    pub elapsed_ms: u64,
    pub bytes: u64,
    pub mbps: f64,
    pub message: String,
}

pub type Emit = Arc<dyn Fn(LinkTestProgress) + Send + Sync>;

#[derive(Debug, Clone, Serialize)]
pub struct LinkTestReport {
    pub host: String,
    pub port: u16,
    pub protocol: String,
    pub direction: String,
    pub duration_ms: u64,
    pub upload_mbps: Option<f64>,
    pub download_mbps: Option<f64>,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub rtt_ms: Option<f64>,
    pub jitter_ms: Option<f64>,
    pub cancelled: bool,
}

#[derive(Debug)]
enum Flow<T> {
    Value(T),
    Stopped,
}

#[derive(Debug)]
enum Request {
    Ping(u64),
    Upload(u64),
    Download(u64),
}

struct ActiveGuard(Arc<AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug)]
struct TransferOutcome {
    bytes: u64,
    elapsed_ms: u64,
    mbps: f64,
    stopped: bool,
}

#[derive(Clone, Copy)]
struct ProgressSpec<'a> {
    emit: &'a Emit,
    phase: &'a str,
    direction: &'a str,
    overall_started: Instant,
    message: &'a str,
}

struct ProgressState<'a> {
    spec: ProgressSpec<'a>,
    transfer_started: Instant,
    last_emit: Instant,
}

impl<'a> ProgressState<'a> {
    fn new(spec: ProgressSpec<'a>, transfer_started: Instant) -> Self {
        Self {
            spec,
            transfer_started,
            last_emit: transfer_started,
        }
    }

    fn emit(&self, bytes: u64) {
        let elapsed_ms = elapsed_millis(self.transfer_started);
        (self.spec.emit)(LinkTestProgress {
            phase: self.spec.phase.to_string(),
            direction: self.spec.direction.to_string(),
            elapsed_ms: elapsed_millis(self.spec.overall_started),
            bytes,
            mbps: decimal_mbps(bytes, elapsed_ms.max(1)),
            message: self.spec.message.to_string(),
        });
    }

    fn tick(&mut self, bytes: u64) {
        if self.last_emit.elapsed() >= PROGRESS_INTERVAL {
            self.emit(bytes);
            self.last_emit = Instant::now();
        }
    }
}

fn elapsed_millis(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u64::MAX as u128) as u64
}

fn clamp_duration(duration_ms: u64) -> u64 {
    duration_ms.clamp(MIN_DURATION_MS, MAX_DURATION_MS)
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn decimal_mbps(bytes: u64, elapsed_ms: u64) -> f64 {
    if elapsed_ms == 0 {
        return 0.0;
    }
    round2(bytes as f64 * 8.0 / elapsed_ms as f64 / 1_000.0)
}

fn outcome(bytes: u64, started: Instant, stopped: bool) -> TransferOutcome {
    let elapsed_ms = elapsed_millis(started);
    TransferOutcome {
        bytes,
        elapsed_ms,
        mbps: decimal_mbps(bytes, elapsed_ms.max(1)),
        stopped,
    }
}

fn rtt_stats(samples: &[f64]) -> (Option<f64>, Option<f64>) {
    let mut ordered: Vec<f64> = samples
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .collect();
    if ordered.is_empty() {
        return (None, None);
    }
    ordered.sort_by(f64::total_cmp);
    let middle = ordered.len() / 2;
    let median = if ordered.len() % 2 == 0 {
        (ordered[middle - 1] + ordered[middle]) / 2.0
    } else {
        ordered[middle]
    };
    let jitter = if samples.len() >= 2 {
        let total: f64 = samples
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .sum();
        Some(round2(total / (samples.len() - 1) as f64))
    } else {
        None
    };
    (Some(round2(median)), jitter)
}

fn parse_request(line: &str) -> Result<Request, &'static str> {
    let mut fields = line.split_whitespace();
    if fields.next() != Some("NPLINK/2") {
        return Err("invalid header");
    }
    let command = fields.next().ok_or("invalid header")?;
    let argument = fields.next().ok_or("invalid header")?;
    if fields.next().is_some() {
        return Err("invalid header");
    }
    match command {
        "PING" => argument
            .parse::<u64>()
            .map(Request::Ping)
            .map_err(|_| "invalid nonce"),
        "UPLOAD" => argument
            .parse::<u64>()
            .map(clamp_duration)
            .map(Request::Upload)
            .map_err(|_| "invalid duration"),
        "DOWNLOAD" => argument
            .parse::<u64>()
            .map(clamp_duration)
            .map(Request::Download)
            .map_err(|_| "invalid duration"),
        _ => Err("unknown command"),
    }
}

fn parse_done(line: &str) -> Result<(u64, u64), String> {
    let mut fields = line.split_whitespace();
    if fields.next() != Some("DONE") {
        return Err("服务端响应无效".to_string());
    }
    let bytes = fields
        .next()
        .ok_or_else(|| "DONE 缺少字节数".to_string())?
        .parse::<u64>()
        .map_err(|_| "DONE 字节数无效".to_string())?;
    let elapsed_ms = fields
        .next()
        .ok_or_else(|| "DONE 缺少耗时".to_string())?
        .parse::<u64>()
        .map_err(|_| "DONE 耗时无效".to_string())?;
    if fields.next().is_some() || elapsed_ms == 0 {
        return Err("DONE 响应无效".to_string());
    }
    Ok((bytes, elapsed_ms))
}

fn normalize_host(raw: &str) -> Result<String, String> {
    let host = raw.trim();
    if host.is_empty() {
        return Err("主机地址不能为空".to_string());
    }
    if host.len() > MAX_HOST_BYTES {
        return Err("主机地址过长".to_string());
    }
    if host
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err("主机地址包含空白或控制字符".to_string());
    }
    let host = if host.starts_with('[') && host.ends_with(']') && host.len() > 2 {
        &host[1..host.len() - 1]
    } else {
        host
    };
    if host.is_empty() || host.contains(['[', ']']) {
        return Err("主机地址无效".to_string());
    }
    Ok(host.to_string())
}

async fn controlled_io<F, T>(
    operation: F,
    stop: &AtomicBool,
    timeout: Duration,
    operation_name: &str,
    on_poll: &mut (dyn FnMut() + Send),
) -> Result<Flow<T>, String>
where
    F: Future<Output = std::io::Result<T>>,
{
    let started = Instant::now();
    tokio::pin!(operation);
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(Flow::Stopped);
        }
        let elapsed = started.elapsed();
        if elapsed >= timeout {
            return Err(format!("{operation_name}超时"));
        }
        let pause = POLL_INTERVAL.min(timeout - elapsed);
        tokio::select! {
            result = &mut operation => {
                return result
                    .map(Flow::Value)
                    .map_err(|error| format!("{operation_name}失败: {error}"));
            }
            _ = tokio::time::sleep(pause) => on_poll(),
        }
    }
}

async fn control_io<F, T>(
    operation: F,
    stop: &AtomicBool,
    timeout: Duration,
    operation_name: &str,
) -> Result<Flow<T>, String>
where
    F: Future<Output = std::io::Result<T>>,
{
    controlled_io(operation, stop, timeout, operation_name, &mut || {}).await
}

async fn write_control(
    stream: &mut TcpStream,
    text: &str,
    stop: &AtomicBool,
) -> Result<Flow<()>, String> {
    control_io(
        stream.write_all(text.as_bytes()),
        stop,
        CONTROL_TIMEOUT,
        "写入控制报文",
    )
    .await
}

async fn read_line(
    stream: &mut TcpStream,
    stop: &AtomicBool,
    timeout: Duration,
) -> Result<Flow<Option<String>>, String> {
    let started = Instant::now();
    let mut bytes = Vec::with_capacity(64);
    loop {
        if bytes.len() >= MAX_HEADER_BYTES {
            return Err("控制报文过长".to_string());
        }
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err("读取控制报文超时".to_string());
        }
        let mut byte = [0_u8; 1];
        match control_io(
            stream.read(&mut byte),
            stop,
            remaining.min(IO_TIMEOUT),
            "读取控制报文",
        )
        .await?
        {
            Flow::Stopped => return Ok(Flow::Stopped),
            Flow::Value(0) if bytes.is_empty() => return Ok(Flow::Value(None)),
            Flow::Value(0) => return Err("控制报文不完整".to_string()),
            Flow::Value(_) if byte[0] == b'\n' => {
                if !bytes.is_ascii() {
                    return Err("控制报文必须为 ASCII".to_string());
                }
                return String::from_utf8(bytes)
                    .map(Some)
                    .map(Flow::Value)
                    .map_err(|_| "控制报文编码无效".to_string());
            }
            Flow::Value(_) => bytes.push(byte[0]),
        }
    }
}

async fn resolve_target(
    host: &str,
    port: u16,
    cancel: &AtomicBool,
) -> Result<Flow<SocketAddr>, String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(Flow::Value(SocketAddr::new(ip, port)));
    }
    match control_io(
        tokio::net::lookup_host((host, port)),
        cancel,
        CONNECT_TIMEOUT,
        "解析主机",
    )
    .await?
    {
        Flow::Stopped => Ok(Flow::Stopped),
        Flow::Value(mut addresses) => addresses
            .next()
            .map(Flow::Value)
            .ok_or_else(|| "主机没有可用地址".to_string()),
    }
}

async fn connect(address: SocketAddr, cancel: &AtomicBool) -> Result<Flow<TcpStream>, String> {
    match control_io(
        TcpStream::connect(address),
        cancel,
        CONNECT_TIMEOUT,
        "连接服务端",
    )
    .await?
    {
        Flow::Stopped => Ok(Flow::Stopped),
        Flow::Value(stream) => {
            let _ = stream.set_nodelay(true);
            Ok(Flow::Value(stream))
        }
    }
}

fn response_error(line: &str) -> String {
    match line.strip_prefix("ERR ") {
        Some(reason) => format!("服务端拒绝请求: {reason}"),
        None => "服务端响应无效".to_string(),
    }
}

async fn open_request(
    address: SocketAddr,
    request: &str,
    cancel: &AtomicBool,
) -> Result<Flow<TcpStream>, String> {
    let mut stream = match connect(address, cancel).await? {
        Flow::Stopped => return Ok(Flow::Stopped),
        Flow::Value(stream) => stream,
    };
    match write_control(&mut stream, request, cancel).await? {
        Flow::Stopped => return Ok(Flow::Stopped),
        Flow::Value(()) => {}
    }
    match read_line(&mut stream, cancel, CONTROL_TIMEOUT).await? {
        Flow::Stopped => Ok(Flow::Stopped),
        Flow::Value(None) => Err("服务端提前关闭连接".to_string()),
        Flow::Value(Some(line)) if line == "OK" => Ok(Flow::Value(stream)),
        Flow::Value(Some(line)) => Err(response_error(&line)),
    }
}

async fn ping_sample(
    address: SocketAddr,
    nonce: u64,
    cancel: &AtomicBool,
) -> Result<Flow<f64>, String> {
    let mut stream = match connect(address, cancel).await? {
        Flow::Stopped => return Ok(Flow::Stopped),
        Flow::Value(stream) => stream,
    };
    let started = Instant::now();
    let request = format!("NPLINK/2 PING {nonce}\n");
    match write_control(&mut stream, &request, cancel).await? {
        Flow::Stopped => return Ok(Flow::Stopped),
        Flow::Value(()) => {}
    }
    match read_line(&mut stream, cancel, CONTROL_TIMEOUT).await? {
        Flow::Stopped => Ok(Flow::Stopped),
        Flow::Value(None) => Err("服务端提前关闭连接".to_string()),
        Flow::Value(Some(line)) if line == format!("PONG {nonce}") => {
            Ok(Flow::Value(started.elapsed().as_secs_f64() * 1_000.0))
        }
        Flow::Value(Some(line)) => Err(response_error(&line)),
    }
}

async fn send_payload(
    stream: &mut TcpStream,
    duration_ms: u64,
    stop: &AtomicBool,
    progress: Option<ProgressSpec<'_>>,
) -> Result<TransferOutcome, String> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(duration_ms);
    let mut progress = progress.map(|spec| ProgressState::new(spec, started));
    if let Some(state) = &progress {
        state.emit(0);
    }

    let buffer = vec![0x4e_u8; CHUNK_BYTES];
    let mut offset = 0_usize;
    let mut sent = 0_u64;
    let mut stopped = false;
    loop {
        if stop.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if offset == buffer.len() {
            offset = 0;
        }
        if let Some(state) = progress.as_mut() {
            state.tick(sent);
        }
        let remaining = deadline.saturating_duration_since(now);
        let mut on_poll = || {
            if let Some(state) = progress.as_mut() {
                state.tick(sent);
            }
        };
        let result = controlled_io(
            stream.write(&buffer[offset..]),
            stop,
            remaining.min(IO_TIMEOUT),
            "发送数据",
            &mut on_poll,
        )
        .await;
        match result {
            Err(_) if Instant::now() >= deadline => break,
            Err(error) => return Err(error),
            Ok(Flow::Stopped) => {
                stopped = true;
                break;
            }
            Ok(Flow::Value(0)) => return Err("连接已停止接收数据".to_string()),
            Ok(Flow::Value(written)) => {
                sent = sent.saturating_add(written as u64);
                offset += written;
            }
        }
    }

    if !stopped {
        match control_io(stream.shutdown(), stop, IO_TIMEOUT, "关闭写侧").await? {
            Flow::Stopped => stopped = true,
            Flow::Value(()) => {}
        }
    }
    if let Some(state) = &progress {
        state.emit(sent);
    }
    Ok(outcome(sent, started, stopped))
}

/// 上传数据按长度帧发送，末尾补一个 0 长度帧表示结束，不依赖 TCP 半关闭
async fn send_frames(
    stream: &mut TcpStream,
    duration_ms: u64,
    stop: &AtomicBool,
    progress: Option<ProgressSpec<'_>>,
) -> Result<TransferOutcome, String> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(duration_ms);
    let mut progress = progress.map(|spec| ProgressState::new(spec, started));
    if let Some(state) = &progress {
        state.emit(0);
    }

    let mut frame = vec![0x5a_u8; FRAME_HEADER_BYTES + CHUNK_BYTES];
    frame[..FRAME_HEADER_BYTES].copy_from_slice(&(CHUNK_BYTES as u32).to_be_bytes());

    let mut sent = 0_u64;
    let mut stopped = false;
    while !stopped {
        if stop.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if let Some(state) = progress.as_mut() {
            state.tick(sent);
        }
        // 单帧写入必须完整完成，不能按时长预算中途取消，
        // 否则残帧会让服务端帧序号错位，无法收到结束帧
        let mut on_poll = || {
            if let Some(state) = progress.as_mut() {
                state.tick(sent);
            }
        };
        match controlled_io(
            stream.write_all(&frame),
            stop,
            IO_TIMEOUT,
            "发送数据",
            &mut on_poll,
        )
        .await
        {
            Err(error) => return Err(error),
            Ok(Flow::Stopped) => {
                stopped = true;
                break;
            }
            Ok(Flow::Value(())) => sent = sent.saturating_add(CHUNK_BYTES as u64),
        }
    }

    if !stopped {
        match control_io(
            stream.write_all(&0_u32.to_be_bytes()),
            stop,
            CONTROL_TIMEOUT,
            "写入结束帧",
        )
        .await?
        {
            Flow::Stopped => stopped = true,
            Flow::Value(()) => {}
        }
    }
    if let Some(state) = &progress {
        state.emit(sent);
    }
    Ok(outcome(sent, started, stopped))
}

/// 服务端按长度帧接收上传数据，读到 0 长度帧即结束
async fn receive_frames(
    stream: &mut TcpStream,
    duration_ms: u64,
    stop: &AtomicBool,
) -> Result<TransferOutcome, String> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(duration_ms) + RECEIVE_GRACE;
    let mut header = [0_u8; FRAME_HEADER_BYTES];
    let mut buffer = vec![0_u8; CHUNK_BYTES];
    let mut received = 0_u64;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(outcome(received, started, true));
        }
        let now = Instant::now();
        if now >= deadline {
            return Err("接收数据超过时限".to_string());
        }
        let remaining = deadline.saturating_duration_since(now).min(IO_TIMEOUT);
        match controlled_io(
            stream.read_exact(&mut header),
            stop,
            remaining,
            "接收帧头",
            &mut || {},
        )
        .await
        {
            Err(_) if stop.load(Ordering::Relaxed) => return Ok(outcome(received, started, true)),
            Err(error) => return Err(error),
            Ok(Flow::Stopped) => return Ok(outcome(received, started, true)),
            Ok(Flow::Value(_)) => {}
        }
        let length = u32::from_be_bytes(header) as usize;
        if length == 0 {
            break;
        }
        if length > CHUNK_BYTES {
            return Err("帧长度超出限制".to_string());
        }
        match controlled_io(
            stream.read_exact(&mut buffer[..length]),
            stop,
            IO_TIMEOUT,
            "接收数据",
            &mut || {},
        )
        .await
        {
            Err(_) if stop.load(Ordering::Relaxed) => return Ok(outcome(received, started, true)),
            Err(error) => return Err(error),
            Ok(Flow::Stopped) => return Ok(outcome(received, started, true)),
            Ok(Flow::Value(_)) => {}
        }
        received = received.saturating_add(length as u64);
    }
    Ok(outcome(received, started, false))
}

async fn receive_payload(
    stream: &mut TcpStream,
    duration_ms: u64,
    stop: &AtomicBool,
    progress: Option<ProgressSpec<'_>>,
) -> Result<TransferOutcome, String> {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(duration_ms) + RECEIVE_GRACE;
    let mut progress = progress.map(|spec| ProgressState::new(spec, started));
    if let Some(state) = &progress {
        state.emit(0);
    }

    let mut buffer = vec![0_u8; CHUNK_BYTES];
    let mut received = 0_u64;
    loop {
        if stop.load(Ordering::Relaxed) {
            let result = outcome(received, started, true);
            if let Some(state) = &progress {
                state.emit(received);
            }
            return Ok(result);
        }
        let now = Instant::now();
        if now >= deadline {
            return Err("接收数据超过时限".to_string());
        }
        if let Some(state) = progress.as_mut() {
            state.tick(received);
        }
        let remaining = deadline.saturating_duration_since(now);
        let mut on_poll = || {
            if let Some(state) = progress.as_mut() {
                state.tick(received);
            }
        };
        match controlled_io(
            stream.read(&mut buffer),
            stop,
            remaining.min(IO_TIMEOUT),
            "接收数据",
            &mut on_poll,
        )
        .await?
        {
            Flow::Stopped => {
                let result = outcome(received, started, true);
                if let Some(state) = &progress {
                    state.emit(received);
                }
                return Ok(result);
            }
            Flow::Value(0) => break,
            Flow::Value(read) => received = received.saturating_add(read as u64),
        }
    }
    if let Some(state) = &progress {
        state.emit(received);
    }
    Ok(outcome(received, started, false))
}

async fn run_upload(
    address: SocketAddr,
    duration_ms: u64,
    cancel: &AtomicBool,
    progress: ProgressSpec<'_>,
) -> Result<TransferOutcome, String> {
    let request = format!("NPLINK/2 UPLOAD {duration_ms}\n");
    let mut stream = match open_request(address, &request, cancel).await? {
        Flow::Stopped => return Ok(outcome(0, Instant::now(), true)),
        Flow::Value(stream) => stream,
    };
    let local = send_frames(&mut stream, duration_ms, cancel, Some(progress)).await?;
    if local.stopped {
        return Ok(local);
    }
    match read_line(&mut stream, cancel, RESPONSE_TIMEOUT).await? {
        Flow::Stopped => Ok(TransferOutcome {
            stopped: true,
            ..local
        }),
        Flow::Value(None) => Err("服务端未返回 DONE".to_string()),
        Flow::Value(Some(line)) => {
            let (bytes, elapsed_ms) = parse_done(&line)?;
            let mbps = decimal_mbps(bytes, elapsed_ms);
            (progress.emit)(LinkTestProgress {
                phase: "upload".to_string(),
                direction: LinkDirection::Upload.as_str().to_string(),
                elapsed_ms: elapsed_millis(progress.overall_started),
                bytes,
                mbps,
                message: progress.message.to_string(),
            });
            Ok(TransferOutcome {
                bytes,
                elapsed_ms,
                mbps,
                stopped: false,
            })
        }
    }
}

async fn run_download(
    address: SocketAddr,
    duration_ms: u64,
    cancel: &AtomicBool,
    progress: ProgressSpec<'_>,
) -> Result<TransferOutcome, String> {
    let request = format!("NPLINK/2 DOWNLOAD {duration_ms}\n");
    let mut stream = match open_request(address, &request, cancel).await? {
        Flow::Stopped => return Ok(outcome(0, Instant::now(), true)),
        Flow::Value(stream) => stream,
    };
    receive_payload(&mut stream, duration_ms, cancel, Some(progress)).await
}

fn finish_report(
    mut report: LinkTestReport,
    started: Instant,
    cancelled: bool,
    emit: &Emit,
) -> LinkTestReport {
    report.duration_ms = elapsed_millis(started);
    report.cancelled = cancelled;
    emit(LinkTestProgress {
        phase: "done".to_string(),
        direction: report.direction.clone(),
        elapsed_ms: report.duration_ms,
        bytes: report.upload_bytes.saturating_add(report.download_bytes),
        mbps: 0.0,
        message: if cancelled {
            "已取消"
        } else {
            "测试完成"
        }
        .to_string(),
    });
    report
}

pub async fn run_client(
    host: String,
    port: u16,
    duration_ms: u64,
    direction: LinkDirection,
    cancel: Arc<AtomicBool>,
    emit: Emit,
) -> Result<LinkTestReport, String> {
    let host = normalize_host(&host)?;
    if port == 0 {
        return Err("端口不能为 0".to_string());
    }
    let duration_ms = clamp_duration(duration_ms);
    let started = Instant::now();
    let mut report = LinkTestReport {
        host,
        port,
        protocol: PROTOCOL.to_string(),
        direction: direction.as_str().to_string(),
        duration_ms: 0,
        upload_mbps: None,
        download_mbps: None,
        upload_bytes: 0,
        download_bytes: 0,
        rtt_ms: None,
        jitter_ms: None,
        cancelled: false,
    };

    if cancel.load(Ordering::Relaxed) {
        return Ok(finish_report(report, started, true, &emit));
    }
    let address = match resolve_target(&report.host, port, &cancel).await? {
        Flow::Stopped => return Ok(finish_report(report, started, true, &emit)),
        Flow::Value(address) => address,
    };

    let mut samples = Vec::with_capacity(PING_SAMPLES);
    for index in 0..PING_SAMPLES {
        if cancel.load(Ordering::Relaxed) {
            return Ok(finish_report(report, started, true, &emit));
        }
        let sample = match ping_sample(address, index as u64 + 1, &cancel).await {
            Ok(Flow::Stopped) => return Ok(finish_report(report, started, true, &emit)),
            Ok(Flow::Value(sample)) => sample,
            Err(_) if cancel.load(Ordering::Relaxed) => {
                return Ok(finish_report(report, started, true, &emit));
            }
            Err(error) => return Err(error),
        };
        samples.push(sample);
        emit(LinkTestProgress {
            phase: "ping".to_string(),
            direction: direction.as_str().to_string(),
            elapsed_ms: elapsed_millis(started),
            bytes: 0,
            mbps: 0.0,
            message: format!("RTT {:.2} ms ({}/{PING_SAMPLES})", sample, samples.len()),
        });
    }
    let (rtt_ms, jitter_ms) = rtt_stats(&samples);
    report.rtt_ms = rtt_ms;
    report.jitter_ms = jitter_ms;

    if matches!(
        direction,
        LinkDirection::Upload | LinkDirection::Bidirectional
    ) {
        let progress = ProgressSpec {
            emit: &emit,
            phase: "upload",
            direction: LinkDirection::Upload.as_str(),
            overall_started: started,
            message: "TCP 上传测试",
        };
        let result = match run_upload(address, duration_ms, &cancel, progress).await {
            Ok(result) => result,
            Err(_) if cancel.load(Ordering::Relaxed) => {
                return Ok(finish_report(report, started, true, &emit));
            }
            Err(error) => return Err(error),
        };
        report.upload_bytes = result.bytes;
        report.upload_mbps = Some(result.mbps);
        if result.stopped {
            return Ok(finish_report(report, started, true, &emit));
        }
    }

    if matches!(
        direction,
        LinkDirection::Download | LinkDirection::Bidirectional
    ) {
        let progress = ProgressSpec {
            emit: &emit,
            phase: "download",
            direction: LinkDirection::Download.as_str(),
            overall_started: started,
            message: "TCP 下载测试",
        };
        let result = match run_download(address, duration_ms, &cancel, progress).await {
            Ok(result) => result,
            Err(_) if cancel.load(Ordering::Relaxed) => {
                return Ok(finish_report(report, started, true, &emit));
            }
            Err(error) => return Err(error),
        };
        report.download_bytes = result.bytes;
        report.download_mbps = Some(result.mbps);
        if result.stopped {
            return Ok(finish_report(report, started, true, &emit));
        }
    }

    let cancelled = cancel.load(Ordering::Relaxed);
    Ok(finish_report(report, started, cancelled, &emit))
}

async fn handle_connection(mut stream: TcpStream, stop: Arc<AtomicBool>) -> Result<(), String> {
    let line = match read_line(&mut stream, &stop, CONTROL_TIMEOUT).await {
        Ok(Flow::Stopped) | Ok(Flow::Value(None)) => return Ok(()),
        Ok(Flow::Value(Some(line))) => line,
        Err(_) => {
            let _ = write_control(&mut stream, "ERR invalid header\n", &stop).await;
            return Ok(());
        }
    };
    let request = match parse_request(&line) {
        Ok(request) => request,
        Err(reason) => {
            let response = format!("ERR {reason}\n");
            let _ = write_control(&mut stream, &response, &stop).await;
            return Ok(());
        }
    };

    match request {
        Request::Ping(nonce) => {
            let response = format!("PONG {nonce}\n");
            let _ = write_control(&mut stream, &response, &stop).await?;
        }
        Request::Upload(duration_ms) => {
            match write_control(&mut stream, "OK\n", &stop).await? {
                Flow::Stopped => return Ok(()),
                Flow::Value(()) => {}
            }
            let received = receive_frames(&mut stream, duration_ms, &stop).await?;
            if received.stopped {
                return Ok(());
            }
            let response = format!("DONE {} {}\n", received.bytes, received.elapsed_ms.max(1));
            match write_control(&mut stream, &response, &stop).await? {
                Flow::Stopped | Flow::Value(()) => {}
            }
        }
        Request::Download(duration_ms) => {
            match write_control(&mut stream, "OK\n", &stop).await? {
                Flow::Stopped => return Ok(()),
                Flow::Value(()) => {}
            }
            let _ = send_payload(&mut stream, duration_ms, &stop, None).await?;
        }
    }
    Ok(())
}

// ===================== 同网段连接码发现 =====================

/// 发现请求：`NPDISC/1 <key> <nonce>`，key 为连接码或端口。
pub fn discovery_request(key: u32, nonce: u32) -> String {
    format!("{DISCOVERY_PREFIX} {key} {nonce}\n")
}

pub fn parse_discovery_request(line: &str) -> Option<(u32, u32)> {
    let mut fields = line.split_whitespace();
    if fields.next() != Some(DISCOVERY_PREFIX) {
        return None;
    }
    let key = fields.next()?.parse().ok()?;
    let nonce = fields.next()?.parse().ok()?;
    if fields.next().is_some() {
        return None;
    }
    Some((key, nonce))
}

/// 发现响应：`NPDISC/1 OK <nonce> <port>`。
pub fn discovery_response(nonce: u32, port: u16) -> String {
    format!("{DISCOVERY_PREFIX} OK {nonce} {port}\n")
}

pub fn parse_discovery_response(line: &str) -> Option<(u32, u16)> {
    let mut fields = line.split_whitespace();
    if fields.next() != Some(DISCOVERY_PREFIX) {
        return None;
    }
    if fields.next()? != "OK" {
        return None;
    }
    let nonce = fields.next()?.parse().ok()?;
    let port = fields.next()?.parse().ok()?;
    if fields.next().is_some() {
        return None;
    }
    Some((nonce, port))
}

/// 连接码与端口都接受，方便用户直接输入界面显示的端口。
pub fn discovery_key_matches(key: u32, code: u32, port: u16) -> bool {
    key == code || key == port as u32
}

/// 服务端发现监听：收到匹配 key 的请求后单播返回自己的 TCP 端口。
pub async fn serve_discovery(
    socket: UdpSocket,
    stop: Arc<AtomicBool>,
    code: u32,
    port: u16,
) -> Result<(), String> {
    let mut buf = [0u8; MAX_DISCOVERY_BYTES];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        match tokio::time::timeout(Duration::from_millis(200), socket.recv_from(&mut buf)).await {
            Ok(Ok((n, peer))) => {
                let text = String::from_utf8_lossy(&buf[..n]);
                if let Some((key, nonce)) = parse_discovery_request(&text) {
                    if discovery_key_matches(key, code, port) {
                        let reply = discovery_response(nonce, port);
                        let _ = socket.send_to(reply.as_bytes(), peer).await;
                    }
                }
            }
            Ok(Err(_)) | Err(_) => continue,
        }
    }
}

/// 客户端发现：向广播地址发送请求，返回服务端地址（源 IP + 响应中的 TCP 端口）与耗时。
pub async fn discover(
    key: u32,
    targets: &[Ipv4Addr],
    discovery_port: u16,
    timeout: Duration,
) -> Result<(SocketAddr, u64), String> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .await
        .map_err(|e| format!("无法创建发现套接字: {e}"))?;
    socket
        .set_broadcast(true)
        .map_err(|e| format!("无法开启 UDP 广播: {e}"))?;
    let nonce: u32 = rand::random();
    let request = discovery_request(key, nonce);
    let started = Instant::now();
    let deadline = started + timeout;
    let mut next_probe = started;
    let mut buf = [0u8; MAX_DISCOVERY_BYTES];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if now >= next_probe {
            for target in targets {
                let addr = SocketAddr::from((*target, discovery_port));
                let _ = socket.send_to(request.as_bytes(), addr).await;
            }
            next_probe = now + DISCOVERY_PROBE_INTERVAL;
        }
        let wait = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(100));
        match tokio::time::timeout(wait, socket.recv_from(&mut buf)).await {
            Ok(Ok((n, peer))) => {
                let text = String::from_utf8_lossy(&buf[..n]);
                if let Some((reply_nonce, port)) = parse_discovery_response(&text) {
                    if reply_nonce == nonce {
                        return Ok((
                            SocketAddr::new(peer.ip(), port),
                            started.elapsed().as_millis() as u64,
                        ));
                    }
                }
            }
            Ok(Err(_)) | Err(_) => continue,
        }
    }
    Err(format!(
        "未找到连接码 {key} 对应的服务端：请确认对端已启动服务端、两台设备在同一局域网，或改用高级模式填写 IP 与端口"
    ))
}

pub async fn serve(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
) -> Result<(), String> {
    let mut tasks = JoinSet::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        tokio::select! {
            accepted = listener.accept() => {
                let (mut stream, _) = accepted.map_err(|error| format!("接受连接失败: {error}"))?;
                let previous = active.fetch_add(1, Ordering::AcqRel);
                if previous >= MAX_CONNECTIONS {
                    active.fetch_sub(1, Ordering::AcqRel);
                    let _ = control_io(
                        stream.write_all(b"ERR busy\n"),
                        &stop,
                        CONTROL_TIMEOUT,
                        "写入 busy 响应",
                    ).await;
                    continue;
                }
                let guard = ActiveGuard(Arc::clone(&active));
                let connection_stop = Arc::clone(&stop);
                tasks.spawn(async move {
                    let _guard = guard;
                    let _ = handle_connection(stream, connection_stop).await;
                });
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            _ = tokio::time::sleep(POLL_INTERVAL) => {}
        }
    }

    let drain_deadline = Instant::now() + Duration::from_millis(750);
    while !tasks.is_empty() {
        let remaining = drain_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            tasks.abort_all();
            break;
        }
        if tokio::time::timeout(remaining, tasks.join_next())
            .await
            .is_err()
        {
            tasks.abort_all();
            break;
        }
    }
    while !tasks.is_empty() {
        let _ = tasks.join_next().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn direction_parsing_and_names() {
        assert_eq!(LinkDirection::parse(Some("upload")), LinkDirection::Upload);
        assert_eq!(
            LinkDirection::parse(Some(" DOWNLOAD ")),
            LinkDirection::Download
        );
        assert_eq!(
            LinkDirection::parse(Some("bidirectional")),
            LinkDirection::Bidirectional
        );
        assert_eq!(LinkDirection::parse(None), LinkDirection::Bidirectional);
        assert_eq!(
            LinkDirection::parse(Some("unknown")),
            LinkDirection::Bidirectional
        );
        assert_eq!(LinkDirection::Upload.as_str(), "upload");
        assert_eq!(LinkDirection::Download.as_str(), "download");
        assert_eq!(LinkDirection::Bidirectional.as_str(), "bidirectional");
    }

    #[test]
    fn request_parsing_rejects_invalid_headers() {
        assert!(matches!(
            parse_request("NPLINK/2 PING 42"),
            Ok(Request::Ping(42))
        ));
        assert!(matches!(
            parse_request("NPLINK/2 UPLOAD 1500"),
            Ok(Request::Upload(1500))
        ));
        assert!(matches!(
            parse_request("NPLINK/2 DOWNLOAD 2000"),
            Ok(Request::Download(2000))
        ));
        for invalid in [
            "",
            "NPLINK/1 PING 1",
            "NPLINK/2 PING nope",
            "NPLINK/2 PING 1 extra",
            "NPLINK/2 UPLOAD nope",
            "NPLINK/2 DOWNLOAD",
            "NPLINK/2 OTHER 1000",
        ] {
            assert!(parse_request(invalid).is_err(), "accepted {invalid:?}");
        }
    }

    #[test]
    fn duration_is_clamped() {
        assert_eq!(clamp_duration(0), MIN_DURATION_MS);
        assert_eq!(clamp_duration(300), MIN_DURATION_MS);
        assert_eq!(clamp_duration(1_500), 1_500);
        assert_eq!(clamp_duration(u64::MAX), MAX_DURATION_MS);
        assert!(matches!(
            parse_request("NPLINK/2 UPLOAD 0"),
            Ok(Request::Upload(MIN_DURATION_MS))
        ));
        assert!(matches!(
            parse_request("NPLINK/2 DOWNLOAD 999999"),
            Ok(Request::Download(MAX_DURATION_MS))
        ));
    }

    #[test]
    fn throughput_and_latency_statistics() {
        assert_eq!(decimal_mbps(1_000_000, 1_000), 8.0);
        assert_eq!(decimal_mbps(125_000_000, 1_000), 1_000.0);
        assert_eq!(decimal_mbps(1, 0), 0.0);
        let (median, jitter) = rtt_stats(&[10.0, 20.0, 15.0, 25.0, 5.0]);
        assert_eq!(median, Some(15.0));
        assert_eq!(jitter, Some(11.25));
        let (median, jitter) = rtt_stats(&[1.0, 2.0, 3.0, 4.0]);
        assert_eq!(median, Some(2.5));
        assert_eq!(jitter, Some(1.0));
        assert_eq!(parse_done("DONE 12345 1000").unwrap(), (12345, 1000));
        assert!(parse_done("DONE 12345 0").is_err());
    }

    #[test]
    fn host_input_is_normalized_and_bounded() {
        assert_eq!(normalize_host(" 127.0.0.1 ").unwrap(), "127.0.0.1");
        assert_eq!(normalize_host("[::1]").unwrap(), "::1");
        assert!(normalize_host("  ").is_err());
        assert!(normalize_host(&"a".repeat(MAX_HOST_BYTES + 1)).is_err());
        assert!(normalize_host("bad host").is_err());
    }

    #[tokio::test]
    async fn loopback_upload_download_and_server_stop() {
        tokio::time::timeout(Duration::from_secs(8), async {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let stop = Arc::new(AtomicBool::new(false));
            let active = Arc::new(AtomicUsize::new(0));
            let server = tokio::spawn(serve(listener, Arc::clone(&stop), Arc::clone(&active)));
            let emit: Emit = Arc::new(|_| {});

            let upload = run_client(
                " 127.0.0.1 ".to_string(),
                port,
                1_000,
                LinkDirection::Upload,
                Arc::new(AtomicBool::new(false)),
                Arc::clone(&emit),
            )
            .await
            .unwrap();
            assert!(!upload.cancelled);
            assert_eq!(upload.protocol, PROTOCOL);
            assert!(upload.upload_bytes > 0);
            assert!(upload.upload_mbps.unwrap_or(0.0) > 0.0);
            assert!(upload.rtt_ms.is_some());
            assert!(upload.jitter_ms.is_some());

            let download = run_client(
                "127.0.0.1".to_string(),
                port,
                1_000,
                LinkDirection::Download,
                Arc::new(AtomicBool::new(false)),
                emit,
            )
            .await
            .unwrap();
            assert!(!download.cancelled);
            assert!(download.download_bytes > 0);
            assert!(download.download_mbps.unwrap_or(0.0) > 0.0);
            assert!(download.rtt_ms.is_some());
            assert!(download.jitter_ms.is_some());

            stop.store(true, Ordering::Relaxed);
            tokio::time::timeout(Duration::from_secs(2), server)
                .await
                .expect("server did not stop")
                .unwrap()
                .unwrap();
            assert_eq!(active.load(Ordering::Acquire), 0);
        })
        .await
        .expect("loopback test exceeded 8 seconds");
    }

    #[test]
    fn discovery_request_roundtrip() {
        let text = discovery_request(384729, 42);
        assert_eq!(text, "NPDISC/1 384729 42\n");
        assert_eq!(parse_discovery_request(&text), Some((384729, 42)));
        assert_eq!(parse_discovery_request("NPDISC/1 384729"), None);
        assert_eq!(parse_discovery_request("NPDISC/2 1 2"), None);
        assert_eq!(parse_discovery_request("NPDISC/1 1 2 3"), None);
    }

    #[test]
    fn discovery_response_roundtrip() {
        let text = discovery_response(42, 45237);
        assert_eq!(text, "NPDISC/1 OK 42 45237\n");
        assert_eq!(parse_discovery_response(&text), Some((42, 45237)));
        assert_eq!(parse_discovery_response("NPDISC/1 OK 42"), None);
        assert_eq!(parse_discovery_response("NPDISC/1 NO 42 45237"), None);
    }

    #[test]
    fn discovery_key_accepts_code_or_port() {
        assert!(discovery_key_matches(384729, 384729, 45237));
        assert!(discovery_key_matches(45237, 384729, 45237));
        assert!(!discovery_key_matches(1, 384729, 45237));
    }

    #[tokio::test]
    async fn discovery_roundtrip_over_loopback() {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let discovery_port = socket.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let server = tokio::spawn(serve_discovery(
            socket,
            Arc::clone(&stop),
            384729,
            45237,
        ));

        let (by_code, _) = discover(
            384729,
            &[Ipv4Addr::LOCALHOST],
            discovery_port,
            Duration::from_millis(900),
        )
        .await
        .unwrap();
        assert_eq!(by_code.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(by_code.port(), 45237);

        let (by_port, _) = discover(
            45237,
            &[Ipv4Addr::LOCALHOST],
            discovery_port,
            Duration::from_millis(900),
        )
        .await
        .unwrap();
        assert_eq!(by_port.port(), 45237);

        stop.store(true, Ordering::Relaxed);
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .expect("discovery server did not stop")
            .unwrap()
            .unwrap();
    }
}
