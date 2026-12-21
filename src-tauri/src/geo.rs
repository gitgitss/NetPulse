use crate::util::{data_dir, now_ms};
use maxminddb::{geoip2, Reader};
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Default)]
pub struct GeoBrief {
    /// 直接展示的完整标签，例如「中国 · 广东 · 深圳 · AS4134 中国电信」或「局域网」
    pub label: String,
    pub place: String,
    pub org: String,
    pub private: bool,
}

pub fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64.0.0/10 CGNAT
        }
        IpAddr::V6(v) => {
            let seg = v.segments();
            v.is_loopback()
                || v.is_unique_local()
                || (seg[0] & 0xffc0) == 0xfe80
                || v.is_unspecified()
        }
    }
}

/// 本机网卡的 IPv6 /64 前缀列表（u64 形式），由引擎每 tick 更新
static LAN_V6_PREFIXES: LazyLock<std::sync::RwLock<Vec<u64>>> =
    LazyLock::new(|| std::sync::RwLock::new(Vec::new()));

pub fn set_lan_v6_prefixes(list: Vec<u64>) {
    if let Ok(mut w) = LAN_V6_PREFIXES.write() {
        *w = list;
    }
}

/// IPv6 地址前 64 位（4 个 16 位分段）拼成的 u64
pub fn v6_prefix64(v: &std::net::Ipv6Addr) -> u64 {
    let s = v.segments();
    ((s[0] as u64) << 48) | ((s[1] as u64) << 32) | ((s[2] as u64) << 16) | (s[3] as u64)
}

/// 是否属于局域网：私有 / 保留地址（RFC1918、回环、链路本地、CGNAT、IPv6 ULA 等），
/// 或与本机网卡处于同一 /64 前缀的 IPv6 地址（同网段的全局 IPv6 邻居）。
pub fn is_lan(ip: &IpAddr) -> bool {
    if is_private(ip) {
        return true;
    }
    if let IpAddr::V6(v) = ip {
        let seg = v.segments();
        if seg[0] == 0 || seg[0] == 0x2001 && seg[1] == 0x0db8 {
            return false; // :: 前缀 / 文档地址段不视为局域网
        }
        let pfx = v6_prefix64(v);
        return LAN_V6_PREFIXES
            .read()
            .map(|l| l.contains(&pfx))
            .unwrap_or(false);
    }
    false
}

/// 自定义局域网规则：IP、IP:端口、端口（或 *:端口）
#[derive(Clone, Copy, Debug)]
enum LanRule {
    Ip(IpAddr),
    IpPort(IpAddr, u16),
    Port(u16),
}

static LAN_RULES: LazyLock<std::sync::RwLock<Vec<LanRule>>> =
    LazyLock::new(|| std::sync::RwLock::new(Vec::new()));

fn parse_lan_rule(raw: &str) -> Option<LanRule> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(ip) = s.parse::<IpAddr>() {
        return Some(LanRule::Ip(ip));
    }
    if let Some(inner) = s.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        if let Ok(ip) = inner.parse::<IpAddr>() {
            return Some(LanRule::Ip(ip));
        }
        return None;
    }
    if let Some(p) = s.strip_prefix("*:") {
        return p
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .map(LanRule::Port);
    }
    if let Ok(port) = s.parse::<u16>() {
        return if port > 0 { Some(LanRule::Port(port)) } else { None };
    }
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((ip_s, port_s)) = rest.split_once("]:") {
            if let (Ok(ip), Ok(port)) = (ip_s.parse::<IpAddr>(), port_s.parse::<u16>()) {
                if port > 0 {
                    return Some(LanRule::IpPort(ip, port));
                }
            }
        }
        return None;
    }
    if let Some((ip_s, port_s)) = s.rsplit_once(':') {
        if !ip_s.contains(':') {
            if let (Ok(ip), Ok(port)) = (ip_s.parse::<IpAddr>(), port_s.parse::<u16>()) {
                if port > 0 {
                    return Some(LanRule::IpPort(ip, port));
                }
            }
        }
    }
    None
}

/// 设置页保存后更新自定义局域网规则
pub fn set_lan_rules(rules: &[String]) {
    let parsed: Vec<LanRule> = rules.iter().filter_map(|s| parse_lan_rule(s)).collect();
    if let Ok(mut w) = LAN_RULES.write() {
        *w = parsed;
    }
}

/// 是否属于局域网（含自定义 IP:端口 / IP / 端口 规则）
pub fn is_lan_endpoint(ip: &IpAddr, port: Option<u16>) -> bool {
    if is_lan(ip) {
        return true;
    }
    let Ok(rules) = LAN_RULES.read() else {
        return false;
    };
    rules.iter().any(|r| match *r {
        LanRule::Ip(x) => x == *ip,
        LanRule::IpPort(x, p) => x == *ip && port == Some(p),
        LanRule::Port(p) => port == Some(p),
    })
}

pub struct GeoStore {
    pub city: Option<Reader<Vec<u8>>>,
    pub asn: Option<Reader<Vec<u8>>>,
    cache: HashMap<IpAddr, GeoBrief>,
}

impl GeoStore {
    pub fn new() -> GeoStore {
        let mut g = GeoStore {
            city: None,
            asn: None,
            cache: HashMap::new(),
        };
        g.reload();
        g
    }

    pub fn reload(&mut self) {
        let dir = data_dir().join("geoip");
        self.city = Reader::open_readfile(dir.join("GeoLite2-City.mmdb")).ok();
        self.asn = Reader::open_readfile(dir.join("GeoLite2-ASN.mmdb")).ok();
        self.cache.clear();
    }

    pub fn status(&self) -> (bool, bool) {
        (self.city.is_some(), self.asn.is_some())
    }

    pub fn lookup(&mut self, ip: &IpAddr) -> GeoBrief {
        if let Some(g) = self.cache.get(ip) {
            return g.clone();
        }
        let g = compute_geo(&self.city, &self.asn, ip);
        // 连接很多的大机器可能有上万个不同远端 IP：以前超过 8000 直接清空缓存，
        // 导致每次请求所有 IP 都要重新查 mmdb（网页连接页因此卡死）。改为大容量缓存 +
        // 满了只淘汰任意一个旧条目，避免整库抖动。
        const GEO_CACHE_MAX: usize = 50_000;
        if self.cache.len() >= GEO_CACHE_MAX {
            if let Some(victim) = self.cache.keys().next().copied() {
                self.cache.remove(&victim);
            }
        }
        self.cache.insert(*ip, g.clone());
        g
    }
}

fn compute_geo(city: &Option<Reader<Vec<u8>>>, asn: &Option<Reader<Vec<u8>>>, ip: &IpAddr) -> GeoBrief {
    if is_private(ip) {
        let label = if ip.is_loopback() { "本机" } else { "局域网" };
        return GeoBrief {
            label: label.into(),
            place: label.into(),
            org: String::new(),
            private: true,
        };
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(reader) = city {
        if let Ok(res) = reader.lookup(*ip) {
            if let Ok(Some(c)) = res.decode::<geoip2::City>() {
                let country = c
                    .country
                    .names
                    .simplified_chinese
                    .or(c.country.names.english)
                    .unwrap_or("");
                let sub = c
                    .subdivisions
                    .first()
                    .and_then(|s| s.names.simplified_chinese.or(s.names.english))
                    .unwrap_or("");
                let cityn = c.city.names.simplified_chinese.or(c.city.names.english).unwrap_or("");
                for p in [country, sub, cityn] {
                    if !p.is_empty() && !parts.iter().any(|x| x == p) {
                        parts.push(p.to_string());
                    }
                }
            }
        }
    }
    let place = parts.join(" · ");
    let mut org = String::new();
    if let Some(reader) = asn {
        if let Ok(res) = reader.lookup(*ip) {
            if let Ok(Some(a)) = res.decode::<geoip2::Asn>() {
                let o = a.autonomous_system_organization.unwrap_or("");
                let num = a.autonomous_system_number.unwrap_or(0);
                if num != 0 {
                    org = format!("AS{} {}", num, o).trim().to_string();
                } else {
                    org = o.to_string();
                }
            }
        }
    }
    let mut label_parts: Vec<&str> = Vec::new();
    if !place.is_empty() {
        label_parts.push(&place);
    }
    if !org.is_empty() {
        label_parts.push(&org);
    }
    let label = if label_parts.is_empty() {
        "未知".to_string()
    } else {
        label_parts.join(" · ")
    };
    GeoBrief {
        label,
        place,
        org,
        private: false,
    }
}

// ------------------------- 反向 DNS -------------------------

struct DnsEntry {
    name: Option<String>,
    expires_ms: u64,
}

#[derive(Default)]
struct DnsState {
    cache: HashMap<IpAddr, DnsEntry>,
    queued: VecDeque<IpAddr>,
    in_queue: HashSet<IpAddr>,
}

static DNS: LazyLock<Mutex<DnsState>> = LazyLock::new(|| Mutex::new(DnsState::default()));

/// 查询已缓存的域名；未命中则排队等待后台解析（返回旧值或 None）
pub fn dns_get_or_queue(ip: &IpAddr) -> Option<String> {
    if is_private(ip) {
        return None;
    }
    let now = now_ms();
    let mut s = DNS.lock().unwrap();
    let stale = s.cache.get(ip).and_then(|e| e.name.clone());
    if let Some(e) = s.cache.get(ip) {
        if now < e.expires_ms {
            return e.name.clone();
        }
    }
    if s.in_queue.insert(*ip) {
        s.queued.push_back(*ip);
        if s.queued.len() > 400 {
            if let Some(old) = s.queued.pop_front() {
                s.in_queue.remove(&old);
            }
        }
    }
    stale
}

fn resolve_reverse(ip: &IpAddr) -> Option<String> {
    use windows::Win32::Networking::WinSock::*;
    unsafe {
        let mut host = [0u16; 256];
        let rc = match ip {
            IpAddr::V4(v4) => {
                let mut sa: SOCKADDR_IN = std::mem::zeroed();
                sa.sin_family = AF_INET;
                sa.sin_addr.S_un.S_addr = u32::from_ne_bytes(v4.octets());
                GetNameInfoW(
                    &sa as *const _ as *const SOCKADDR,
                    socklen_t(std::mem::size_of::<SOCKADDR_IN>() as i32),
                    Some(&mut host),
                    None,
                    NI_NAMEREQD as i32,
                )
            }
            IpAddr::V6(v6) => {
                let mut sa: SOCKADDR_IN6 = std::mem::zeroed();
                sa.sin6_family = AF_INET6;
                sa.sin6_addr.u.Byte = v6.octets();
                GetNameInfoW(
                    &sa as *const _ as *const SOCKADDR,
                    socklen_t(std::mem::size_of::<SOCKADDR_IN6>() as i32),
                    Some(&mut host),
                    None,
                    NI_NAMEREQD as i32,
                )
            }
        };
        if rc != 0 {
            return None;
        }
        let end = host.iter().position(|&c| c == 0).unwrap_or(host.len());
        if end == 0 {
            return None;
        }
        let s = String::from_utf16_lossy(&host[..end])
            .trim_end_matches('.')
            .to_string();
        if s.is_empty() || s == ip.to_string() {
            None
        } else {
            Some(s)
        }
    }
}

/// 启动后台反向 DNS 解析线程（进程生命周期内常驻）
pub fn spawn_dns_worker() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_millis(120));
        let ip = {
            let mut s = DNS.lock().unwrap();
            match s.queued.pop_front() {
                Some(ip) => {
                    s.in_queue.remove(&ip);
                    Some(ip)
                }
                None => None,
            }
        };
        let Some(ip) = ip else { continue };
        let name = resolve_reverse(&ip);
        let mut s = DNS.lock().unwrap();
        s.cache.insert(
            ip,
            DnsEntry {
                name,
                expires_ms: now_ms() + 600_000,
            },
        );
    });
}

// ------------------------- GeoIP 下载 -------------------------

static DOWNLOADING: AtomicBool = AtomicBool::new(false);

const GEO_FILES: [(&str, &str); 2] = [
    (
        "GeoLite2-City.mmdb",
        "https://github.com/P3TERX/GeoLite.mmdb/raw/download/GeoLite2-City.mmdb",
    ),
    (
        "GeoLite2-ASN.mmdb",
        "https://github.com/P3TERX/GeoLite.mmdb/raw/download/GeoLite2-ASN.mmdb",
    ),
];

/// 用 curl.exe 下载 GeoLite2 数据库到数据目录（阻塞，放到后台线程调用）
pub fn download_geoip_files() -> Result<(), String> {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("GeoIP 数据库正在下载中，请稍候".into());
    }
    let res = (|| -> Result<(), String> {
        let dir = data_dir().join("geoip");
        std::fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败：{e}"))?;
        let curl = "C:\\Windows\\System32\\curl.exe";
        for (name, url) in GEO_FILES {
            let dst = dir.join(name);
            let tmp = dir.join(format!("{name}.tmp"));
            let run = |extra: &[&str]| {
                let mut c = std::process::Command::new(curl);
                c.args([
                    "-L",
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--ssl-no-revoke",
                    "--connect-timeout",
                    "15",
                    "--max-time",
                    "420",
                    "-o",
                ])
                .arg(&tmp)
                .args(extra)
                .arg(url)
                .output()
            };
            let mut out = run(&[]).map_err(|e| format!("无法启动 curl：{e}"))?;
            if !out.status.success()
                && (std::env::var_os("HTTP_PROXY").is_some()
                    || std::env::var_os("HTTPS_PROXY").is_some()
                    || std::env::var_os("http_proxy").is_some()
                    || std::env::var_os("https_proxy").is_some())
            {
                // 环境变量里的代理不可用时，再试一次不走代理
                let _ = std::fs::remove_file(&tmp);
                if let Ok(o2) = run(&["--noproxy", "*"]) {
                    if o2.status.success() {
                        out = o2;
                    }
                }
            }
            if !out.status.success() {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!(
                    "下载 {name} 失败：{}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            let size = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
            if size < 100_000 {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("{name} 下载结果异常（{size} 字节）"));
            }
            std::fs::rename(&tmp, &dst).map_err(|e| format!("保存 {name} 失败：{e}"))?;
        }
        Ok(())
    })();
    DOWNLOADING.store(false, Ordering::SeqCst);
    res
}