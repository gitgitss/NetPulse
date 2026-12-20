use crate::clash;
use crate::config::{self, Settings};
use crate::etw::{self, EtwSession, FlowKey};
use crate::geo::{self, GeoBrief, GeoStore};
use crate::net::{self, WifiInfo};
use crate::procutil;
use crate::store::{RankKey, Store};
use crate::util::{self, data_dir, Pair, Split};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Serialize, Debug, Default)]
pub struct IfaceView {
    pub index: u32,
    pub name: String,
    pub description: String,
    /// wifi | ethernet | virtual | other
    pub kind: String,
    pub oper_up: bool,
    pub hardware: bool,
    /// 在用：已连接且有 IP / 已连 Wi-Fi
    pub up: bool,
    pub ips: Vec<String>,
    pub mac: String,
    /// 网卡计数总速率（GetIfTable2 差分，含全部流量；受限模式下用于全局速率）
    pub rx_rate: u64,
    pub tx_rate: u64,
    /// 按目的地址归类的实时速率（仅 ETW 可用时有效）
    pub lan_rx_rate: u64,
    pub lan_tx_rate: u64,
    pub wan_rx_rate: u64,
    pub wan_tx_rate: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_link_bps: u64,
    pub tx_link_bps: u64,
    pub wifi: Option<WifiInfo>,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct ProcView {
    pub pid: u32,
    pub name: String,
    /// 实时速率（lan / wan）
    pub rate: Split,
    /// 启动以来累计（lan / wan）
    pub total: Split,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct RemoteView {
    pub ip: String,
    pub rx_rate: u64,
    pub tx_rate: u64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub lan: bool,
    pub geo: Option<GeoBrief>,
    pub host: Option<String>,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct Snapshot {
    pub ts_ms: u64,
    pub admin: bool,
    pub etw_active: bool,
    pub etw_error: Option<String>,
    pub refresh_ms: u64,
    /// 实时速率（lan / wan，字节/秒）
    pub rate: Split,
    /// 启动以来累计（ETW）
    pub cum: Split,
    pub session: Split,
    pub today: Split,
    pub ifaces: Vec<IfaceView>,
    pub procs: Vec<ProcView>,
    pub remotes: Vec<RemoteView>,
}

#[derive(Clone, Serialize, Debug)]
pub struct MetaInfo {
    pub admin: bool,
    pub etw_active: bool,
    pub etw_error: Option<String>,
    pub data_dir: String,
    pub version: String,
    pub accent: String,
    pub mica: bool,
    /// 本机检测到的显示适配器名称
    pub gpus: Vec<String>,
    /// 本次启动实际使用的硬件加速开关（用于设置页判断是否需要重启）
    pub effective_hw_accel: bool,
    /// 本次启动实际使用的渲染 GPU 偏好
    pub effective_render_gpu: String,
}

#[derive(Clone, Serialize, Debug)]
pub struct GeoStatus {
    pub city: bool,
    pub asn: bool,
    pub dir: String,
}

#[derive(Clone, Serialize, Debug)]
pub struct ConnView {
    pub proto: String,
    pub family: u8,
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: String,
    pub remote_port: u16,
    pub state: String,
    pub pid: u32,
    pub process: String,
    pub rx: u64,
    pub tx: u64,
    pub rx_rate: u64,
    pub tx_rate: u64,
    pub last_seen: u64,
    pub host: Option<String>,
    pub geo: Option<GeoBrief>,
    /// 远端是否属于局域网（私有地址 / 同前缀 IPv6 / 回环）
    pub lan: bool,
    /// 来自 ETW 的近期流量（系统连接表中没有对应行）
    pub recent: bool,
}

#[derive(Clone)]
pub struct LiveFlow {
    pub local_ip: IpAddr,
    pub local_port: u16,
    pub rx: u64,
    pub tx: u64,
    pub rx_rate: u64,
    pub tx_rate: u64,
    pub first_seen: u64,
    pub last_seen: u64,
}

#[derive(Default)]
struct Pending {
    hour: i64,
    ticks: u32,
    total: Split,
    iface: HashMap<String, Split>,
    proc: HashMap<String, Split>,
    ssid: HashMap<String, Split>,
    remote: HashMap<IpAddr, Split>,
    rank: HashMap<RankKey, Split>,
}

/// 一分钟桶：保存「维度 × 进程/IP」聚合（含局域网/外网拆分），供 5m / 30m / 1h 的滚动窗口使用
#[derive(Default)]
pub struct RankBucket {
    pub minute: i64,
    pub kv: HashMap<RankKey, Split>,
}

pub struct Live {
    prev_iface: HashMap<u32, (u64, u64)>,
    last_tick_ms: u64,
    last_publish_ms: u64,
    last_emit_ms: u64,
    session: Split,
    today: Split,
    today_date: String,
    pending: Pending,
    pub live_flows: HashMap<FlowKey, LiveFlow>,
    pub min_buckets: VecDeque<RankBucket>,
    /// 插件拆分后的 mihomo-* 累计流量（启动以来）
    mihomo_cum: HashMap<String, Split>,
    tick_count: u64,
    etw: Option<EtwSession>,
    etw_error: Option<String>,
    etw_retry_at: u64,
    admin: bool,
}

impl Live {
    pub fn etw_active(&self) -> bool {
        self.etw.is_some()
    }
    pub fn etw_error_msg(&self) -> Option<String> {
        self.etw_error.clone()
    }
}

pub struct Inner {
    pub store: Store,
    pub geo: GeoStore,
    pub latest: Option<Snapshot>,
    pub live: Live,
}

pub struct AppState {
    pub settings: Mutex<Settings>,
    pub inner: Mutex<Inner>,
    pub meta: Mutex<MetaInfo>,
    /// 主窗口是否处于最小化 / 隐藏到托盘的后台状态
    pub ui_hidden: AtomicBool,
    /// 进入后台状态的时刻（毫秒时间戳；0 = 当前不在后台）
    pub hidden_since_ms: AtomicU64,
    /// WebView2 是否已因后台省内存而被挂起
    pub webview_suspended: AtomicBool,
    /// 是否正在正常退出（close_to_tray=false 关闭窗口时为 true，允许无窗口时退出事件循环）
    pub exiting: AtomicBool,
}

impl AppState {
    pub fn new(settings: Settings) -> AppState {
        // 可选插件：只有启用了 Clash / Mihomo 目标归因插件时才启动控制 API 轮询线程
        if settings.has_plugin(clash::PLUGIN_ID) {
            clash::start_poller();
        }
        // 先按当前网卡设置 IPv6 /64 前缀，供 Store::open 回填旧数据时判断同网段 IPv6 邻居
        {
            let raws = unsafe { net::list_ifaces_raw() };
            let mut prefixes: Vec<u64> = Vec::new();
            let mut local_ips: Vec<IpAddr> = Vec::new();
            for r in &raws {
                for ip in &r.ips {
                    if let Ok(addr) = ip.parse::<IpAddr>() {
                        if !local_ips.contains(&addr) {
                            local_ips.push(addr);
                        }
                        if let IpAddr::V6(v) = addr {
                            if !geo::is_private(&addr) && v.segments()[0] != 0 {
                                let pfx = geo::v6_prefix64(&v);
                                if !prefixes.contains(&pfx) {
                                    prefixes.push(pfx);
                                }
                            }
                        }
                    }
                }
            }
            geo::set_lan_v6_prefixes(prefixes);
            etw::set_local_ips(local_ips);
        }
        geo::set_lan_rules(&settings.lan_rules);
        let db_path = data_dir().join("traffic.db");
        let store = Store::open(&db_path).unwrap_or_else(|e| {
            eprintln!("NetPulse: {e}，改用内存数据库");
            Store::open(std::path::Path::new(":memory:")).expect("内存数据库初始化失败")
        });
        let admin = util::is_admin();
        let today = store.today_total();
        let effective_hw_accel = settings.hw_accel;
        let effective_render_gpu = settings.render_gpu.clone();
        let mut live = Live {
            prev_iface: HashMap::new(),
            last_tick_ms: 0,
            last_publish_ms: 0,
            last_emit_ms: 0,
            session: Split::default(),
            today,
            today_date: chrono_now_date(),
            pending: Pending::default(),
            live_flows: HashMap::new(),
            min_buckets: VecDeque::new(),
            mihomo_cum: HashMap::new(),
            tick_count: 0,
            etw: None,
            etw_error: None,
            etw_retry_at: 0,
            admin,
        };
        if admin {
            match EtwSession::start() {
                Ok(s) => live.etw = Some(s),
                Err(e) => live.etw_error = Some(e),
            }
        } else {
            live.etw_error = Some("未以管理员身份运行，ETW 进程流量采集未启用".into());
        }
        let meta = MetaInfo {
            admin,
            etw_active: live.etw.is_some(),
            etw_error: live.etw_error.clone(),
            data_dir: data_dir().display().to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            accent: util::read_accent(),
            mica: false,
            gpus: util::list_gpus(),
            effective_hw_accel,
            effective_render_gpu,
        };
        AppState {
            settings: Mutex::new(settings),
            inner: Mutex::new(Inner {
                store,
                geo: GeoStore::new(),
                latest: None,
                live,
            }),
            meta: Mutex::new(meta),
            ui_hidden: AtomicBool::new(false),
            hidden_since_ms: AtomicU64::new(0),
            webview_suspended: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
        }
    }
}

fn chrono_now_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn bump_split<K: std::hash::Hash + Eq>(map: &mut HashMap<K, Split>, k: K, lan: bool, rx: u64, tx: u64) {
    let e = map.entry(k).or_default();
    e.add_side(lan, rx, tx);
}

fn add_split<K: std::hash::Hash + Eq>(map: &mut HashMap<K, Split>, k: K, s: &Split) {
    map.entry(k).or_default().add(s);
}

fn rank_key(skind: u8, scope: &str, target: u8, name: &str) -> RankKey {
    (skind, scope.to_string(), target, name.to_string())
}

fn bump_rank(
    map: &mut HashMap<RankKey, Split>,
    skind: u8,
    scope: &str,
    target: u8,
    name: &str,
    lan: bool,
    rx: u64,
    tx: u64,
) {
    let e = map.entry(rank_key(skind, scope, target, name)).or_default();
    e.add_side(lan, rx, tx);
}

fn add_rank_split(map: &mut HashMap<RankKey, Split>, skind: u8, scope: &str, target: u8, name: &str, s: &Split) {
    map.entry(rank_key(skind, scope, target, name)).or_default().add(s);
}

fn add_pair(map: &mut HashMap<String, Pair>, k: &str, rx: u64, tx: u64) {
    let e = map.entry(k.to_string()).or_default();
    e.rx = e.rx.saturating_add(rx);
    e.tx = e.tx.saturating_add(tx);
}

/// 按 num / den 比例向下取整缩放（用 u128 防溢出）
fn scale_floor(v: u64, num: u64, den: u64) -> u64 {
    if den == 0 || num == 0 || v == 0 {
        return 0;
    }
    ((v as u128 * num as u128) / den as u128) as u64
}

/// 把一条拆分进程记录计入 总 / 进程 / 排行 / 分钟桶
fn add_split_global(
    p: &mut Pending,
    mb: &mut RankBucket,
    label: &str,
    sp: &Split,
) {
    add_split(&mut p.proc, label.to_string(), sp);
    add_rank_split(&mut p.rank, 0, "", 0, label, sp);
    add_rank_split(&mut mb.kv, 0, "", 0, label, sp);
}

/// mihomo 拆分标签：除全局进程排行外，同时记到当前网卡 / Wi-Fi 维度
fn add_mihomo_dims(
    p: &mut Pending,
    mb: &mut RankBucket,
    label: &str,
    sp: &Split,
    ifname: &str,
    ss: Option<&str>,
) {
    add_split_global(p, mb, label, sp);
    add_rank_split(&mut p.rank, 1, ifname, 0, label, sp);
    add_rank_split(&mut mb.kv, 1, ifname, 0, label, sp);
    if let Some(s) = ss {
        add_rank_split(&mut p.rank, 2, s, 0, label, sp);
        add_rank_split(&mut mb.kv, 2, s, 0, label, sp);
    }
}

/// 把 mihomo 的外网拆分结果按 ETW 外网在各网卡 / Wi-Fi 上的占比分摊到 skind=1/2，
/// 保证网卡 / Wi-Fi 筛选时进程排行口径一致。
fn distribute_mihomo_wan(
    p: &mut Pending,
    mb: &mut RankBucket,
    mihomo_tick: &mut HashMap<String, Split>,
    label: &str,
    pair: Pair,
    wan_iface: &HashMap<String, Pair>,
    wan_ssid: &HashMap<String, Pair>,
    etw_wan: Pair,
) {
    if pair.rx == 0 && pair.tx == 0 {
        return;
    }
    let sp = Split {
        wan: pair,
        lan: Pair::default(),
    };
    add_split(mihomo_tick, label.to_string(), &sp);
    add_split_global(p, mb, label, &sp);
    for (ifn, ipair) in wan_iface {
        let rx = scale_floor(pair.rx, ipair.rx, etw_wan.rx);
        let tx = scale_floor(pair.tx, ipair.tx, etw_wan.tx);
        if rx == 0 && tx == 0 {
            continue;
        }
        let isp = Split {
            wan: Pair { rx, tx },
            lan: Pair::default(),
        };
        add_rank_split(&mut p.rank, 1, ifn, 0, label, &isp);
        add_rank_split(&mut mb.kv, 1, ifn, 0, label, &isp);
    }
    for (ssn, spair) in wan_ssid {
        let rx = scale_floor(pair.rx, spair.rx, etw_wan.rx);
        let tx = scale_floor(pair.tx, spair.tx, etw_wan.tx);
        if rx == 0 && tx == 0 {
            continue;
        }
        let isp = Split {
            wan: Pair { rx, tx },
            lan: Pair::default(),
        };
        add_rank_split(&mut p.rank, 2, ssn, 0, label, &isp);
        add_rank_split(&mut mb.kv, 2, ssn, 0, label, &isp);
    }
}

fn rate_of(p: &Pair, dt: f64) -> Pair {
    Pair {
        rx: (p.rx as f64 / dt).round() as u64,
        tx: (p.tx as f64 / dt).round() as u64,
    }
}

fn rate_split(s: &Split, dt: f64) -> Split {
    Split {
        lan: rate_of(&s.lan, dt),
        wan: rate_of(&s.wan, dt),
    }
}

fn iface_kind_rank(k: &str) -> u8 {
    match k {
        "wifi" => 0,
        "ethernet" => 1,
        "virtual" => 2,
        _ => 3,
    }
}

fn flush_pending(store: &mut Store, p: &mut Pending) {
    if p.hour != 0 {
        if let Err(e) = store.flush_hourly(p.hour, &p.total, &p.iface, &p.proc, &p.ssid, &p.remote, &p.rank) {
            eprintln!("NetPulse: 写入小时聚合失败：{e}");
        }
    }
    p.total = Split::default();
    p.iface.clear();
    p.proc.clear();
    p.ssid.clear();
    p.remote.clear();
    p.rank.clear();
    p.ticks = 0;
}

/// 核心采样 tick：刷新网卡/Wi-Fi、读取 ETW 增量、写入聚合、生成快照并按配置节流发布
pub fn tick(app: Option<&AppHandle>, state: &AppState) {
    let settings = state.settings.lock().unwrap().clone();
    if settings.has_plugin(clash::PLUGIN_ID) {
        clash::start_poller();
    }
    let mihomo_excluded = settings
        .excluded_processes
        .iter()
        .any(|e| clash::is_mihomo_proc(e));
    let clash_plugin = settings.has_plugin(clash::PLUGIN_ID) && !mihomo_excluded;
    let clash_rows = if clash_plugin {
        clash::take_pending()
    } else {
        clash::clear_pending();
        Vec::new()
    };
    let mut inner_guard = state.inner.lock().unwrap();
    let Inner {
        store,
        geo,
        latest,
        live,
    } = &mut *inner_guard;

    let now = util::now_ms();
    let dt_ms = if live.last_tick_ms == 0 {
        500
    } else {
        now.saturating_sub(live.last_tick_ms).max(1)
    };
    live.last_tick_ms = now;
    let dt = dt_ms as f64 / 1000.0;
    live.tick_count += 1;

    // ---- ETW 会话健康检查 / 重试 ----
    if live.etw.is_some() && !etw::is_alive() {
        if let Some(mut s) = live.etw.take() {
            s.stop();
        }
        live.etw_error = Some("ETW 会话已停止，稍后自动重试".into());
        live.etw_retry_at = now + 5000;
    }
    if live.etw.is_none() && live.admin && now >= live.etw_retry_at {
        match EtwSession::start() {
            Ok(s) => {
                live.etw = Some(s);
                live.etw_error = None;
            }
            Err(e) => {
                live.etw_error = Some(e);
                live.etw_retry_at = now + 15_000;
            }
        }
    }

    // ---- 网卡 + Wi-Fi ----
    let raws = unsafe { net::list_ifaces_raw() };
    let mut ifaces_view: Vec<IfaceView> = Vec::with_capacity(raws.len());
    let mut ip2iface: HashMap<IpAddr, String> = HashMap::new();
    let mut iface_ssid: HashMap<String, String> = HashMap::new();
    let mut v6_prefixes: Vec<u64> = Vec::new();
    for r in &raws {
        let (prev_rx, prev_tx) = live
            .prev_iface
            .get(&r.index)
            .copied()
            .unwrap_or((r.rx_bytes, r.tx_bytes));
        let (drx, dtx) = if r.rx_bytes >= prev_rx && r.tx_bytes >= prev_tx {
            (r.rx_bytes - prev_rx, r.tx_bytes - prev_tx)
        } else {
            (0, 0) // 计数器回绕 / 网卡重置
        };
        live.prev_iface.insert(r.index, (r.rx_bytes, r.tx_bytes));
        let rx_rate = (drx as f64 / dt).round() as u64;
        let tx_rate = (dtx as f64 / dt).round() as u64;
        let has_ssid = r.wifi.as_ref().map(|w| !w.ssid.is_empty()).unwrap_or(false);
        let up = r.oper_up && (!r.ips.is_empty() || has_ssid);
        for ip in &r.ips {
            if let Ok(addr) = ip.parse::<IpAddr>() {
                ip2iface.insert(addr, r.name.clone());
            }
        }
        if let Some(w) = &r.wifi {
            if !w.ssid.is_empty() {
                iface_ssid.insert(r.name.clone(), w.ssid.clone());
            }
        }
        // 本机公网 IPv6 /64 前缀（用于判断同网段 IPv6 邻居是否属于局域网）
        for ip in &r.ips {
            if let Ok(addr) = ip.parse::<IpAddr>() {
                if let IpAddr::V6(v) = addr {
                    if !geo::is_private(&addr) && v.segments()[0] != 0 {
                        let pfx = geo::v6_prefix64(&v);
                        if !v6_prefixes.contains(&pfx) {
                            v6_prefixes.push(pfx);
                        }
                    }
                }
            }
        }
        ifaces_view.push(IfaceView {
            index: r.index,
            name: r.name.clone(),
            description: r.description.clone(),
            kind: r.kind.clone(),
            oper_up: r.oper_up,
            hardware: r.hardware,
            up,
            ips: r.ips.clone(),
            mac: r.mac.clone(),
            rx_rate,
            tx_rate,
            lan_rx_rate: 0,
            lan_tx_rate: 0,
            wan_rx_rate: 0,
            wan_tx_rate: 0,
            rx_bytes: r.rx_bytes,
            tx_bytes: r.tx_bytes,
            rx_link_bps: r.rx_link_bps,
            tx_link_bps: r.tx_link_bps,
            wifi: r.wifi.clone(),
        });
    }
    {
        let idxs: std::collections::HashSet<u32> = raws.iter().map(|r| r.index).collect();
        live.prev_iface.retain(|k, _| idxs.contains(k));
    }
    ifaces_view.sort_by(|a, b| {
        (!a.up, iface_kind_rank(&a.kind), a.index).cmp(&(!b.up, iface_kind_rank(&b.kind), b.index))
    });
    geo::set_lan_v6_prefixes(v6_prefixes);
    etw::set_local_ips(ip2iface.keys().copied().collect());

    // ---- ETW 增量 ----
    let delta = etw::take_delta();
    let etw_active = live.etw.is_some();
    let cum_total = etw::cum_total();
    let cum_remote = if etw_active {
        etw::cum_remote_snapshot()
    } else {
        HashMap::new()
    };

    // 全局速率与总量：有 ETW 时用 ETW 总量（已排除本机回环），并拆分为局域网 / 外网；
    // 受限模式（无 ETW）退化为活跃物理网卡计数差之和，无法按目的地址区分，统一计入外网
    let (rate, total_delta): (Split, Split) = if etw_active {
        (rate_split(&delta.total, dt), delta.total)
    } else {
        let is_phys = |k: &str| k == "wifi" || k == "ethernet";
        let mut rx: u64 = ifaces_view
            .iter()
            .filter(|i| i.up && is_phys(&i.kind))
            .map(|i| i.rx_rate)
            .sum();
        let mut tx: u64 = ifaces_view
            .iter()
            .filter(|i| i.up && is_phys(&i.kind))
            .map(|i| i.tx_rate)
            .sum();
        if rx == 0 && tx == 0 {
            rx = ifaces_view
                .iter()
                .filter(|i| i.up && i.kind != "virtual")
                .map(|i| i.rx_rate)
                .sum();
            tx = ifaces_view
                .iter()
                .filter(|i| i.up && i.kind != "virtual")
                .map(|i| i.tx_rate)
                .sum();
        }
        let bytes = Split {
            lan: Pair::default(),
            wan: Pair {
                rx: (rx as f64 * dt).round() as u64,
                tx: (tx as f64 * dt).round() as u64,
            },
        };
        (
            Split {
                lan: Pair::default(),
                wan: Pair { rx, tx },
            },
            bytes,
        )
    };

    // 网卡级局域网 / 外网实时速率（ETW 按本端 IP 归属到网卡）
    if etw_active {
        let mut per_iface: HashMap<String, Split> = HashMap::new();
        for (lip, sp) in &delta.local {
            let name = ip2iface
                .get(lip)
                .map(|s| s.as_str())
                .unwrap_or("未知网卡");
            add_split(&mut per_iface, name.to_string(), sp);
        }
        for iv in &mut ifaces_view {
            if let Some(sp) = per_iface.get(&iv.name) {
                let r = rate_split(sp, dt);
                iv.lan_rx_rate = r.lan.rx;
                iv.lan_tx_rate = r.lan.tx;
                iv.wan_rx_rate = r.wan.rx;
                iv.wan_tx_rate = r.wan.tx;
            }
        }
    }

    // 每小时桶
    let hour = {
        let secs = (now / 1000) as i64;
        secs - secs.rem_euclid(3600)
    };
    if live.pending.hour != hour {
        if live.pending.hour != 0 {
            flush_pending(store, &mut live.pending);
        }
        live.pending.hour = hour;
    }
    let date_str = chrono_now_date();
    if live.today_date != date_str {
        live.today_date = date_str;
        live.today = Split::default();
    }

    live.session.add(&total_delta);
    live.today.add(&total_delta);

    // 活流速率清零后按本 tick 增量重算
    for f in live.live_flows.values_mut() {
        f.rx_rate = 0;
        f.tx_rate = 0;
    }
    for (key, fv) in &delta.flow {
        let lf = live.live_flows.entry(*key).or_insert_with(|| LiveFlow {
            local_ip: fv.local_ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
            local_port: fv.local_port,
            rx: 0,
            tx: 0,
            rx_rate: 0,
            tx_rate: 0,
            first_seen: fv.first_seen,
            last_seen: fv.last_seen,
        });
        lf.rx = lf.rx.saturating_add(fv.rx);
        lf.tx = lf.tx.saturating_add(fv.tx);
        lf.rx_rate = lf.rx_rate.saturating_add((fv.rx as f64 / dt).round() as u64);
        lf.tx_rate = lf.tx_rate.saturating_add((fv.tx as f64 / dt).round() as u64);
        lf.last_seen = fv.last_seen;
    }

    // 分钟桶（近 60 分钟滚动排行）
    let cur_minute = {
        let secs = (now / 1000) as i64;
        secs - secs.rem_euclid(60)
    };
    if live.min_buckets.back().map(|b| b.minute) != Some(cur_minute) {
        live.min_buckets.push_back(RankBucket {
            minute: cur_minute,
            ..Default::default()
        });
    }
    while live
        .min_buckets
        .front()
        .map(|b| b.minute < cur_minute - 59 * 60)
        .unwrap_or(false)
    {
        live.min_buckets.pop_front();
    }

    // mihomo 按来源拆分本 tick 的流量（内置能力，无需插件）：
    // - 局域网入站（监听端口）的远端 IP 即来源客户端，直接归 mihomo-<客户端IP>
    // - 外网流量用这些客户端的入站流量估算各自占比，其余归 mihomo-本机
    // - 安装 Clash 归因插件且 API 可用时，外网来源比例改由 Clash API 精确提供
    let mut mihomo_tick: HashMap<String, Split> = HashMap::new();
    let mut mihomo_accounted: HashMap<u32, Split> = HashMap::new();
    let mut mihomo_client_lan: HashMap<IpAddr, Pair> = HashMap::new();
    let mut mihomo_wan_by_iface: HashMap<String, Pair> = HashMap::new();
    let mut mihomo_wan_by_ssid: HashMap<String, Pair> = HashMap::new();

    // 写入内存聚合
    {
        let p = &mut live.pending;
        let mb = live.min_buckets.back_mut().expect("分钟桶");
        p.total.add(&total_delta);
        // 受限模式：没有 ETW 逐流事件，按网卡计数差值记入物理网卡 / SSID 维度
        if !etw_active {
            for iv in &ifaces_view {
                if !iv.up || !(iv.kind == "wifi" || iv.kind == "ethernet") {
                    continue;
                }
                let d = Pair {
                    rx: (iv.rx_rate as f64 * dt).round() as u64,
                    tx: (iv.tx_rate as f64 * dt).round() as u64,
                };
                if d.rx == 0 && d.tx == 0 {
                    continue;
                }
                // 受限模式无法区分局域网/外网，统一计入外网
                bump_split(&mut p.iface, iv.name.clone(), false, d.rx, d.tx);
                if let Some(ssid) = iface_ssid.get(&iv.name) {
                    bump_split(&mut p.ssid, ssid.clone(), false, d.rx, d.tx);
                }
            }
        }
        for (lip, d) in &delta.local {
            let name = ip2iface
                .get(lip)
                .map(|s| s.as_str())
                .unwrap_or("未知网卡");
            add_split(&mut p.iface, name.to_string(), d);
            if let Some(ssid) = iface_ssid.get(name) {
                add_split(&mut p.ssid, ssid.clone(), d);
            }
        }
        for (pid, d) in &delta.proc {
            let Some(name) = procutil::proc_name_opt(*pid) else {
                continue;
            };
            if settings.is_excluded(&name) {
                continue;
            }
            // mihomo 的进程流量延后到逐流步骤按来源拆分（内置行为，不依赖插件）
            if clash::is_mihomo_proc(&name) {
                continue;
            }
            add_split(&mut p.proc, name.clone(), d);
            add_rank_split(&mut p.rank, 0, "", 0, &name, d);
            add_rank_split(&mut mb.kv, 0, "", 0, &name, d);
        }
        // 逐流事件：远程 IP / 网卡 / Wi-Fi 维度，以及「进程 × 远程 IP」明细
        for (key, fv) in &delta.flow {
            if fv.rx == 0 && fv.tx == 0 {
                continue;
            }
            let lan = geo::is_lan_endpoint(&key.ip, Some(key.port));
            let ip_s = key.ip.to_string();
            bump_split(&mut p.remote, key.ip, lan, fv.rx, fv.tx);
            bump_rank(&mut p.rank, 0, "", 1, &ip_s, lan, fv.rx, fv.tx);
            bump_rank(&mut mb.kv, 0, "", 1, &ip_s, lan, fv.rx, fv.tx);
            let lip = fv.local_ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
            let ifname = ip2iface.get(&lip).map(|s| s.as_str()).unwrap_or("未知网卡");
            let ss = iface_ssid.get(ifname).map(|s| s.as_str());
            bump_rank(&mut p.rank, 1, ifname, 1, &ip_s, lan, fv.rx, fv.tx);
            bump_rank(&mut mb.kv, 1, ifname, 1, &ip_s, lan, fv.rx, fv.tx);
            if let Some(s) = ss {
                bump_rank(&mut p.rank, 2, s, 1, &ip_s, lan, fv.rx, fv.tx);
                bump_rank(&mut mb.kv, 2, s, 1, &ip_s, lan, fv.rx, fv.tx);
            }
            if let Some(name) = procutil::proc_name_opt(key.pid) {
                if !settings.is_excluded(&name) {
                    if clash::is_mihomo_proc(&name) {
                        // 原始 ETW 字节（用于和 delta.proc 对账）
                        let flow_sp = Split {
                            lan: if lan { Pair { rx: fv.rx, tx: fv.tx } } else { Pair::default() },
                            wan: if lan { Pair::default() } else { Pair { rx: fv.rx, tx: fv.tx } },
                        };
                        mihomo_accounted.entry(key.pid).or_default().add(&flow_sp);
                        if lan {
                            let remote_is_local = ip2iface.contains_key(&key.ip) || key.ip.is_loopback();
                            let client_inbound = clash::is_listen_port(fv.local_port) && !remote_is_local;
                            if client_inbound {
                                // 局域网客户端 → mihomo 监听口：远端 IP 即来源客户端。
                                // 从客户端视角换算收发方向：主机 tx 是客户端下载，主机 rx 是客户端上传。
                                let label = clash::split_label(&key.ip.to_string());
                                let cp = Pair { rx: fv.tx, tx: fv.rx };
                                let lan_sp = Split {
                                    lan: cp,
                                    wan: Pair::default(),
                                };
                                add_mihomo_dims(p, mb, &label, &lan_sp, ifname, ss);
                                let e = mihomo_client_lan.entry(key.ip).or_default();
                                e.rx = e.rx.saturating_add(cp.rx);
                                e.tx = e.tx.saturating_add(cp.tx);
                            } else {
                                // mihomo 本机访问局域网目标的直连流量
                                let lan_sp = Split {
                                    lan: Pair { rx: fv.rx, tx: fv.tx },
                                    wan: Pair::default(),
                                };
                                add_mihomo_dims(p, mb, "mihomo-本机", &lan_sp, ifname, ss);
                            }
                        } else {
                            // 外网侧：先记录 mihomo 各网卡 / Wi-Fi 的 ETW 字节，稍后按来源拆分
                            add_pair(&mut mihomo_wan_by_iface, ifname, fv.rx, fv.tx);
                            if let Some(s) = ss {
                                add_pair(&mut mihomo_wan_by_ssid, s, fv.rx, fv.tx);
                            }
                        }
                        continue;
                    }
                    bump_rank(&mut p.rank, 1, ifname, 0, &name, lan, fv.rx, fv.tx);
                    bump_rank(&mut mb.kv, 1, ifname, 0, &name, lan, fv.rx, fv.tx);
                    if let Some(s) = ss {
                        bump_rank(&mut p.rank, 2, s, 0, &name, lan, fv.rx, fv.tx);
                        bump_rank(&mut mb.kv, 2, s, 0, &name, lan, fv.rx, fv.tx);
                    }
                    bump_rank(&mut p.rank, 3, &name, 1, &ip_s, lan, fv.rx, fv.tx);
                    bump_rank(&mut mb.kv, 3, &name, 1, &ip_s, lan, fv.rx, fv.tx);
                }
            }
        }
        // ETW 里没有逐流明细的 mihomo 残余（如广播 / 不可追踪远端）归入本机
        for (pid, d) in &delta.proc {
            let Some(name) = procutil::proc_name_opt(*pid) else {
                continue;
            };
            if settings.is_excluded(&name) || !clash::is_mihomo_proc(&name) {
                continue;
            }
            let acc = mihomo_accounted.get(pid).copied().unwrap_or_default();
            let res = Split {
                lan: Pair {
                    rx: d.lan.rx.saturating_sub(acc.lan.rx),
                    tx: d.lan.tx.saturating_sub(acc.lan.tx),
                },
                wan: Pair {
                    rx: d.wan.rx.saturating_sub(acc.wan.rx),
                    tx: d.wan.tx.saturating_sub(acc.wan.tx),
                },
            };
            if !res.is_zero() {
                add_split(&mut mihomo_tick, "mihomo-本机".to_string(), &res);
                add_split_global(p, mb, "mihomo-本机", &res);
            }
        }

        let mut etw_wan = Pair::default();
        for pair in mihomo_wan_by_iface.values() {
            etw_wan.add(pair);
        }
        if etw_wan.total() > 0 {
            let mut used_api = false;
            if clash_plugin && !clash_rows.is_empty() {
                // 可选插件：Clash API 差分按来源归并（局域网目标连接已由 ETW 局域网侧统计，避免重复）
                let mut api_src: HashMap<String, Pair> = HashMap::new();
                let mut api_src_target: HashMap<(String, String), Pair> = HashMap::new();
                let mut api_total = Pair::default();
                for row in &clash_rows {
                    if row.lan {
                        continue;
                    }
                    let src = clash::source_label(&row.source, |ip| ip2iface.contains_key(ip));
                    let label = clash::split_label(&src);
                    let e = api_src.entry(label.clone()).or_default();
                    e.rx = e.rx.saturating_add(row.rx);
                    e.tx = e.tx.saturating_add(row.tx);
                    let e = api_src_target
                        .entry((label, row.target.clone()))
                        .or_default();
                    e.rx = e.rx.saturating_add(row.rx);
                    e.tx = e.tx.saturating_add(row.tx);
                    api_total.rx = api_total.rx.saturating_add(row.rx);
                    api_total.tx = api_total.tx.saturating_add(row.tx);
                }
                if api_total.total() > 0 {
                    used_api = true;
                    // 以 ETW 外网字节数为准，按 Clash API 的来源比例拆分；差额归本机，保持进程合计与全局一致
                    let mut assigned: HashMap<String, Pair> = HashMap::new();
                    let mut sum_rx = 0u64;
                    let mut sum_tx = 0u64;
                    for (label, pair) in &api_src {
                        let rx = scale_floor(pair.rx, etw_wan.rx, api_total.rx);
                        let tx = scale_floor(pair.tx, etw_wan.tx, api_total.tx);
                        sum_rx = sum_rx.saturating_add(rx);
                        sum_tx = sum_tx.saturating_add(tx);
                        assigned.insert(label.clone(), Pair { rx, tx });
                    }
                    let rem_rx = etw_wan.rx.saturating_sub(sum_rx);
                    let rem_tx = etw_wan.tx.saturating_sub(sum_tx);
                    if rem_rx > 0 || rem_tx > 0 {
                        let e = assigned.entry("mihomo-本机".to_string()).or_default();
                        e.rx = e.rx.saturating_add(rem_rx);
                        e.tx = e.tx.saturating_add(rem_tx);
                    }
                    for (label, pair) in &assigned {
                        distribute_mihomo_wan(
                            p,
                            mb,
                            &mut mihomo_tick,
                            label,
                            *pair,
                            &mihomo_wan_by_iface,
                            &mihomo_wan_by_ssid,
                            etw_wan,
                        );
                    }
                    // 「按进程 → 远程 IP / 域名」：使用 Clash API 的真实目标；同样缩放到 ETW 字节口径
                    for ((label, target), pair) in &api_src_target {
                        let rx = scale_floor(pair.rx, etw_wan.rx, api_total.rx);
                        let tx = scale_floor(pair.tx, etw_wan.tx, api_total.tx);
                        if rx == 0 && tx == 0 {
                            continue;
                        }
                        bump_rank(&mut p.rank, 3, label, 1, target, false, rx, tx);
                        bump_rank(&mut mb.kv, 3, label, 1, target, false, rx, tx);
                    }
                }
            }
            if !used_api {
                // 内置路径（未安装插件或 Clash API 暂不可用）：用局域网客户端的入站流量估算其外网占比，
                // 剩余外网流量归 mihomo-本机。无需 Clash 控制 API，仅按来源 IP 拆分。
                let mut sum_client_rx = 0u64;
                let mut sum_client_tx = 0u64;
                for cp in mihomo_client_lan.values() {
                    sum_client_rx = sum_client_rx.saturating_add(cp.rx);
                    sum_client_tx = sum_client_tx.saturating_add(cp.tx);
                }
                let mut assigned: HashMap<String, Pair> = HashMap::new();
                let mut sum_rx = 0u64;
                let mut sum_tx = 0u64;
                for (ip, cp) in &mihomo_client_lan {
                    let rx = if sum_client_rx == 0 || sum_client_rx <= etw_wan.rx {
                        cp.rx
                    } else {
                        scale_floor(cp.rx, etw_wan.rx, sum_client_rx)
                    };
                    let tx = if sum_client_tx == 0 || sum_client_tx <= etw_wan.tx {
                        cp.tx
                    } else {
                        scale_floor(cp.tx, etw_wan.tx, sum_client_tx)
                    };
                    if rx == 0 && tx == 0 {
                        continue;
                    }
                    sum_rx = sum_rx.saturating_add(rx);
                    sum_tx = sum_tx.saturating_add(tx);
                    let label = clash::split_label(&ip.to_string());
                    let e = assigned.entry(label).or_default();
                    e.rx = e.rx.saturating_add(rx);
                    e.tx = e.tx.saturating_add(tx);
                }
                let rem_rx = etw_wan.rx.saturating_sub(sum_rx);
                let rem_tx = etw_wan.tx.saturating_sub(sum_tx);
                if rem_rx > 0 || rem_tx > 0 {
                    let e = assigned.entry("mihomo-本机".to_string()).or_default();
                    e.rx = e.rx.saturating_add(rem_rx);
                    e.tx = e.tx.saturating_add(rem_tx);
                }
                for (label, pair) in &assigned {
                    distribute_mihomo_wan(
                        p,
                        mb,
                        &mut mihomo_tick,
                        label,
                        *pair,
                        &mihomo_wan_by_iface,
                        &mihomo_wan_by_ssid,
                        etw_wan,
                    );
                }
            }
        }

        p.ticks += 1;
        if p.ticks >= 5 {
            flush_pending(store, p);
        }
    }

    // 进程列表
    // mihomo 按来源拆分后的累计流量（内置能力，不依赖插件）
    for (label, sp) in &mihomo_tick {
        live.mihomo_cum.entry(label.clone()).or_default().add(sp);
    }
    let mut proc_views: Vec<ProcView> = Vec::new();
    if etw_active {
        let cum_proc = etw::cum_proc_snapshot();
        proc_views.reserve(cum_proc.len() + live.mihomo_cum.len());
        for (pid, cum) in &cum_proc {
            let Some(name) = procutil::proc_name_opt(*pid) else {
                continue;
            };
            if settings.is_excluded(&name) {
                continue;
            }
            if clash::is_mihomo_proc(&name) {
                continue;
            }
            let d = delta.proc.get(pid).copied().unwrap_or_default();
            proc_views.push(ProcView {
                pid: *pid,
                name,
                rate: rate_split(&d, dt),
                total: *cum,
            });
        }
        let mihomo_labels: Vec<String> = live.mihomo_cum.keys().cloned().collect();
        for label in mihomo_labels {
            let rate_sp = mihomo_tick.get(&label).copied().unwrap_or_default();
            let total = live.mihomo_cum.get(&label).copied().unwrap_or_default();
            proc_views.push(ProcView {
                pid: 0,
                name: label,
                rate: rate_split(&rate_sp, dt),
                total,
            });
        }
        proc_views.sort_by(|a, b| {
            let ra = a.rate.total().total();
            let rb = b.rate.total().total();
            rb.cmp(&ra)
                .then(b.total.total().total().cmp(&a.total.total().total()))
        });
        proc_views.truncate(400);
    }

    // 远程 IP（本 tick 有速率 + 累计排行）
    let mut remote_views: Vec<RemoteView> = Vec::new();
    {
        let mut keys: Vec<IpAddr> = cum_remote.keys().copied().collect();
        for ip in delta.remote.keys() {
            if !cum_remote.contains_key(ip) {
                keys.push(*ip);
            }
        }
        keys.sort_by(|a, b| {
            let da = delta.remote.get(a).map(|p| p.total()).unwrap_or(0);
            let db = delta.remote.get(b).map(|p| p.total()).unwrap_or(0);
            let ca = cum_remote.get(a).map(|p| p.total()).unwrap_or(0);
            let cb = cum_remote.get(b).map(|p| p.total()).unwrap_or(0);
            db.cmp(&da).then(cb.cmp(&ca))
        });
        keys.truncate(30);
        for ip in keys {
            let d = delta.remote.get(&ip).copied().unwrap_or_default();
            let c = cum_remote.get(&ip).copied().unwrap_or_default();
            let g = geo.lookup(&ip);
            let host = if settings.dns_resolve && !g.private {
                geo::dns_get_or_queue(&ip)
            } else {
                None
            };
            let geo_out = if settings.geoip_enabled {
                Some(g)
            } else if g.private {
                Some(g)
            } else {
                None
            };
            remote_views.push(RemoteView {
                ip: ip.to_string(),
                rx_rate: (d.rx as f64 / dt).round() as u64,
                tx_rate: (d.tx as f64 / dt).round() as u64,
                rx_total: c.rx,
                tx_total: c.tx,
                lan: geo::is_lan_endpoint(&ip, None),
                geo: geo_out,
                host,
            });
        }
    }

    // 定期清理
    if live.tick_count % 30 == 0 {
        let cutoff = now.saturating_sub(300_000);
        live.live_flows.retain(|_, f| f.last_seen >= cutoff);
        etw::prune_flows(300_000);
    }
    if live.tick_count % 600 == 0 {
        let now_s = (now / 1000) as i64;
        let cutoff_hour = (now_s - (settings.retention_days as i64) * 86400) - (now_s - (settings.retention_days as i64) * 86400).rem_euclid(3600);
        let _ = store.prune(cutoff_hour);
    }

    let snap = Snapshot {
        ts_ms: now,
        admin: live.admin,
        etw_active,
        etw_error: live.etw_error.clone(),
        refresh_ms: settings.refresh_ms,
        rate,
        cum: cum_total,
        session: live.session,
        today: live.today,
        ifaces: ifaces_view,
        procs: proc_views,
        remotes: remote_views,
    };

    let publish_every = settings.refresh_ms.max(250);
    let publish = live.last_publish_ms == 0 || now.saturating_sub(live.last_publish_ms) >= publish_every;
    let ui_hidden = state.ui_hidden.load(Ordering::Relaxed);
    // 后台轻量模式：最新快照仍按正常频率更新（网页配置端口不受影响），
    // 但发给桌面 WebView 的 tick 事件按「最小化时的刷新间隔」降频。
    let desktop_every = if ui_hidden {
        settings.background_refresh_ms.max(250)
    } else {
        settings.refresh_ms.max(250)
    };
    let emit_tick = publish && (!ui_hidden || now.saturating_sub(live.last_emit_ms) >= desktop_every);
    if publish {
        live.last_publish_ms = now;
        *latest = Some(snap.clone());
    }
    if emit_tick {
        live.last_emit_ms = now;
    }
    drop(inner_guard);

    if publish {
        if let Some(app) = app {
            if settings.tray_tooltip {
                if let Some(tray) = app.tray_by_id("main") {
                    let rt = snap.rate.total();
                    let text = format!(
                        "NetPulse · ↓ {} · ↑ {}",
                        util::fmt_rate(rt.rx as f64, settings.unit_binary),
                        util::fmt_rate(rt.tx as f64, settings.unit_binary)
                    );
                    let _ = tray.set_tooltip(Some(&text));
                }
            }
        }
    }
    if emit_tick {
        if let Some(app) = app {
            let _ = app.emit("tick", &snap);
        }
    }
    if let Some(app) = app {
        crate::webview_mode::maybe_release_memory(app, ui_hidden);
    }
}

/// 退出前落盘剩余聚合、停止 ETW
pub fn shutdown(state: &AppState) {
    if let Ok(mut inner) = state.inner.lock() {
        let Inner { store, live, .. } = &mut *inner;
        flush_pending(store, &mut live.pending);
        if let Some(mut s) = live.etw.take() {
            s.stop();
        }
    }
}

/// 后台采样线程：每 500ms 一次 tick
pub fn engine_loop(app: AppHandle) {
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let state = app.state::<AppState>();
        tick(Some(&app), &state);
    }
}

/// 无 GUI 自检：netpulse.exe --probe（需管理员才有 ETW 数据）
pub fn run_probe() {
    let settings = config::load_settings();
    let state = AppState::new(settings);
    println!("[probe] admin={} etw_started={}", util::is_admin(), state.inner.lock().unwrap().live.etw.is_some());
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(1000));
        tick(None, &state);
    }
    let snap = state.inner.lock().unwrap().latest.clone().unwrap_or_default();
    let json = serde_json::to_string_pretty(&snap).unwrap_or_default();
    println!("{json}");
    // 只输出一个紧凑摘要，避免超大 JSON 难以阅读
    println!(
        "[probe] summary: ifaces={} (up={}) procs={} remotes={} rate_lan={}/{} rate_wan={}/{} today_lan={}/{} today_wan={}/{} etw_error={:?}",
        snap.ifaces.len(),
        snap.ifaces.iter().filter(|i| i.up).count(),
        snap.procs.len(),
        snap.remotes.len(),
        snap.rate.lan.rx,
        snap.rate.lan.tx,
        snap.rate.wan.rx,
        snap.rate.wan.tx,
        snap.today.lan.rx,
        snap.today.lan.tx,
        snap.today.wan.rx,
        snap.today.wan.tx,
        snap.etw_error
    );
    shutdown(&state);
}