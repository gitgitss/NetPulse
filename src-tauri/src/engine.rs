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
    remote: HashMap<IpAddr, Pair>,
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
    session: Split,
    today: Split,
    today_date: String,
    pending: Pending,
    pub live_flows: HashMap<FlowKey, LiveFlow>,
    pub min_buckets: VecDeque<RankBucket>,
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
}

impl AppState {
    pub fn new(settings: Settings) -> AppState {
        // 先按当前网卡设置 IPv6 /64 前缀，供 Store::open 回填旧数据时判断同网段 IPv6 邻居
        {
            let raws = unsafe { net::list_ifaces_raw() };
            let mut prefixes: Vec<u64> = Vec::new();
            for r in &raws {
                for ip in &r.ips {
                    if let Ok(addr) = ip.parse::<IpAddr>() {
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
        }
        let db_path = data_dir().join("traffic.db");
        let store = Store::open(&db_path).unwrap_or_else(|e| {
            eprintln!("NetPulse: {e}，改用内存数据库");
            Store::open(std::path::Path::new(":memory:")).expect("内存数据库初始化失败")
        });
        let admin = util::is_admin();
        let today = store.today_total();
        let mut live = Live {
            prev_iface: HashMap::new(),
            last_tick_ms: 0,
            last_publish_ms: 0,
            session: Split::default(),
            today,
            today_date: chrono_now_date(),
            pending: Pending::default(),
            live_flows: HashMap::new(),
            min_buckets: VecDeque::new(),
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
        }
    }
}

fn chrono_now_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn bump_pair<K: std::hash::Hash + Eq>(map: &mut HashMap<K, Pair>, k: K, rx: u64, tx: u64) {
    let e = map.entry(k).or_default();
    e.rx = e.rx.saturating_add(rx);
    e.tx = e.tx.saturating_add(tx);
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
            add_split(&mut p.proc, name.clone(), d);
            add_rank_split(&mut p.rank, 0, "", 0, &name, d);
            add_rank_split(&mut mb.kv, 0, "", 0, &name, d);
        }
        for (ip, d) in &delta.remote {
            bump_pair(&mut p.remote, *ip, d.rx, d.tx);
            let lan = geo::is_lan(ip);
            let ip_s = ip.to_string();
            bump_rank(&mut p.rank, 0, "", 1, &ip_s, lan, d.rx, d.tx);
            bump_rank(&mut mb.kv, 0, "", 1, &ip_s, lan, d.rx, d.tx);
        }
        // 网卡 / Wi-Fi 维度：用带本端地址的逐流事件归属到「网卡 / SSID × 进程 / 远程 IP」
        for (key, fv) in &delta.flow {
            if fv.rx == 0 && fv.tx == 0 {
                continue;
            }
            let lan = geo::is_lan(&key.ip);
            let lip = fv.local_ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
            let ifname = ip2iface.get(&lip).map(|s| s.as_str()).unwrap_or("未知网卡");
            let ss = iface_ssid.get(ifname).map(|s| s.as_str());
            let ip_s = key.ip.to_string();
            bump_rank(&mut p.rank, 1, ifname, 1, &ip_s, lan, fv.rx, fv.tx);
            bump_rank(&mut mb.kv, 1, ifname, 1, &ip_s, lan, fv.rx, fv.tx);
            if let Some(s) = ss {
                bump_rank(&mut p.rank, 2, s, 1, &ip_s, lan, fv.rx, fv.tx);
                bump_rank(&mut mb.kv, 2, s, 1, &ip_s, lan, fv.rx, fv.tx);
            }
            if let Some(name) = procutil::proc_name_opt(key.pid) {
                if !settings.is_excluded(&name) {
                    bump_rank(&mut p.rank, 1, ifname, 0, &name, lan, fv.rx, fv.tx);
                    bump_rank(&mut mb.kv, 1, ifname, 0, &name, lan, fv.rx, fv.tx);
                    if let Some(s) = ss {
                        bump_rank(&mut p.rank, 2, s, 0, &name, lan, fv.rx, fv.tx);
                        bump_rank(&mut mb.kv, 2, s, 0, &name, lan, fv.rx, fv.tx);
                    }
                }
            }
        }
        p.ticks += 1;
        if p.ticks >= 5 {
            flush_pending(store, p);
        }
    }

    // 进程列表
    let mut proc_views: Vec<ProcView> = Vec::new();
    if etw_active {
        let cum_proc = etw::cum_proc_snapshot();
        proc_views.reserve(cum_proc.len());
        for (pid, cum) in &cum_proc {
            let Some(name) = procutil::proc_name_opt(*pid) else {
                continue;
            };
            if settings.is_excluded(&name) {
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
                lan: geo::is_lan(&ip),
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
    if publish {
        live.last_publish_ms = now;
        *latest = Some(snap.clone());
    }
    drop(inner_guard);

    if publish {
        if let Some(app) = app {
            let _ = app.emit("tick", &snap);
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