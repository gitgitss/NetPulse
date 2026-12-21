use crate::util::{now_ms, Pair, Split};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, RwLock};
use std::thread::JoinHandle;
use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::System::Diagnostics::Etw::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FlowKey {
    pub pid: u32,
    pub ip: IpAddr,
    pub port: u16,
    pub proto: u8, // 0 = TCP, 1 = UDP
}

#[derive(Clone, Debug, Default)]
pub struct FlowVal {
    pub rx: u64,
    pub tx: u64,
    pub local_ip: Option<IpAddr>,
    pub local_port: u16,
    pub first_seen: u64,
    pub last_seen: u64,
}

#[derive(Default)]
pub struct Delta {
    pub total: Split,
    pub local: HashMap<IpAddr, Split>,
    pub proc: HashMap<u32, Split>,
    pub remote: HashMap<IpAddr, Pair>,
    pub flow: HashMap<FlowKey, FlowVal>,
}

#[derive(Default)]
pub struct Collector {
    pub cum_total: Split,
    pub cum_local: HashMap<IpAddr, Split>,
    pub cum_proc: HashMap<u32, Split>,
    pub cum_remote: HashMap<IpAddr, Pair>,
    pub cum_flow: HashMap<FlowKey, FlowVal>,
    pub d: Delta,
    pub ignored: u64,
}

pub static COLLECTOR: LazyLock<Mutex<Collector>> = LazyLock::new(|| Mutex::new(Collector::default()));
static ALIVE: AtomicBool = AtomicBool::new(false);
/// 本机网卡当前 IP 集合：用来判定 ETW 事件哪一端是本机、哪一端是远端
/// （接收事件的 saddr / daddr 方向并不总是与发送事件一致，尤其入站连接）
static LOCAL_IPS: LazyLock<RwLock<HashSet<IpAddr>>> =
    LazyLock::new(|| RwLock::new(HashSet::new()));

pub fn set_local_ips(ips: Vec<IpAddr>) {
    if let Ok(mut w) = LOCAL_IPS.write() {
        *w = ips.into_iter().collect();
    }
}

fn bump<K: std::hash::Hash + Eq>(map: &mut HashMap<K, Pair>, k: K, rx: u64, tx: u64) {
    let e = map.entry(k).or_default();
    e.rx = e.rx.saturating_add(rx);
    e.tx = e.tx.saturating_add(tx);
}

fn bump_split<K: std::hash::Hash + Eq>(map: &mut HashMap<K, Split>, k: K, lan: bool, rx: u64, tx: u64) {
    let e = map.entry(k).or_default();
    if lan {
        e.lan.rx = e.lan.rx.saturating_add(rx);
        e.lan.tx = e.lan.tx.saturating_add(tx);
    } else {
        e.wan.rx = e.wan.rx.saturating_add(rx);
        e.wan.tx = e.wan.tx.saturating_add(tx);
    }
}

fn is_loopback(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback(),
        IpAddr::V6(v) => v.is_loopback(),
    }
}

fn is_trackable(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !v.is_loopback() && !v.is_multicast() && !v.is_unspecified() && !v.is_broadcast(),
        IpAddr::V6(v) => !v.is_loopback() && !v.is_multicast() && !v.is_unspecified(),
    }
}

unsafe extern "system" fn etw_cb(record: *mut EVENT_RECORD) {
    if record.is_null() {
        return;
    }
    let rec = &*record;
    let id = rec.EventHeader.EventDescriptor.Id;
    // 发送：10/26/42/58；接收：11/27/43/59（仅统计含 payload 长度的数据事件，忽略重传/控制事件）
    let (is_tx, is_v6, is_udp) = match id {
        10 => (true, false, false),
        26 => (true, true, false),
        42 => (true, false, true),
        58 => (true, true, true),
        11 => (false, false, false),
        27 => (false, true, false),
        43 => (false, false, true),
        59 => (false, true, true),
        _ => return,
    };
    if rec.UserData.is_null() || rec.UserDataLength == 0 {
        return;
    }
    let raw = slice::from_raw_parts(rec.UserData as *const u8, rec.UserDataLength as usize);
    let need = if is_v6 { 44 } else { 20 };
    if raw.len() < need {
        return;
    }
    let pid = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let size = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]) as u64;
    if pid == 0 || size == 0 {
        return;
    }
    let (saddr, daddr, sport, dport): (IpAddr, IpAddr, u16, u16) = if is_v6 {
        let mut da = [0u8; 16];
        da.copy_from_slice(&raw[8..24]);
        let mut sa = [0u8; 16];
        sa.copy_from_slice(&raw[24..40]);
        (
            IpAddr::V6(Ipv6Addr::from(sa)),
            IpAddr::V6(Ipv6Addr::from(da)),
            u16::from_be_bytes([raw[42], raw[43]]),
            u16::from_be_bytes([raw[40], raw[41]]),
        )
    } else {
        (
            IpAddr::V4(Ipv4Addr::new(raw[12], raw[13], raw[14], raw[15])),
            IpAddr::V4(Ipv4Addr::new(raw[8], raw[9], raw[10], raw[11])),
            u16::from_be_bytes([raw[18], raw[19]]),
            u16::from_be_bytes([raw[16], raw[17]]),
        )
    };
    // 过滤本机回环流量（避免本地代理等流量重复计数）
    if is_loopback(&saddr) || is_loopback(&daddr) {
        return;
    }
    // 依据本机网卡 IP 判定方向：入站连接事件里本地/远端字段可能与出站相反
    let (remote_ip, remote_port, local_ip, local_port) = match LOCAL_IPS.read() {
        Ok(local) => {
            let s_local = local.contains(&saddr);
            let d_local = local.contains(&daddr);
            if d_local && !s_local {
                (saddr, sport, daddr, dport)
            } else {
                (daddr, dport, saddr, sport)
            }
        }
        Err(_) => (daddr, dport, saddr, sport),
    };
    let Ok(mut c) = COLLECTOR.lock() else {
        return;
    };
    let now = now_ms();
    let (dx, dy) = if is_tx { (0u64, size) } else { (size, 0u64) };
    // 分类：远端地址为私网/保留地址，或命中自定义局域网规则，或广播/组播等非可追踪地址 → 局域网
    let lan = !is_trackable(&remote_ip)
        || crate::geo::is_lan_endpoint(&remote_ip, Some(remote_port));

    c.cum_total.add_side(lan, dx, dy);
    c.d.total.add_side(lan, dx, dy);

    bump_split(&mut c.cum_local, local_ip, lan, dx, dy);
    bump_split(&mut c.d.local, local_ip, lan, dx, dy);
    bump_split(&mut c.cum_proc, pid, lan, dx, dy);
    bump_split(&mut c.d.proc, pid, lan, dx, dy);

    if is_trackable(&remote_ip) {
        bump(&mut c.cum_remote, remote_ip, dx, dy);
        bump(&mut c.d.remote, remote_ip, dx, dy);
        let key = FlowKey {
            pid,
            ip: remote_ip,
            port: remote_port,
            proto: if is_udp { 1 } else { 0 },
        };
        // 首次见到该流时立即缓存进程名：短命进程在下一 tick 前退出后，仍能显示正确进程名
        if !c.cum_flow.contains_key(&key) {
            let _ = crate::procutil::proc_name_opt(pid);
        }
        let ce = c.cum_flow.entry(key).or_insert_with(|| FlowVal {
            local_ip: Some(local_ip),
            local_port,
            first_seen: now,
            last_seen: now,
            ..Default::default()
        });
        ce.rx = ce.rx.saturating_add(dx);
        ce.tx = ce.tx.saturating_add(dy);
        ce.last_seen = now;

        let de = c.d.flow.entry(key).or_insert_with(|| FlowVal {
            local_ip: Some(local_ip),
            local_port,
            first_seen: now,
            last_seen: now,
            ..Default::default()
        });
        de.rx = de.rx.saturating_add(dx);
        de.tx = de.tx.saturating_add(dy);
        de.last_seen = now;
    }
}

pub fn take_delta() -> Delta {
    let mut c = COLLECTOR.lock().unwrap();
    std::mem::take(&mut c.d)
}

pub fn cum_proc_snapshot() -> HashMap<u32, Split> {
    COLLECTOR.lock().unwrap().cum_proc.clone()
}

pub fn cum_remote_snapshot() -> HashMap<IpAddr, Pair> {
    COLLECTOR.lock().unwrap().cum_remote.clone()
}

pub fn cum_total() -> Split {
    COLLECTOR.lock().unwrap().cum_total
}

/// 清理超过 max_age_ms 未活跃的流（累计表 + 增量表）
pub fn prune_flows(max_age_ms: u64) {
    let now = now_ms();
    if let Ok(mut c) = COLLECTOR.lock() {
        c.cum_flow.retain(|_, f| now.saturating_sub(f.last_seen) < max_age_ms);
        c.d.flow.retain(|_, f| now.saturating_sub(f.last_seen) < max_age_ms);
    }
}

pub fn is_alive() -> bool {
    ALIVE.load(Ordering::Relaxed)
}

fn init_props(buf: &mut [u8], session_name: &[u16]) {
    let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
    unsafe {
        ptr::write_bytes(buf.as_mut_ptr(), 0, buf.len());
        (*props).Wnode.BufferSize = buf.len() as u32;
        (*props).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        (*props).Wnode.ClientContext = 1;
        (*props).Wnode.Guid = GUID::from_u128(0x4e657450_7573_4b00_8000_000000000002);
        (*props).LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        (*props).BufferSize = 64;
        (*props).MinimumBuffers = 8;
        (*props).MaximumBuffers = 64;
        (*props).FlushTimer = 1;
        (*props).LoggerNameOffset = size_of::<EVENT_TRACE_PROPERTIES>() as u32;
        ptr::copy_nonoverlapping(
            session_name.as_ptr(),
            buf.as_mut_ptr().add(size_of::<EVENT_TRACE_PROPERTIES>()) as *mut u16,
            session_name.len(),
        );
    }
}

pub struct EtwSession {
    session_name: Vec<u16>,
    htrace: u64,
    hsession: u64,
    join: Option<JoinHandle<()>>,
}

impl EtwSession {
    pub fn start() -> Result<EtwSession, String> {
        let session_name: Vec<u16> = "NetPulseEtwSession\0".encode_utf16().collect();
        let buf_len = (size_of::<EVENT_TRACE_PROPERTIES>() + session_name.len() * 2 + 7) & !7;
        let mut buf = vec![0u8; buf_len];
        unsafe {
            init_props(&mut buf, &session_name);
            let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
            // 清理上次异常退出遗留的会话
            let _ = ControlTraceW(
                CONTROLTRACE_HANDLE { Value: 0 },
                PCWSTR(session_name.as_ptr()),
                props,
                EVENT_TRACE_CONTROL_STOP,
            );
            init_props(&mut buf, &session_name);
            let mut hsession = CONTROLTRACE_HANDLE { Value: 0 };
            let r = StartTraceW(&mut hsession, PCWSTR(session_name.as_ptr()), props);
            if r.0 != 0 {
                return Err(format!("StartTraceW 失败（错误码 {}），可能已有实例在运行", r.0));
            }
            let provider = GUID::from_u128(0x7dd42a49_5329_4832_8dfd_43d979153a88);
            let er = EnableTraceEx2(
                hsession,
                &provider,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                4,
                0,
                0,
                0,
                None,
            );
            if er.0 != 0 {
                let _ = ControlTraceW(hsession, PCWSTR(session_name.as_ptr()), props, EVENT_TRACE_CONTROL_STOP);
                return Err(format!("EnableTraceEx2 失败（错误码 {}）", er.0));
            }
            let mut logfile: EVENT_TRACE_LOGFILEW = zeroed();
            logfile.LoggerName = PWSTR(session_name.as_ptr() as *mut u16);
            logfile.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
            logfile.Anonymous2.EventRecordCallback = Some(etw_cb);
            let htrace = OpenTraceW(&mut logfile);
            if htrace.Value == u64::MAX || htrace.Value == 0 {
                let _ = ControlTraceW(hsession, PCWSTR(session_name.as_ptr()), props, EVENT_TRACE_CONTROL_STOP);
                return Err("OpenTraceW 失败".into());
            }
            ALIVE.store(true, Ordering::Relaxed);
            let hh = htrace;
            let join = std::thread::spawn(move || {
                let _ = ProcessTrace(&[hh], None, None);
                ALIVE.store(false, Ordering::Relaxed);
            });
            Ok(EtwSession {
                session_name,
                htrace: htrace.Value,
                hsession: hsession.Value,
                join: Some(join),
            })
        }
    }

    pub fn stop(&mut self) {
        if self.join.is_none() {
            return;
        }
        ALIVE.store(false, Ordering::Relaxed);
        let buf_len = (size_of::<EVENT_TRACE_PROPERTIES>() + self.session_name.len() * 2 + 7) & !7;
        let mut buf = vec![0u8; buf_len];
        init_props(&mut buf, &self.session_name);
        unsafe {
            let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
            let _ = ControlTraceW(
                CONTROLTRACE_HANDLE { Value: self.hsession },
                PCWSTR(self.session_name.as_ptr()),
                props,
                EVENT_TRACE_CONTROL_STOP,
            );
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        unsafe {
            let _ = CloseTrace(PROCESSTRACE_HANDLE { Value: self.htrace });
        }
    }
}

impl Drop for EtwSession {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 用给定路径触发一次 c_void 引用，避免未使用告警
#[allow(dead_code)]
fn _touch(_p: *mut c_void) {}