use crate::clash;
use crate::config::{self, Settings};
use crate::conns;
use crate::engine::{AppState, ConnView, GeoStatus, Inner, MetaInfo, Snapshot};
use crate::etw::FlowKey;
use crate::geo::{self, GeoStore};
use crate::procutil;
use crate::store::{HistoryData, KeyStat, PeriodData};
use serde::Serialize;
use crate::util;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use tauri::{AppHandle, Manager, State};

// ------------------------- 窗口控制 -------------------------

#[tauri::command]
pub fn window_ready(app: AppHandle, window: tauri::WebviewWindow) {
    crate::webview_mode::set_ui_hidden(&app, false);
    let _ = window.show();
    let _ = window.set_focus();
}

#[tauri::command]
pub fn win_minimize(app: AppHandle, window: tauri::WebviewWindow) {
    crate::webview_mode::set_ui_hidden(&app, true);
    let _ = window.minimize();
}

#[tauri::command]
pub fn win_toggle_maximize(window: tauri::WebviewWindow) -> bool {
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
        false
    } else {
        let _ = window.maximize();
        true
    }
}

#[tauri::command]
pub fn win_hide(app: AppHandle, _window: tauri::WebviewWindow) {
    let lightweight = app.state::<AppState>().settings.lock().unwrap().lightweight_mode;
    crate::hide_main_to_tray(&app, lightweight);
}

#[tauri::command]
pub fn win_close(window: tauri::WebviewWindow) {
    let _ = window.close();
}

#[tauri::command]
pub fn restart_app(app: AppHandle) {
    crate::restart_process();
    app.exit(0);
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

// ------------------------- 状态 / 设置 -------------------------

#[tauri::command]
pub fn get_snapshot(state: State<AppState>) -> Option<Snapshot> {
    state.inner.lock().unwrap().latest.clone()
}

#[tauri::command]
pub fn get_meta(state: State<AppState>) -> MetaInfo {
    let mut m = state.meta.lock().unwrap().clone();
    let inner = state.inner.lock().unwrap();
    m.etw_active = inner.live.etw_active();
    m.etw_error = inner.live.etw_error_msg();
    m
}

#[tauri::command]
pub fn get_settings(state: State<AppState>) -> Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
pub fn update_settings(state: State<AppState>, settings: Settings) -> Result<Settings, String> {
    apply_settings(&state, settings)
}

/// 桌面端设置页与网页配置端口共用的设置应用逻辑
pub fn apply_settings(state: &AppState, mut settings: Settings) -> Result<Settings, String> {
    settings.sanitize();
    config::save_settings(&settings)?;
    geo::set_lan_rules(&settings.lan_rules);
    *state.settings.lock().unwrap() = settings.clone();
    crate::webcfg::apply(&settings);
    crate::webcfg::notify_settings_changed(&settings);
    Ok(settings)
}

#[tauri::command]
pub fn set_autostart(state: State<AppState>, enable: bool) -> Result<Settings, String> {
    apply_autostart(&state, enable)
}

/// 桌面端设置页与网页配置端口共用：通过计划任务开关开机自启
pub fn apply_autostart(state: &AppState, enable: bool) -> Result<Settings, String> {
    config::set_autostart(enable)?;
    let saved = {
        let mut s = state.settings.lock().unwrap();
        s.autostart = config::autostart_enabled();
        let _ = config::save_settings(&s);
        s.clone()
    };
    crate::webcfg::notify_settings_changed(&saved);
    Ok(saved)
}

/// 网页配置服务当前运行状态与可访问地址
#[tauri::command]
pub fn get_web_console_status(state: State<AppState>) -> crate::webcfg::WebConsoleStatus {
    let settings = state.settings.lock().unwrap().clone();
    crate::webcfg::status(&settings)
}

/// 网页配置服务：为当前监听端口添加 Windows 防火墙入站放行规则（需要管理员）
#[tauri::command]
pub fn web_console_firewall(state: State<AppState>) -> Result<String, String> {
    let port = state.settings.lock().unwrap().web_console_port;
    firewall_allow_web_port(port)
}

pub fn firewall_allow_web_port(port: u16) -> Result<String, String> {
    if !util::is_admin() {
        return Err("需要管理员权限才能添加防火墙规则".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // 先删除同名旧规则，避免重复添加或端口变更后残留
    let _ = std::process::Command::new("netsh")
        .args([
            "advfirewall",
            "firewall",
            "delete",
            "rule",
            "name=NetPulse Web Config",
        ])
        .output();
    let program = format!("program={}", exe.display());
    let localport = format!("localport={port}");
    let out = std::process::Command::new("netsh")
        .args([
            "advfirewall",
            "firewall",
            "add",
            "rule",
            "name=NetPulse Web Config",
            "dir=in",
            "action=allow",
            &program,
            "protocol=TCP",
            &localport,
            "profile=any",
            "enable=yes",
        ])
        .output()
        .map_err(|e| format!("无法运行 netsh：{e}"))?;
    if out.status.success() {
        Ok(format!("已添加 Windows 防火墙入站规则：NetPulse Web Config · TCP {port}"))
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(format!("添加防火墙规则失败：{} {}", err, stdout).trim().to_string())
    }
}

#[tauri::command]
pub fn is_autostart_enabled() -> bool {
    config::autostart_enabled()
}

// ------------------------- 连接明细 -------------------------

#[tauri::command]
pub fn get_connections(state: State<AppState>) -> Vec<ConnView> {
    list_connections(&state)
}

pub fn list_connections(state: &AppState) -> Vec<ConnView> {
    let settings = state.settings.lock().unwrap().clone();
    // 系统连接表枚举放到锁外，避免大连接表时长时间占住 engine 的 inner 锁
    let rows = conns::list_connections();
    let mut inner = state.inner.lock().unwrap();
    let now = util::now_ms();
    let Inner { live, geo, .. } = &mut *inner;
    let live_flows = &live.live_flows;

    let mut udp_recent: HashMap<(u32, u16), FlowKey> = HashMap::new();
    for (key, lf) in live_flows {
        if key.proto == 1 {
            let better = match udp_recent.get(&(key.pid, lf.local_port)) {
                Some(old) => {
                    let cur = live_flows
                        .get(old)
                        .map(|f| f.rx + f.tx)
                        .unwrap_or(0);
                    lf.rx + lf.tx > cur
                }
                None => true,
            };
            if better {
                udp_recent.insert((key.pid, lf.local_port), *key);
            }
        }
    }

    let mut out: Vec<ConnView> = Vec::with_capacity(rows.len() + 16);
    let mut matched: HashSet<FlowKey> = HashSet::new();

    for r in &rows {
        let remote_ip: Option<IpAddr> = r.remote_addr.parse().ok();
        let mut flow_key: Option<FlowKey> = None;
        if r.proto == "TCP" {
            if let Some(ip) = remote_ip {
                if !ip.is_unspecified() && r.remote_port != 0 {
                    let k = FlowKey {
                        pid: r.pid,
                        ip,
                        port: r.remote_port,
                        proto: 0,
                    };
                    if live_flows.contains_key(&k) {
                        flow_key = Some(k);
                        matched.insert(k);
                    }
                }
            }
        } else if let Some(k) = udp_recent.get(&(r.pid, r.local_port)).copied() {
            flow_key = Some(k);
            matched.insert(k);
        }

        let mut remote_addr = r.remote_addr.clone();
        let mut remote_port = r.remote_port;
        let mut rx = 0u64;
        let mut tx = 0u64;
        let mut rx_rate = 0u64;
        let mut tx_rate = 0u64;
        let mut last_seen = 0u64;
        let mut join_ip: Option<IpAddr> = None;
        if let Some(k) = flow_key {
            if let Some(f) = live_flows.get(&k) {
                rx = f.rx;
                tx = f.tx;
                rx_rate = f.rx_rate;
                tx_rate = f.tx_rate;
                last_seen = f.last_seen;
                if r.proto == "UDP" {
                    remote_addr = k.ip.to_string();
                    remote_port = k.port;
                    join_ip = Some(k.ip);
                } else {
                    join_ip = Some(k.ip);
                }
            }
        } else if r.proto == "TCP" && remote_port == 0 {
            remote_addr = String::new();
        }

        // 归属地/域名：优先用 ETW 流对应的远端 IP；受限模式没有 ETW，回落到连接表里的远端地址
        let eff_ip = join_ip.or(remote_ip);
        let (geo_b, host) = describe_remote(geo, &settings, eff_ip);
        let lan = eff_ip
            .map(|ip| geo::is_lan_endpoint(&ip, Some(remote_port)))
            .unwrap_or(false);
        out.push(ConnView {
            proto: r.proto.to_string(),
            family: r.family,
            local_addr: r.local_addr.clone(),
            local_port: r.local_port,
            remote_addr,
            remote_port,
            state: r.state.clone(),
            pid: r.pid,
            process: clash_conn_process(&procutil::proc_name(r.pid), r.local_port, eff_ip, &settings),
            rx,
            tx,
            rx_rate,
            tx_rate,
            last_seen,
            host,
            geo: geo_b,
            lan,
            recent: false,
        });
    }

    // 系统连接表里没有、但 ETW 近期记录到流量的连接（短连接 / UDP 远端）
    let mut recent: Vec<(&FlowKey, &crate::engine::LiveFlow)> = live_flows
        .iter()
        .filter(|(k, f)| !matched.contains(k) && f.rx + f.tx > 0 && now.saturating_sub(f.last_seen) < 60_000)
        .collect();
    recent.sort_by(|a, b| b.1.last_seen.cmp(&a.1.last_seen));
    recent.truncate(200);
    for (k, f) in recent {
        let (geo_b, host) = describe_remote(geo, &settings, Some(k.ip));
        out.push(ConnView {
            proto: if k.proto == 0 { "TCP" } else { "UDP" }.to_string(),
            family: if k.ip.is_ipv4() { 4 } else { 6 },
            local_addr: f.local_ip.to_string(),
            local_port: f.local_port,
            remote_addr: k.ip.to_string(),
            remote_port: k.port,
            state: "近期".into(),
            pid: k.pid,
            process: clash_conn_process(&procutil::proc_name(k.pid), f.local_port, Some(k.ip), &settings),
            rx: f.rx,
            tx: f.tx,
            rx_rate: f.rx_rate,
            tx_rate: f.tx_rate,
            last_seen: f.last_seen,
            host,
            geo: geo_b,
            lan: geo::is_lan_endpoint(&k.ip, Some(k.port)),
            recent: true,
        });
    }

    out
}

fn clash_conn_process(raw: &str, local_port: u16, remote_ip: Option<IpAddr>, settings: &Settings) -> String {
    if !clash::is_mihomo_proc(raw) {
        return raw.to_string();
    }
    // 内置按来源拆分：访问 mihomo 监听口的局域网远端 IP 即客户端来源，不需要 Clash 插件
    if clash::is_listen_port(local_port) {
        if let Some(ip) = remote_ip {
            if !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast() {
                return clash::split_label(&ip.to_string());
            }
        }
    }
    // 可选插件：借助 Clash 控制 API 的来源映射，把 mihomo 出站连接也尽量归到对应客户端
    if settings.has_plugin(clash::PLUGIN_ID) {
        if let Some(ip) = remote_ip {
            if let Some(src) = clash::guess_source_for_remote(&ip.to_string()) {
                let label = clash::source_label(&src, |_| false);
                return clash::split_label(&label);
            }
        }
    }
    "mihomo-本机".to_string()
}

fn describe_remote(
    geo_store: &mut GeoStore,
    settings: &Settings,
    ip: Option<IpAddr>,
) -> (Option<geo::GeoBrief>, Option<String>) {
    let Some(ip) = ip else {
        return (None, None);
    };
    if ip.is_unspecified() || ip.is_loopback() {
        return (None, None);
    }
    let g = geo_store.lookup(&ip);
    let host = if settings.dns_resolve && !g.private {
        geo::dns_get_or_queue(&ip)
    } else {
        None
    };
    let geo_out = if settings.geoip_enabled || g.private {
        Some(g)
    } else {
        None
    };
    (geo_out, host)
}

// ------------------------- 排行（可按网卡 / Wi-Fi 与时间段筛选） -------------------------

#[derive(Clone, Serialize, Debug, Default)]
pub struct RankRow {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
    pub geo: Option<geo::GeoBrief>,
    pub host: Option<String>,
}

/// 进程 / 远程 IP 排行
/// kind: "proc" | "remote"；range: 5m | 30m | 1h | 3h | 1d | 3d | 7d | 30d
/// iface: 网卡名（空 = 全部）；ssid: Wi-Fi SSID（非空时优先于 iface）
/// net: "all" | "lan" | "wan"（局域网 / 外网）
#[tauri::command]
pub fn get_rank(
    state: State<AppState>,
    kind: String,
    range: String,
    iface: String,
    ssid: String,
    net: String,
) -> Vec<RankRow> {
    rank_rows(&state, kind, range, iface, ssid, net)
}

pub fn rank_rows(
    state: &AppState,
    kind: String,
    range: String,
    iface: String,
    ssid: String,
    net: String,
) -> Vec<RankRow> {
    let settings = state.settings.lock().unwrap().clone();
    let mut inner = state.inner.lock().unwrap();
    let target: u8 = if kind == "remote" { 1 } else { 0 };
    let (skind, scope): (u8, &str) = if !ssid.is_empty() {
        (2, ssid.as_str())
    } else if !iface.is_empty() {
        (1, iface.as_str())
    } else {
        (0, "")
    };

    let mut sums: HashMap<String, util::Split> = HashMap::new();
    let now_s = util::now_secs();
    match range.as_str() {
        "5m" | "30m" | "1h" => {
            let minutes: i64 = match range.as_str() {
                "5m" => 5,
                "30m" => 30,
                _ => 60,
            };
            let cur_min = now_s - now_s.rem_euclid(60);
            let from = cur_min - (minutes - 1) * 60;
            for b in inner.live.min_buckets.iter() {
                if b.minute < from || b.minute > cur_min {
                    continue;
                }
                for (k, v) in &b.kv {
                    if k.0 != skind || k.2 != target {
                        continue;
                    }
                    if skind != 0 && k.1.as_str() != scope {
                        continue;
                    }
                    sums.entry(k.3.clone()).or_default().add(v);
                }
            }
        }
        _ => {
            let hours: i64 = match range.as_str() {
                "3h" => 3,
                "1d" => 24,
                "3d" => 72,
                "7d" => 168,
                "30d" => 720,
                _ => 24,
            };
            let cur_hour = now_s - now_s.rem_euclid(3600);
            let start_hour = cur_hour - (hours - 1) * 3600;
            for ks in inner.store.rank_sums(skind, scope, target, start_hour) {
                let lan_rx = ks.lan_rx.min(ks.rx);
                let lan_tx = ks.lan_tx.min(ks.tx);
                let sp = util::Split {
                    lan: util::Pair {
                        rx: lan_rx,
                        tx: lan_tx,
                    },
                    wan: util::Pair {
                        rx: ks.rx.saturating_sub(lan_rx),
                        tx: ks.tx.saturating_sub(lan_tx),
                    },
                };
                sums.entry(ks.name).or_default().add(&sp);
            }
        }
    }

    let pick = |v: &util::Split| -> util::Pair {
        match net.as_str() {
            "lan" => v.lan,
            "wan" => v.wan,
            _ => v.total(),
        }
    };

    let mut rows: Vec<RankRow> = sums
        .into_iter()
        .map(|(name, v)| (name, pick(&v)))
        .filter(|(_, v)| v.rx > 0 || v.tx > 0)
        .map(|(name, v)| {
            let (geo_b, host) = if target == 1 {
                match name.parse::<IpAddr>() {
                    Ok(ip) => {
                        let g = inner.geo.lookup(&ip);
                        let h = if settings.dns_resolve && !g.private {
                            geo::dns_get_or_queue(&ip)
                        } else {
                            None
                        };
                        let go = if settings.geoip_enabled || g.private {
                            Some(g)
                        } else {
                            None
                        };
                        (go, h)
                    }
                    Err(_) => (None, None),
                }
            } else {
                (None, None)
            };
            RankRow {
                name,
                rx: v.rx,
                tx: v.tx,
                geo: geo_b,
                host,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        (b.rx + b.tx)
            .cmp(&(a.rx + a.tx))
            .then_with(|| a.name.cmp(&b.name))
    });
    rows.truncate(50);
    rows
}

// ------------------------- 历史统计 -------------------------

#[tauri::command]
pub fn get_history(state: State<AppState>, days: u32) -> HistoryData {
    history_data(&state, days)
}

pub fn history_data(state: &AppState, days: u32) -> HistoryData {
    state.inner.lock().unwrap().store.history(days)
}

#[tauri::command]
pub fn get_breakdown(state: State<AppState>, kind: String, days: u32) -> Vec<KeyStat> {
    breakdown_rows(&state, &kind, days)
}

pub fn breakdown_rows(state: &AppState, kind: &str, days: u32) -> Vec<KeyStat> {
    state.inner.lock().unwrap().store.breakdown(kind, days)
}

/// 指定整点小时桶范围 [start_hour, end_hour]（含两端）的流量明细（历史页时段下钻）
#[tauri::command]
pub fn get_period(state: State<AppState>, start_hour: i64, end_hour: i64) -> PeriodData {
    period_data(&state, start_hour, end_hour)
}

pub fn period_data(state: &AppState, start_hour: i64, end_hour: i64) -> PeriodData {
    state.inner.lock().unwrap().store.period(start_hour, end_hour)
}

/// 某个进程在指定时段内访问不同远程 IP 的流量排行
#[tauri::command]
pub fn get_proc_remotes(
    state: State<AppState>,
    process: String,
    start_hour: i64,
    end_hour: i64,
) -> Vec<KeyStat> {
    proc_remotes_rows(&state, &process, start_hour, end_hour)
}

pub fn proc_remotes_rows(
    state: &AppState,
    process: &str,
    start_hour: i64,
    end_hour: i64,
) -> Vec<KeyStat> {
    state
        .inner
        .lock()
        .unwrap()
        .store
        .proc_remotes(process, start_hour, end_hour)
}

/// 插件状态：Clash / Mihomo 控制 API 是否已连接
#[tauri::command]
pub fn get_clash_status() -> clash::ClashStatus {
    clash::status()
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn build_csv(inner: &mut Inner, kind: &str, days: u32) -> Result<(String, Vec<Vec<String>>), String> {
    match kind {
        "daily" => {
            let h = inner.store.history(days);
            let mut rows = Vec::with_capacity(h.days.len());
            for d in &h.days {
                let lan_rx = d.lan_rx.min(d.rx);
                let lan_tx = d.lan_tx.min(d.tx);
                rows.push(vec![
                    d.date.clone(),
                    d.rx.to_string(),
                    d.tx.to_string(),
                    lan_rx.to_string(),
                    lan_tx.to_string(),
                    d.rx.saturating_sub(lan_rx).to_string(),
                    d.tx.saturating_sub(lan_tx).to_string(),
                ]);
            }
            Ok((
                "日期,接收字节,发送字节,局域网接收,局域网发送,外网接收,外网发送".to_string(),
                rows,
            ))
        }
        "iface" | "proc" | "ssid" | "remote" => {
            let stats = inner.store.breakdown(kind, days);
            let header = match kind {
                "iface" => "网卡,接收字节,发送字节,局域网接收,局域网发送,外网接收,外网发送",
                "proc" => "进程,接收字节,发送字节,局域网接收,局域网发送,外网接收,外网发送",
                "ssid" => "Wi-Fi 名称(SSID),接收字节,发送字节,局域网接收,局域网发送,外网接收,外网发送",
                _ => "远程 IP,归属地,接收字节,发送字节,局域网接收,局域网发送,外网接收,外网发送",
            };
            let mut rows = Vec::with_capacity(stats.len());
            for s in &stats {
                let lan_rx = s.lan_rx.min(s.rx);
                let lan_tx = s.lan_tx.min(s.tx);
                let wan_rx = s.rx.saturating_sub(lan_rx);
                let wan_tx = s.tx.saturating_sub(lan_tx);
                if kind == "remote" {
                    let label = s
                        .name
                        .parse::<IpAddr>()
                        .map(|ip| inner.geo.lookup(&ip).label)
                        .unwrap_or_default();
                    rows.push(vec![
                        s.name.clone(),
                        label,
                        s.rx.to_string(),
                        s.tx.to_string(),
                        lan_rx.to_string(),
                        lan_tx.to_string(),
                        wan_rx.to_string(),
                        wan_tx.to_string(),
                    ]);
                } else {
                    rows.push(vec![
                        s.name.clone(),
                        s.rx.to_string(),
                        s.tx.to_string(),
                        lan_rx.to_string(),
                        lan_tx.to_string(),
                        wan_rx.to_string(),
                        wan_tx.to_string(),
                    ]);
                }
            }
            Ok((header.to_string(), rows))
        }
        _ => Err("未知的导出类型".into()),
    }
}

pub fn export_csv_content(state: &AppState, kind: &str, days: u32) -> Result<(String, String), String> {
    let (header, rows) = {
        let mut inner = state.inner.lock().unwrap();
        build_csv(&mut inner, kind, days)?
    };
    let file_name = format!(
        "netpulse-{}-{}-{}d.csv",
        kind,
        chrono::Local::now().format("%Y%m%d-%H%M"),
        days
    );
    let mut text = String::from("\u{feff}");
    text.push_str(&header);
    text.push_str("\r\n");
    for row in &rows {
        text.push_str(
            &row.iter()
                .map(|c| csv_escape(c))
                .collect::<Vec<_>>()
                .join(","),
        );
        text.push_str("\r\n");
    }
    Ok((file_name, text))
}

#[tauri::command]
pub async fn export_csv(
    state: State<'_, AppState>,
    kind: String,
    days: u32,
) -> Result<Option<String>, String> {
    let (file_name, text) = export_csv_content(&state, &kind, days)?;
    let picked = tauri::async_runtime::spawn_blocking(move || {
        rfd::FileDialog::new()
            .set_title("导出 CSV")
            .add_filter("CSV 文件", &["csv"])
            .set_file_name(&file_name)
            .save_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(path) = picked else {
        return Ok(None);
    };
    std::fs::write(&path, text).map_err(|e| format!("写入文件失败：{e}"))?;
    Ok(Some(path.display().to_string()))
}

// ------------------------- GeoIP / 系统 -------------------------

fn geo_status_of(inner: &Inner) -> GeoStatus {
    let (city, asn) = inner.geo.status();
    GeoStatus {
        city,
        asn,
        dir: util::data_dir().join("geoip").display().to_string(),
    }
}

#[tauri::command]
pub fn geoip_status(state: State<AppState>) -> GeoStatus {
    geoip_status_state(&state)
}

pub fn geoip_status_state(state: &AppState) -> GeoStatus {
    geo_status_of(&state.inner.lock().unwrap())
}

pub fn geoip_reload_state(state: &AppState) -> GeoStatus {
    let mut inner = state.inner.lock().unwrap();
    inner.geo.reload();
    geo_status_of(&inner)
}

#[tauri::command]
pub async fn download_geoip(state: State<'_, AppState>) -> Result<GeoStatus, String> {
    let r = tauri::async_runtime::spawn_blocking(|| geo::download_geoip_files())
        .await
        .map_err(|e| e.to_string())?;
    r?;
    let mut inner = state.inner.lock().unwrap();
    inner.geo.reload();
    Ok(geo_status_of(&inner))
}

#[tauri::command]
pub fn open_data_dir() {
    util::open_folder(&util::data_dir().display().to_string());
}

#[tauri::command]
pub fn elevate(app: AppHandle) -> Result<(), String> {
    if util::is_admin() {
        return Ok(());
    }
    if util::try_elevate() {
        app.exit(0);
        Ok(())
    } else {
        Err("已取消提权，或以管理员身份启动失败".into())
    }
}

pub fn kill_process_now(pid: u32) -> Result<(), String> {
    if !procutil::can_kill(pid) {
        return Err("不能结束系统进程或 NetPulse 自身".into());
    }
    procutil::kill_pid(pid)
}

#[tauri::command]
pub async fn kill_process(pid: u32, name: String) -> Result<bool, String> {
    if !procutil::can_kill(pid) {
        return Err("不能结束系统进程或 NetPulse 自身".into());
    }
    let ok = tauri::async_runtime::spawn_blocking(move || {
        let text = format!(
            "确定要结束进程「{}」（PID {}）吗？\n该进程未保存的数据可能会丢失。",
            name, pid
        );
        procutil::confirm_yes_no("NetPulse · 结束进程", &text)
    })
    .await
    .map_err(|e| e.to_string())?;
    if !ok {
        return Ok(false);
    }
    tauri::async_runtime::spawn_blocking(move || procutil::kill_pid(pid))
        .await
        .map_err(|e| e.to_string())??;
    Ok(true)
}

// ------------------------- 应用内更新 -------------------------

#[tauri::command]
pub fn update_status() -> crate::update::UpdateStatus {
    crate::update::status()
}

#[tauri::command]
pub async fn update_check(state: State<'_, AppState>) -> Result<crate::update::UpdateStatus, String> {
    let prefix = state.settings.lock().unwrap().update_accelerator.clone();
    tauri::async_runtime::spawn_blocking(move || crate::update::check_update(&prefix))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn update_download(state: State<AppState>) -> Result<crate::update::UpdateStatus, String> {
    let prefix = state.settings.lock().unwrap().update_accelerator.clone();
    crate::update::start_download(prefix)
}

#[tauri::command]
pub fn update_install(app: AppHandle) -> Result<(), String> {
    crate::update::start_install()?;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(900));
        app.exit(0);
    });
    Ok(())
}

/// 提供给前端调试：未使用的 Ipv4Addr 引用保持导入整洁
#[allow(dead_code)]
fn _unused() -> IpAddr {
    IpAddr::V4(Ipv4Addr::UNSPECIFIED)
}