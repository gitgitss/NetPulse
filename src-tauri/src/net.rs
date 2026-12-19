use crate::util::w16_trim;
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::c_void;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ptr;
use std::slice;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use windows::core::{GUID, PSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::Networking::WinSock::*;

#[derive(Clone, Serialize, Debug, Default)]
pub struct WifiInfo {
    pub ssid: String,
    pub bssid: String,
    /// 信号质量 0..100
    pub signal: u32,
    /// dBm
    pub rssi: i32,
    /// "2.4 GHz" | "5 GHz" | "6 GHz" | ""
    pub band: String,
    /// 24 / 5 / 6 / 0
    pub band_g: u8,
    pub channel: u32,
    pub freq_mhz: u32,
    pub phy: String,
    pub rx_mbps: f64,
    pub tx_mbps: f64,
    pub security: String,
    pub profile: String,
}

#[derive(Clone, Debug)]
pub struct RawIface {
    pub index: u32,
    pub name: String,
    pub description: String,
    pub if_type: u32,
    pub kind: String, // wifi | ethernet | virtual | other
    pub oper_up: bool,
    pub hardware: bool,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_link_bps: u64,
    pub tx_link_bps: u64,
    pub mac: String,
    pub guid: String,
    pub ips: Vec<String>,
    pub wifi: Option<WifiInfo>,
}

pub fn guid_key(g: &GUID) -> String {
    format!(
        "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        g.data1, g.data2, g.data3, g.data4[0], g.data4[1], g.data4[2], g.data4[3], g.data4[4], g.data4[5], g.data4[6], g.data4[7]
    )
}

fn normalize_adapter_name(s: &str) -> String {
    s.trim_matches(|c| c == '{' || c == '}').to_ascii_uppercase()
}

unsafe fn pwstr_to_string(p: windows::core::PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *p.0.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(slice::from_raw_parts(p.0, len))
}

unsafe fn pstr_to_string(p: PSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while (*p.0.add(len) as u8) != 0 {
        len += 1;
    }
    String::from_utf8_lossy(slice::from_raw_parts(p.0 as *const u8, len)).to_string()
}

fn is_link_local_v6(ip: &Ipv6Addr) -> bool {
    let s = ip.segments();
    s[0] == 0xfe80
}

/// 枚举所有物理/虚拟适配器 IP（去 link-local）
unsafe fn adapter_ips() -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    let mut sz: u32 = 16384;
    let mut buf = vec![0u8; sz as usize];
    let flags = GET_ADAPTERS_ADDRESSES_FLAGS(0x10 | 0x2 | 0x4 | 0x8);
    let mut ret = GetAdaptersAddresses(
        0, // AF_UNSPEC: v4 + v6
        flags,
        None,
        Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
        &mut sz,
    );
    if ret == 111 {
        buf.resize(sz as usize, 0);
        ret = GetAdaptersAddresses(
            0,
            flags,
            None,
            Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
            &mut sz,
        );
    }
    if ret != 0 {
        return map;
    }
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !p.is_null() {
        let a = &*p;
        let key = normalize_adapter_name(&pstr_to_string(a.AdapterName));
        let mut v4: Vec<String> = Vec::new();
        let mut v6: Vec<String> = Vec::new();
        let mut u = a.FirstUnicastAddress;
        while !u.is_null() {
            let ua = &*u;
            let sa = ua.Address.lpSockaddr;
            if !sa.is_null() {
                if (*sa).sa_family == AF_INET {
                    let sin = &*(sa as *const SOCKADDR_IN);
                    let ip = Ipv4Addr::from(sin.sin_addr.S_un.S_addr.to_ne_bytes());
                    if !ip.is_link_local() && !ip.is_loopback() && !v4.contains(&ip.to_string()) {
                        v4.push(ip.to_string());
                    }
                } else if (*sa).sa_family == AF_INET6 {
                    let sin6 = &*(sa as *const SOCKADDR_IN6);
                    let ip = Ipv6Addr::from(sin6.sin6_addr.u.Byte);
                    if !is_link_local_v6(&ip) && !ip.is_loopback() && v6.len() < 3 {
                        let s = ip.to_string();
                        if !v6.contains(&s) {
                            v6.push(s);
                        }
                    }
                }
            }
            u = ua.Next;
        }
        let mut ips = v4;
        ips.extend(v6);
        map.insert(key, ips);
        p = a.Next;
    }
    map
}

fn phy_name(t: i32) -> String {
    match t {
        1 => "FHSS".into(),
        2 => "DSSS".into(),
        3 => "IrDA".into(),
        4 => "802.11a".into(),
        5 => "802.11b".into(),
        6 => "802.11g".into(),
        7 => "Wi-Fi 4 (802.11n)".into(),
        8 => "Wi-Fi 5 (802.11ac)".into(),
        9 => "802.11ad".into(),
        10 => "Wi-Fi 6 (802.11ax)".into(),
        11 => "Wi-Fi 7 (802.11be)".into(),
        _ => format!("PHY {t}"),
    }
}

#[derive(Clone, Default)]
struct BssExtra {
    bssid: String,
    band: String,
    band_g: u8,
    channel: u32,
    freq_mhz: u32,
    rssi: i32,
}

static BSS_CACHE: OnceLock<Mutex<HashMap<String, (Instant, BssExtra)>>> = OnceLock::new();

unsafe fn query_bss_extra(handle: HANDLE, guid: &GUID, want_bssid: &[u8; 6]) -> Option<BssExtra> {
    let mut bss: *mut WLAN_BSS_LIST = ptr::null_mut();
    if WlanGetNetworkBssList(handle, guid, None, dot11_BSS_type_any, false, None, &mut bss) != 0
        || bss.is_null()
    {
        return None;
    }
    let bn = (*bss).dwNumberOfItems as usize;
    let entries = slice::from_raw_parts((*bss).wlanBssEntries.as_ptr(), bn);
    let mut found = None;
    for e in entries {
        if &e.dot11Bssid == want_bssid {
            let freq_khz = e.ulChCenterFrequency;
            let freq_mhz = (freq_khz / 1000) as u32;
            let (band, band_g, channel) = if freq_khz >= 5_925_000 {
                ("6 GHz".to_string(), 6u8, freq_mhz.saturating_sub(5950) / 5)
            } else if freq_khz >= 4_900_000 {
                ("5 GHz".to_string(), 5u8, freq_mhz.saturating_sub(5000) / 5)
            } else if freq_khz > 0 {
                ("2.4 GHz".to_string(), 24u8, freq_mhz.saturating_sub(2407) / 5)
            } else {
                (String::new(), 0u8, 0u32)
            };
            found = Some(BssExtra {
                bssid: want_bssid
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(":"),
                band,
                band_g,
                channel,
                freq_mhz,
                rssi: e.lRssi,
            });
            break;
        }
    }
    WlanFreeMemory(bss as _);
    found
}

unsafe fn query_wifi_map() -> HashMap<String, WifiInfo> {
    let mut map: HashMap<String, WifiInfo> = HashMap::new();
    let mut negotiated = 0u32;
    let mut handle = HANDLE::default();
    if WlanOpenHandle(2, None, &mut negotiated, &mut handle) != 0 {
        return map;
    }
    let mut list: *mut WLAN_INTERFACE_INFO_LIST = ptr::null_mut();
    if WlanEnumInterfaces(handle, None, &mut list) != 0 || list.is_null() {
        WlanCloseHandle(handle, None);
        return map;
    }
    let n = (*list).dwNumberOfItems as usize;
    let items = slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), n);
    for it in items {
        let key = guid_key(&it.InterfaceGuid);
        if it.isState != wlan_interface_state_connected {
            continue;
        }
        let mut size = 0u32;
        let mut data: *mut c_void = ptr::null_mut();
        let r = WlanQueryInterface(
            handle,
            &it.InterfaceGuid,
            wlan_intf_opcode_current_connection,
            None,
            &mut size,
            &mut data,
            None,
        );
        if r != 0 || data.is_null() {
            continue;
        }
        let ca = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
        let assoc = &ca.wlanAssociationAttributes;
        let slen = (assoc.dot11Ssid.uSSIDLength as usize).min(32);
        let ssid = String::from_utf8_lossy(&assoc.dot11Ssid.ucSSID[..slen]).to_string();
        let bssid: String = assoc
            .dot11Bssid
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":");
        let profile = w16_trim(&ca.strProfileName);
        let security = if ca.wlanSecurityAttributes.bSecurityEnabled.0 != 0 {
            "已加密".to_string()
        } else {
            "开放".to_string()
        };
        let mut info = WifiInfo {
            ssid,
            bssid: bssid.clone(),
            signal: assoc.wlanSignalQuality,
            rssi: 0,
            band: String::new(),
            band_g: 0,
            channel: 0,
            freq_mhz: 0,
            phy: phy_name(assoc.dot11PhyType.0),
            rx_mbps: assoc.ulRxRate as f64 / 1000.0,
            tx_mbps: assoc.ulTxRate as f64 / 1000.0,
            security,
            profile,
        };
        WlanFreeMemory(data);

        let mut size2 = 0u32;
        let mut d2: *mut c_void = ptr::null_mut();
        if WlanQueryInterface(
            handle,
            &it.InterfaceGuid,
            wlan_intf_opcode_rssi,
            None,
            &mut size2,
            &mut d2,
            None,
        ) == 0
            && !d2.is_null()
        {
            info.rssi = *(d2 as *const i32);
            WlanFreeMemory(d2);
        }

        // 频段/信道来自 BssList：WLAN 服务对该查询有节流（短时间多次调用会失败），
        // 因此按网卡缓存 8 秒，未过期时直接复用上次结果。
        let extra = {
            let cache = BSS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
            let mut g = cache.lock().unwrap();
            let hit: Option<BssExtra> = match g.get(&key) {
                Some((until, e)) if Instant::now() < *until => Some(e.clone()),
                _ => None,
            };
            match hit {
                Some(e) => Some(e),
                None => {
                    let got = query_bss_extra(handle, &it.InterfaceGuid, &assoc.dot11Bssid);
                    // 成功缓存 15 秒，失败 4 秒后重试：WLAN 对 BssList 查询有全局节流，
                    // 多张无线网卡时频繁重试会互相抢占配额，反而都拿不到
                    let ttl = if got.is_some() { 15 } else { 4 };
                    g.insert(
                        key.clone(),
                        (Instant::now() + std::time::Duration::from_secs(ttl), got.clone().unwrap_or_default()),
                    );
                    got
                }
            }
        };
        if let Some(e) = extra {
            if e.bssid == info.bssid {
                info.band = e.band;
                info.band_g = e.band_g;
                info.channel = e.channel;
                info.freq_mhz = e.freq_mhz;
                if info.rssi == 0 {
                    info.rssi = e.rssi;
                }
            }
        }
        map.insert(key, info);
    }
    WlanFreeMemory(list as _);
    WlanCloseHandle(handle, None);
    map
}

/// 列出当前有效（非 filter / loopback / tunnel）网络接口
pub unsafe fn list_ifaces_raw() -> Vec<RawIface> {
    let mut out: Vec<RawIface> = Vec::new();
    let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
    if GetIfTable2(&mut table).0 != 0 || table.is_null() {
        return out;
    }
    let n = (*table).NumEntries as usize;
    let rows = slice::from_raw_parts((*table).Table.as_ptr(), n);
    let mut raws: Vec<RawIface> = Vec::new();
    for r in rows {
        let flags = r.InterfaceAndOperStatusFlags._bitfield;
        if flags & 0x02 != 0 {
            continue; // filter interface（WFP / QoS 等）
        }
        if r.Type == 24 || r.Type == 131 {
            continue; // loopback / tunnel
        }
        let alias = w16_trim(&r.Alias);
        let desc = w16_trim(&r.Description);
        if alias.starts_with("vSwitch (") {
            continue;
        }
        let bad = [
            "WAN Miniport",
            "Kernel Debug",
            "Wi-Fi Direct Virtual Adapter",
            "Virtual Switch Extension Adapter",
            "Teredo",
            "IP-HTTPS",
            "6to4",
        ];
        if bad.iter().any(|b| desc.contains(b)) {
            continue;
        }
        let mut mac = String::new();
        let mac_len = (r.PhysicalAddressLength as usize).min(6);
        if mac_len > 0 {
            mac = r.PhysicalAddress[..mac_len]
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(":");
        }
        let oper_up = r.OperStatus.0 == 1; // IfOperStatusUp
        let hardware = flags & 0x01 != 0; // HardwareInterface
        let kind = if r.Type == 71 {
            "wifi"
        } else if r.Type == 6 {
            if desc.contains("Virtual") || desc.contains("vEthernet") || desc.contains("VNIC") {
                "virtual"
            } else {
                "ethernet"
            }
        } else {
            "other"
        };
        raws.push(RawIface {
            index: r.InterfaceIndex,
            name: alias,
            description: desc,
            if_type: r.Type,
            kind: kind.into(),
            oper_up,
            hardware,
            rx_bytes: r.InOctets,
            tx_bytes: r.OutOctets,
            rx_link_bps: r.ReceiveLinkSpeed,
            tx_link_bps: r.TransmitLinkSpeed,
            mac,
            guid: guid_key(&r.InterfaceGuid),
            ips: Vec::new(),
            wifi: None,
        });
    }
    FreeMibTable(table as _);

    let ips = adapter_ips();
    let wifi = query_wifi_map();
    for mut it in raws {
        if let Some(v) = ips.get(&it.guid) {
            it.ips = v.clone();
        }
        if let Some(w) = wifi.get(&it.guid) {
            it.wifi = Some(w.clone());
        }
        out.push(it);
    }
    out
}