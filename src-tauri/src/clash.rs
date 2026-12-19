//! 可选插件：Mihomo / Clash 客户端归因。
//!
//! 通过 Clash 控制 API（Windows 命名管道或本地 HTTP）轮询 `/connections`：
//! - `metadata.sourceIP` 告诉我们这条代理连接来自本机（127.0.0.1 / 本机网卡）还是某个局域网 IP；
//! - 每条连接的 `upload` / `download` 是累计字节，按连接 id 差分后得到即时增量；
//! - `metadata.destinationIP` / `host` / `remoteDestination` 用于「按进程 → 远程 IP」下钻。
//!
//! 插件未安装时引擎不会使用这里的任何数据，mihomo 仍按普通进程统计。

use crate::geo;
use crate::util::{now_ms, Pair};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::Duration;

/// 设置页「插件」中使用的标识
pub const PLUGIN_ID: &str = "mihomo-source";

const DEFAULT_PIPE: &str = r"\\.\pipe\verge-mihomo";
const DEFAULT_HTTP: &str = "127.0.0.1:9097";

#[derive(Clone, Debug, Default, Serialize)]
pub struct ClashStatus {
    pub connected: bool,
    pub endpoint: String,
    pub active_connections: usize,
    pub listen_ports: Vec<u16>,
}

/// 从 Clash 控制 API 差分出来的一行增量（已按 source + target + lan 聚合）。
#[derive(Clone, Debug)]
pub struct ClashRow {
    pub source: String,
    pub target: String,
    pub rx: u64,
    pub tx: u64,
    pub lan: bool,
}

#[derive(Clone, Debug, Default)]
struct Endpoint {
    pipe: Option<String>,
    addr: Option<String>,
    secret: String,
}

impl Endpoint {
    fn fetch(&self, path: &str) -> Result<(Vec<u8>, String), String> {
        let mut last_err = String::new();
        if let Some(pipe) = &self.pipe {
            match http_get_pipe(pipe, path, &self.secret) {
                Ok(body) => return Ok((body, pipe.clone())),
                Err(e) => last_err = format!("pipe {pipe}: {e}"),
            }
        }
        if let Some(addr) = &self.addr {
            match http_get_tcp(addr, path, &self.secret) {
                Ok(body) => return Ok((body, format!("http://{addr}"))),
                Err(e) => last_err = format!("http {addr}: {e}"),
            }
        }
        Err(if last_err.is_empty() {
            "未找到 Clash 控制 API".to_string()
        } else {
            last_err
        })
    }
}

struct Poller {
    last: HashMap<String, (u64, u64)>,
    pending: HashMap<(String, String, bool), Pair>,
    connected: bool,
    endpoint: String,
    active: usize,
    /// remoteDestination（代理节点 / DIRECT 目标 IP）→ 当前活跃连接的 sourceIP 集合
    remote_sources: HashMap<String, HashSet<String>>,
}

static POLLER: LazyLock<Mutex<Poller>> = LazyLock::new(|| {
    Mutex::new(Poller {
        last: HashMap::new(),
        pending: HashMap::new(),
        connected: false,
        endpoint: String::new(),
        active: 0,
        remote_sources: HashMap::new(),
    })
});

/// Clash 的混合 / SOCKS / HTTP / DNS 监听端口，用于识别「局域网客户端 → Clash 监听口」的入站连接
static PORTS: LazyLock<RwLock<HashSet<u16>>> = LazyLock::new(|| {
    let mut s = HashSet::new();
    for p in 7890u16..=7899 {
        s.insert(p);
    }
    s.insert(53);
    RwLock::new(s)
});

static STARTED: AtomicBool = AtomicBool::new(false);

pub fn start_poller() {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("netpulse-clash".to_string())
        .spawn(poll_loop);
}

fn poll_loop() {
    let mut endpoint: Option<Endpoint> = None;
    loop {
        if endpoint.is_none() {
            endpoint = Some(discover_endpoint());
        }
        let Some(ep) = endpoint.clone() else {
            std::thread::sleep(Duration::from_millis(1000));
            continue;
        };
        match ep.fetch("/connections") {
            Ok((body, used)) => {
                let res = apply_response(&body);
                if let Ok(mut p) = POLLER.lock() {
                    p.connected = res.is_ok();
                    if res.is_ok() {
                        p.endpoint = used;
                    } else {
                        if p.endpoint.is_empty() {
                            p.endpoint = used;
                        }
                    }
                }
                if res.is_err() {
                    endpoint = None;
                    std::thread::sleep(Duration::from_millis(800));
                    continue;
                }
            }
            Err(_) => {
                if let Ok(mut p) = POLLER.lock() {
                    p.connected = false;
                }
                endpoint = None;
                std::thread::sleep(Duration::from_millis(1000));
                continue;
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn apply_response(body: &[u8]) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_slice(body).map_err(|e| e.to_string())?;
    let conns = v
        .get("connections")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    let now = now_ms();
    let mut active_ids: HashSet<String> = HashSet::with_capacity(conns.len());
    let mut new_last: HashMap<String, (u64, u64)> = HashMap::with_capacity(conns.len());
    let mut deltas: Vec<(String, String, bool, u64, u64)> = Vec::new();
    let mut remote_sources: HashMap<String, HashSet<String>> = HashMap::new();
    let mut active = 0usize;

    for c in &conns {
        let id = c.get("id").and_then(|x| x.as_str()).unwrap_or("");
        if id.is_empty() {
            continue;
        }
        active += 1;
        active_ids.insert(id.to_string());
        let Some(m) = c.get("metadata") else {
            continue;
        };
        let meta_str = |k: &str| -> String {
            m.get(k)
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let source = meta_str("sourceIP");
        let dest_ip = meta_str("destinationIP");
        let host = meta_str("host");
        let remote_dest = meta_str("remoteDestination");
        let inbound_port = meta_str("inboundPort").parse::<u16>().ok();
        if let Some(port) = inbound_port {
            add_port(port);
        }
        let dest_port = meta_str("destinationPort").parse::<u16>().ok();

        // 远程目标展示优先级：实际目标 IP > 域名 host > 代理节点地址
        let target = if !dest_ip.is_empty() {
            dest_ip.clone()
        } else if !host.is_empty() {
            host.clone()
        } else if !remote_dest.is_empty() {
            remote_dest.clone()
        } else {
            "未知目标".to_string()
        };

        let probe_ip = parse_ip(&dest_ip)
            .or_else(|| parse_ip(&remote_dest))
            .or_else(|| parse_ip(&host));
        let lan = probe_ip
            .map(|ip| geo::is_lan_endpoint(&ip, dest_port))
            .unwrap_or(false);

        let hint_ip = if !remote_dest.is_empty() {
            remote_dest.clone()
        } else if !dest_ip.is_empty() {
            dest_ip.clone()
        } else {
            String::new()
        };
        if !hint_ip.is_empty() {
            remote_sources
                .entry(hint_ip)
                .or_default()
                .insert(source.clone());
        }

        let up = c.get("upload").and_then(|x| x.as_u64()).unwrap_or(0);
        let down = c.get("download").and_then(|x| x.as_u64()).unwrap_or(0);
        let (du, dd) = if let Some((pu, pd)) = POLLER
            .lock()
            .ok()
            .and_then(|p| p.last.get(id).copied())
        {
            (up.saturating_sub(pu), down.saturating_sub(pd))
        } else {
            // 新出现的连接：只有刚开始不久才计入当前累计值，避免程序启动时把既有长连接的历史流量一次性灌入
            let recent = c
                .get("start")
                .and_then(|x| x.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| {
                    let st = dt.timestamp_millis().max(0) as u64;
                    now >= st && now.saturating_sub(st) <= 3000
                })
                .unwrap_or(true);
            if recent {
                (up, down)
            } else {
                (0, 0)
            }
        };
        if du > 0 || dd > 0 {
            deltas.push((source, target, lan, dd, du));
        }
        new_last.insert(id.to_string(), (up, down));
    }

    if let Ok(mut p) = POLLER.lock() {
        for (source, target, lan, rx, tx) in deltas {
            let e = p
                .pending
                .entry((source, target, lan))
                .or_default();
            e.rx = e.rx.saturating_add(rx);
            e.tx = e.tx.saturating_add(tx);
        }
        p.last = new_last;
        p.active = active;
        p.remote_sources = remote_sources;
    }
    let _ = active_ids;
    Ok(())
}

/// 取出自上次调用以来的全部增量（供引擎每 tick 消费）
pub fn take_pending() -> Vec<ClashRow> {
    let Ok(mut p) = POLLER.lock() else {
        return Vec::new();
    };
    let drained: Vec<((String, String, bool), Pair)> = p.pending.drain().collect();
    drained
        .into_iter()
        .map(|((source, target, lan), pair)| ClashRow {
            source,
            target,
            rx: pair.rx,
            tx: pair.tx,
            lan,
        })
        .collect()
}

/// 清理插件状态（关闭插件时丢弃未消费的增量，避免重新安装时出现旧数据尖峰）
pub fn clear_pending() {
    if let Ok(mut p) = POLLER.lock() {
        p.pending.clear();
    }
}

pub fn status() -> ClashStatus {
    let (connected, endpoint, active) = match POLLER.lock() {
        Ok(p) => (p.connected, p.endpoint.clone(), p.active),
        Err(_) => (false, String::new(), 0),
    };
    ClashStatus {
        connected,
        endpoint,
        active_connections: active,
        listen_ports: listen_ports(),
    }
}

/// 若某条 mihomo 出站连接的目标对应活跃 Clash 连接且来源唯一，返回该来源原始地址
pub fn guess_source_for_remote(ip: &str) -> Option<String> {
    let p = POLLER.lock().ok()?;
    let set = p.remote_sources.get(ip)?;
    if set.len() == 1 {
        set.iter().next().cloned()
    } else {
        None
    }
}

pub fn listen_ports() -> Vec<u16> {
    let mut v: Vec<u16> = PORTS
        .read()
        .map(|s| s.iter().copied().collect())
        .unwrap_or_default();
    v.sort_unstable();
    v
}

pub fn is_listen_port(port: u16) -> bool {
    PORTS.read().map(|s| s.contains(&port)).unwrap_or(false)
}

fn add_port(port: u16) {
    if port == 0 {
        return;
    }
    if let Ok(mut s) = PORTS.write() {
        if !s.contains(&port) {
            s.insert(port);
        }
    }
}

/// 是否是 mihomo / Clash.Meta 内核进程（不包含 Clash Verge 的 GUI 进程）
pub fn is_mihomo_proc(name: &str) -> bool {
    let l = name.trim().to_ascii_lowercase();
    l.contains("mihomo") || l.starts_with("clash-meta")
}

/// 规范化 Clash API 返回的 sourceIP：空 / 回环 / 本机网卡地址 → 本机，其余保留原 IP
pub fn source_label<F: Fn(&IpAddr) -> bool>(raw: &str, is_local: F) -> String {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("localhost") {
        return "本机".to_string();
    }
    match parse_ip(s) {
        Some(ip) => {
            if ip.is_loopback() || ip.is_unspecified() || is_local(&ip) {
                "本机".to_string()
            } else {
                ip.to_string()
            }
        }
        None => s.to_string(),
    }
}

pub fn split_label(source: &str) -> String {
    format!("mihomo-{source}")
}

fn parse_ip(s: &str) -> Option<IpAddr> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    s.split('%').next()?.parse::<IpAddr>().ok()
}

// ------------------------- 端点发现 -------------------------

fn strip_quotes(s: &str) -> String {
    s.trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .trim()
        .to_string()
}

fn candidate_config_files() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(app) = std::env::var("APPDATA") {
        let base = PathBuf::from(app);
        for sub in [
            "io.github.clash-verge-rev.clash-verge-rev",
            "clash-verge-rev",
            "clash-verge",
            "Clash Verge",
        ] {
            dirs.push(base.join(sub));
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local);
        for sub in [
            "io.github.clash-verge-rev.clash-verge-rev",
            "clash-verge-rev",
            "clash-verge",
        ] {
            dirs.push(base.join(sub));
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(home).join(".config").join("clash"));
    }
    let mut files = Vec::new();
    for d in dirs {
        for name in ["clash-verge.yaml", "config.yaml"] {
            let p = d.join(name);
            if p.is_file() {
                files.push(p);
            }
        }
    }
    files
}

fn discover_endpoint() -> Endpoint {
    let mut pipe: Option<String> = None;
    let mut addr: Option<String> = None;
    let mut secret = String::new();

    for path in candidate_config_files() {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines() {
            let s = line.trim();
            if s.is_empty() || s.starts_with('#') {
                continue;
            }
            if let Some(v) = s.strip_prefix("external-controller-pipe:") {
                let v = strip_quotes(v);
                if !v.is_empty() && pipe.is_none() {
                    pipe = Some(v);
                }
            } else if let Some(v) = s.strip_prefix("external-controller:") {
                let mut v = strip_quotes(v);
                if v.starts_with("http://") || v.starts_with("https://") {
                    v = v
                        .trim_start_matches("http://")
                        .trim_start_matches("https://")
                        .to_string();
                }
                if v.starts_with(':') {
                    v = format!("127.0.0.1{v}");
                } else if v.starts_with("0.0.0.0:") {
                    v = v.replacen("0.0.0.0:", "127.0.0.1:", 1);
                } else if v.starts_with("[::]:") {
                    v = v.replacen("[::]:", "127.0.0.1:", 1);
                }
                if !v.is_empty() && addr.is_none() {
                    addr = Some(v);
                }
            } else if let Some(v) = s.strip_prefix("secret:") {
                let v = strip_quotes(v);
                if secret.is_empty() && !v.is_empty() {
                    secret = v;
                }
            } else if let Some(v) = s.strip_prefix("mixed-port:") {
                if let Ok(p) = v.trim().parse::<u16>() {
                    add_port(p);
                }
            } else if let Some(v) = s.strip_prefix("socks-port:") {
                if let Ok(p) = v.trim().parse::<u16>() {
                    add_port(p);
                }
            } else if let Some(v) = s.strip_prefix("port:") {
                if let Ok(p) = v.trim().parse::<u16>() {
                    add_port(p);
                }
            } else if let Some(v) = s.strip_prefix("redir-port:") {
                if let Ok(p) = v.trim().parse::<u16>() {
                    add_port(p);
                }
            } else if let Some(v) = s.strip_prefix("tproxy-port:") {
                if let Ok(p) = v.trim().parse::<u16>() {
                    add_port(p);
                }
            } else if let Some(rest) = s.strip_prefix("listen:") {
                let v = strip_quotes(rest);
                if let Some((_, port)) = v.rsplit_once(':') {
                    if let Ok(p) = port.trim().parse::<u16>() {
                        add_port(p);
                    }
                }
            }
        }
        if pipe.is_some() && addr.is_some() && !secret.is_empty() {
            break;
        }
    }

    if pipe.is_none() && addr.is_none() {
        pipe = Some(DEFAULT_PIPE.to_string());
        addr = Some(DEFAULT_HTTP.to_string());
    }
    Endpoint { pipe, addr, secret }
}

// ------------------------- 极简 HTTP 客户端（命名管道 / 本地 TCP） -------------------------

fn auth_header(secret: &str) -> String {
    if secret.trim().is_empty() {
        String::new()
    } else {
        format!("Authorization: Bearer {}\r\n", secret.trim())
    }
}

fn http_get_pipe(pipe: &str, path: &str, secret: &str) -> Result<Vec<u8>, String> {
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe)
        .map_err(|e| e.to_string())?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{}\r\n",
        auth_header(secret)
    );
    f.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    f.flush().ok();
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    parse_response(&buf)
}

fn http_get_tcp(addr: &str, path: &str, secret: &str) -> Result<Vec<u8>, String> {
    let sock_addr: SocketAddr = addr
        .parse()
        .map_err(|e| format!("地址无效 {addr}: {e}"))?;
    let mut s = TcpStream::connect_timeout(&sock_addr, Duration::from_millis(400))
        .map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(800)));
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{}\r\n",
        addr,
        auth_header(secret)
    );
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    s.flush().ok();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    parse_response(&buf)
}

fn parse_response(raw: &[u8]) -> Result<Vec<u8>, String> {
    let (head, body) = split_head(raw).ok_or_else(|| "响应格式错误".to_string())?;
    let head_str = String::from_utf8_lossy(head);
    let status = head_str.lines().next().unwrap_or("");
    if !status.contains(" 200") {
        return Err(format!("HTTP {}", status.trim()));
    }
    let lower = head_str.to_ascii_lowercase();
    if lower.contains("transfer-encoding: chunked") {
        Ok(decode_chunked(body))
    } else if let Some(len) = content_length(&lower) {
        Ok(body[..body.len().min(len)].to_vec())
    } else {
        Ok(body.to_vec())
    }
}

fn split_head(raw: &[u8]) -> Option<(&[u8], &[u8])> {
    raw.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| (&raw[..i], &raw[i + 4..]))
        .or_else(|| {
            raw.windows(2)
                .position(|w| w == b"\n\n")
                .map(|i| (&raw[..i], &raw[i + 2..]))
        })
}

fn content_length(head_lower: &str) -> Option<usize> {
    for line in head_lower.lines() {
        if let Some(v) = line.trim().strip_prefix("content-length:") {
            return v.trim().parse::<usize>().ok();
        }
    }
    None
}

fn decode_chunked(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while !body.is_empty() {
        let Some(pos) = body.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let line = String::from_utf8_lossy(&body[..pos]);
        let size_str = line.split(';').next().unwrap_or("").trim();
        let Ok(n) = usize::from_str_radix(size_str, 16) else {
            break;
        };
        if n == 0 {
            break;
        }
        let start = pos + 2;
        if start + n > body.len() {
            break;
        }
        out.extend_from_slice(&body[start..start + n]);
        body = &body[(start + n).min(body.len())..];
        if body.starts_with(b"\r\n") {
            body = &body[2..];
        } else if body.starts_with(b"\n") {
            body = &body[1..];
        }
    }
    out
}