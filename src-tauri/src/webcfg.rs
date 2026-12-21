//! 网页配置服务：在运行中的 NetPulse 进程内开一个轻量 HTTP 端口，
//! 不打开桌面主窗口也能通过浏览器使用与桌面端完全相同的 React 界面，
//! 查看实时状态、连接、历史明细与修改全部设置。
//! 不依赖额外的 HTTP 框架，使用标准库 TcpListener 提供内嵌的桌面前端构建产物。

use crate::config::Settings;
use crate::engine::AppState;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

static APP: OnceLock<AppHandle> = OnceLock::new();

struct Ctl {
    enabled: bool,
    port: u16,
    lan: bool,
    error: Option<String>,
    stop: Option<Arc<AtomicBool>>,
    handle: Option<JoinHandle<()>>,
}

static CTL: OnceLock<Mutex<Ctl>> = OnceLock::new();

fn ctl() -> &'static Mutex<Ctl> {
    CTL.get_or_init(|| {
        Mutex::new(Ctl {
            enabled: false,
            port: 17890,
            lan: true,
            error: None,
            stop: None,
            handle: None,
        })
    })
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct WebConsoleStatus {
    pub enabled: bool,
    pub running: bool,
    pub port: u16,
    pub lan: bool,
    pub urls: Vec<String>,
    pub error: Option<String>,
    pub token_set: bool,
}

pub fn init(app: AppHandle) {
    let _ = APP.set(app);
}

/// 设置更新后通知桌面端界面同步（网页端修改设置时桌面窗口保持同步）
pub fn notify_settings_changed(settings: &Settings) {
    if let Some(app) = APP.get() {
        let _ = app.emit("settings", settings);
    }
}

fn local_ipv4s() -> Vec<String> {
    let mut out = Vec::new();
    let mut raws = unsafe { crate::net::list_ifaces_raw() };
    // 物理网卡（Wi-Fi / 以太网）排在前面，虚拟网卡（vEthernet / WSL 等）排后，
    // 供界面「复制局域网地址」优先取到真实局域网地址。
    raws.sort_by_key(|r| match r.kind.as_str() {
        "wifi" | "ethernet" if r.hardware => 0,
        "wifi" | "ethernet" => 1,
        "other" => 2,
        "virtual" => 3,
        _ => 4,
    });
    for r in raws {
        if !r.oper_up {
            continue;
        }
        for ip in r.ips {
            if let Ok(v4) = ip.parse::<Ipv4Addr>() {
                if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() {
                    continue;
                }
                let s = v4.to_string();
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
    }
    out
}

fn build_urls(port: u16, lan: bool) -> Vec<String> {
    let mut urls = vec![format!("http://127.0.0.1:{port}/")];
    if lan {
        for ip in local_ipv4s() {
            urls.push(format!("http://{ip}:{port}/"));
        }
    }
    urls
}

/// 按最新设置应用监听状态：启用/停用、端口或局域网开关变化时重建监听线程
pub fn apply(settings: &Settings) {
    let want_enabled = settings.web_console_enabled;
    let want_port = settings.web_console_port.max(1024);
    let want_lan = settings.web_console_lan;
    let mut c = ctl().lock().unwrap();
    if want_enabled
        && c.enabled
        && c.port == want_port
        && c.lan == want_lan
        && c.error.is_none()
    {
        return;
    }
    // 先停掉旧监听并等待 accept 线程退出，避免同端口切换 127.0.0.1 / 0.0.0.0 时端口尚未释放
    if let Some(stop) = c.stop.take() {
        stop.store(true, Ordering::SeqCst);
    }
    if let Some(h) = c.handle.take() {
        let _ = h.join();
    }
    c.enabled = false;
    c.error = None;
    c.port = want_port;
    c.lan = want_lan;
    if !want_enabled {
        return;
    }
    let bind_ip = if want_lan { "0.0.0.0" } else { "127.0.0.1" };
    let addr = format!("{bind_ip}:{want_port}");
    match TcpListener::bind(&addr) {
        Ok(listener) => {
            let _ = listener.set_nonblocking(true);
            let stop = Arc::new(AtomicBool::new(false));
            let stop2 = stop.clone();
            match std::thread::Builder::new()
                .name("netpulse-webcfg".into())
                .spawn(move || accept_loop(listener, stop2))
            {
                Ok(h) => {
                    c.stop = Some(stop);
                    c.handle = Some(h);
                    c.enabled = true;
                }
                Err(e) => {
                    c.error = Some(format!("创建网页配置服务线程失败：{e}"));
                }
            }
        }
        Err(e) => {
            c.error = Some(format!("监听 {addr} 失败：{e}"));
        }
    }
}

pub fn status(settings: &Settings) -> WebConsoleStatus {
    let c = ctl().lock().unwrap();
    let running = c.enabled && settings.web_console_enabled;
    WebConsoleStatus {
        enabled: settings.web_console_enabled,
        running,
        port: c.port,
        lan: c.lan,
        urls: if running {
            build_urls(c.port, c.lan)
        } else {
            Vec::new()
        },
        error: c.error.clone(),
        token_set: !settings.web_console_token.is_empty(),
    }
}

fn accept_loop(listener: TcpListener, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
                std::thread::spawn(move || handle_conn(stream));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                // 原来睡 120ms 会让浏览器并发请求（静态资源、API 轮询）逐个排队等待，
                // 页面首屏和切换明显发卡；5ms 足够空闲省 CPU，停止监听也能很快退出。
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

struct HttpReq {
    method: String,
    path: String,
    key: String,
    body: Vec<u8>,
}

fn find_headers_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn read_request(stream: &mut TcpStream) -> Option<HttpReq> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut tmp = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = find_headers_end(&buf) {
            break pos;
        }
        if buf.len() > 64 * 1024 {
            return None;
        }
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return None,
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let mut first_parts = first.split_whitespace();
    let method = first_parts.next()?.to_string();
    let path = first_parts.next()?.to_string();
    let mut content_length = 0usize;
    let mut key = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("x-netpulse-key") {
                key = v.to_string();
            }
        }
    }
    if content_length > 2 * 1024 * 1024 {
        return None;
    }
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    body.truncate(content_length);
    Some(HttpReq {
        method,
        path,
        key,
        body,
    })
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn send_json<T: Serialize>(stream: &mut TcpStream, status: &str, value: &T) {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    respond(stream, status, "application/json; charset=utf-8", &body);
}

fn send_error(stream: &mut TcpStream, status: &str, message: &str) {
    send_json(stream, status, &json!({ "error": message }));
}

fn authorized(req: &HttpReq, state: &AppState) -> bool {
    let token = state.settings.lock().unwrap().web_console_token.clone();
    token.is_empty() || req.key == token
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
                if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(b[i]);
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn split_path_query(raw: &str) -> (String, HashMap<String, String>) {
    let (path, qs) = match raw.split_once('?') {
        Some((p, q)) => (p.to_string(), q),
        None => (raw.to_string(), ""),
    };
    let mut map = HashMap::new();
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        map.insert(pct_decode(k), pct_decode(v));
    }
    (path, map)
}

fn q_str(q: &HashMap<String, String>, key: &str, default: &str) -> String {
    q.get(key).cloned().unwrap_or_else(|| default.to_string())
}

fn q_u32(q: &HashMap<String, String>, key: &str, default: u32) -> u32 {
    q.get(key).and_then(|v| v.parse::<u32>().ok()).unwrap_or(default)
}

fn q_i64(q: &HashMap<String, String>, key: &str) -> Option<i64> {
    q.get(key).and_then(|v| v.parse::<i64>().ok())
}

fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    WEB_ASSETS
        .iter()
        .find(|(p, _, _)| *p == path)
        .map(|(_, mime, bytes)| (*mime, *bytes))
}

fn handle_conn(mut stream: TcpStream) {
    let Some(req) = read_request(&mut stream) else {
        send_error(&mut stream, "400 Bad Request", "无效请求");
        return;
    };
    let (path, query) = split_path_query(&req.path);
    let method = req.method.as_str();

    // 静态页面与前端资源不需要鉴权；API 在设置访问密钥后校验请求头 X-NetPulse-Key
    if method == "GET" {
        if path == "/" || path == "/index.html" {
            match asset("/index.html") {
                Some((mime, bytes)) => respond(&mut stream, "200 OK", mime, bytes),
                None => respond(
                    &mut stream,
                    "503 Service Unavailable",
                    "text/plain; charset=utf-8",
                    "前端资源尚未构建，请先执行 npm run build".as_bytes(),
                ),
            }
            return;
        }
        if let Some((mime, bytes)) = asset(&path) {
            respond(&mut stream, "200 OK", mime, bytes);
            return;
        }
        if path == "/favicon.ico" {
            respond(&mut stream, "204 No Content", "image/x-icon", &[]);
            return;
        }
    }

    let Some(app) = APP.get() else {
        send_error(&mut stream, "503 Service Unavailable", "服务未初始化");
        return;
    };
    let state = app.state::<AppState>();
    if path.starts_with("/api/") && !authorized(&req, &state) {
        send_error(&mut stream, "401 Unauthorized", "需要正确的访问密钥");
        return;
    }

    match (method, path.as_str()) {
        ("GET", "/api/snapshot") => {
            let snap = state.inner.lock().unwrap().latest.clone();
            send_json(&mut stream, "200 OK", &snap);
        }
        ("GET", "/api/meta") => {
            let mut m = state.meta.lock().unwrap().clone();
            {
                let inner = state.inner.lock().unwrap();
                m.etw_active = inner.live.etw_active();
                m.etw_error = inner.live.etw_error_msg();
            }
            send_json(&mut stream, "200 OK", &m);
        }
        ("GET", "/api/overview") => {
            let snapshot = state.inner.lock().unwrap().latest.clone();
            let meta = {
                let mut m = state.meta.lock().unwrap().clone();
                let inner = state.inner.lock().unwrap();
                m.etw_active = inner.live.etw_active();
                m.etw_error = inner.live.etw_error_msg();
                m
            };
            send_json(
                &mut stream,
                "200 OK",
                &json!({ "meta": meta, "snapshot": snapshot }),
            );
        }
        ("GET", "/api/settings") => {
            let settings = state.settings.lock().unwrap().clone();
            send_json(&mut stream, "200 OK", &settings);
        }
        ("POST", "/api/settings") => {
            let parsed = serde_json::from_slice::<Settings>(&req.body);
            match parsed {
                Ok(settings) => match crate::commands::apply_settings(&state, settings) {
                    Ok(saved) => send_json(&mut stream, "200 OK", &saved),
                    Err(e) => send_error(&mut stream, "500 Internal Server Error", &e),
                },
                Err(e) => send_error(
                    &mut stream,
                    "400 Bad Request",
                    &format!("设置 JSON 解析失败：{e}"),
                ),
            }
        }
        ("POST", "/api/autostart") => {
            let parsed: Result<serde_json::Value, _> = serde_json::from_slice(&req.body);
            let enable = parsed
                .ok()
                .and_then(|v| v.get("enable").and_then(|x| x.as_bool()));
            match enable {
                Some(flag) => match crate::commands::apply_autostart(&state, flag) {
                    Ok(saved) => send_json(&mut stream, "200 OK", &saved),
                    Err(e) => send_error(&mut stream, "500 Internal Server Error", &e),
                },
                None => send_error(&mut stream, "400 Bad Request", "缺少 enable 布尔值"),
            }
        }
        ("POST", "/api/firewall") => {
            let port = state.settings.lock().unwrap().web_console_port;
            match crate::commands::firewall_allow_web_port(port) {
                Ok(message) => {
                    send_json(&mut stream, "200 OK", &json!({ "ok": true, "message": message }))
                }
                Err(e) => send_error(&mut stream, "500 Internal Server Error", &e),
            }
        }
        ("GET", "/api/web") => {
            let settings = state.settings.lock().unwrap().clone();
            let st = status(&settings);
            send_json(&mut stream, "200 OK", &st);
        }
        ("GET", "/api/connections") => {
            let rows = crate::commands::list_connections(&state);
            send_json(&mut stream, "200 OK", &rows);
        }
        ("GET", "/api/rank") => {
            let rows = crate::commands::rank_rows(
                &state,
                q_str(&query, "kind", "proc"),
                q_str(&query, "range", "1d"),
                q_str(&query, "iface", ""),
                q_str(&query, "ssid", ""),
                q_str(&query, "net", "all"),
            );
            send_json(&mut stream, "200 OK", &rows);
        }
        ("GET", "/api/history") => {
            let days = q_u32(&query, "days", 7);
            let data = crate::commands::history_data(&state, days);
            send_json(&mut stream, "200 OK", &data);
        }
        ("GET", "/api/breakdown") => {
            let kind = q_str(&query, "kind", "iface");
            let days = q_u32(&query, "days", 7);
            let rows = crate::commands::breakdown_rows(&state, &kind, days);
            send_json(&mut stream, "200 OK", &rows);
        }
        ("GET", "/api/period") => {
            let start = q_i64(&query, "start_hour");
            let end = q_i64(&query, "end_hour");
            match (start, end) {
                (Some(s), Some(e)) => {
                    let data = crate::commands::period_data(&state, s, e);
                    send_json(&mut stream, "200 OK", &data);
                }
                _ => send_error(&mut stream, "400 Bad Request", "缺少 start_hour / end_hour"),
            }
        }
        ("GET", "/api/proc_remotes") => {
            let process = q_str(&query, "process", "");
            let start = q_i64(&query, "start_hour");
            let end = q_i64(&query, "end_hour");
            if process.is_empty() {
                send_error(&mut stream, "400 Bad Request", "缺少 process");
            } else if let (Some(s), Some(e)) = (start, end) {
                let rows = crate::commands::proc_remotes_rows(&state, &process, s, e);
                send_json(&mut stream, "200 OK", &rows);
            } else {
                send_error(&mut stream, "400 Bad Request", "缺少 start_hour / end_hour");
            }
        }
        ("GET", "/api/clash") => {
            let st = crate::clash::status();
            send_json(&mut stream, "200 OK", &st);
        }
        ("GET", "/api/geoip/status") => {
            let st = crate::commands::geoip_status_state(&state);
            send_json(&mut stream, "200 OK", &st);
        }
        ("POST", "/api/geoip/download") => match crate::geo::download_geoip_files() {
            Ok(()) => {
                let st = crate::commands::geoip_reload_state(&state);
                send_json(&mut stream, "200 OK", &st);
            }
            Err(e) => send_error(&mut stream, "500 Internal Server Error", &e),
        },
        // ------------------------- 应用内更新 -------------------------
        ("GET", "/api/update/status") => {
            send_json(&mut stream, "200 OK", &crate::update::status());
        }
        ("POST", "/api/update/check") => {
            let prefix = state.settings.lock().unwrap().update_accelerator.clone();
            match crate::update::check_update(&prefix) {
                Ok(st) => send_json(&mut stream, "200 OK", &st),
                Err(e) => send_error(&mut stream, "500 Internal Server Error", &e),
            }
        }
        ("POST", "/api/update/download") => {
            let prefix = state.settings.lock().unwrap().update_accelerator.clone();
            match crate::update::start_download(prefix) {
                Ok(st) => send_json(&mut stream, "200 OK", &st),
                Err(e) => send_error(&mut stream, "400 Bad Request", &e),
            }
        }
        ("POST", "/api/update/install") => match crate::update::start_install() {
            Ok(()) => {
                send_json(&mut stream, "200 OK", &json!({ "ok": true }));
                let app2 = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(900));
                    app2.exit(0);
                });
            }
            Err(e) => send_error(&mut stream, "400 Bad Request", &e),
        },
        ("GET", "/api/export_csv") => {
            let kind = q_str(&query, "kind", "daily");
            let days = q_u32(&query, "days", 7);
            match crate::commands::export_csv_content(&state, &kind, days) {
                Ok((filename, content)) => send_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "filename": filename, "content": content }),
                ),
                Err(e) => send_error(&mut stream, "400 Bad Request", &e),
            }
        }
        ("POST", "/api/kill_process") => {
            let parsed: Result<serde_json::Value, _> = serde_json::from_slice(&req.body);
            let pid = parsed
                .ok()
                .and_then(|v| v.get("pid").and_then(|x| x.as_u64()))
                .map(|v| v as u32);
            match pid {
                Some(pid) => match crate::commands::kill_process_now(pid) {
                    Ok(()) => send_json(&mut stream, "200 OK", &json!(true)),
                    Err(e) => send_error(&mut stream, "400 Bad Request", &e),
                },
                None => send_error(&mut stream, "400 Bad Request", "缺少 pid"),
            }
        }
        _ => send_error(&mut stream, "404 Not Found", "接口或页面不存在"),
    }
}