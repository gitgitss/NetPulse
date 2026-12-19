use std::ffi::c_void;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::slice;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Networking::WinSock::*;

#[derive(Clone, Debug)]
pub struct ConnInfo {
    pub proto: &'static str, // "TCP" | "UDP"
    pub family: u8,          // 4 | 6
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: String,
    pub remote_port: u16,
    pub state: String,
    pub pid: u32,
}

fn tcp_state_name(state: u32) -> &'static str {
    // 系统表里的 MIB_TCP_STATE 从 1 开始（1 = CLOSED），所以索引要减 1
    const NAMES: [&str; 12] = [
        "CLOSED",
        "LISTEN",
        "SYN_SENT",
        "SYN_RCVD",
        "ESTABLISHED",
        "FIN_WAIT1",
        "FIN_WAIT2",
        "CLOSE_WAIT",
        "CLOSING",
        "LAST_ACK",
        "TIME_WAIT",
        "DELETE_TCB",
    ];
    let idx = state.saturating_sub(1) as usize;
    NAMES.get(idx).copied().unwrap_or("UNKNOWN")
}

fn tcp4_table() -> Option<Vec<ConnInfo>> {
    let mut out = Vec::new();
    unsafe {
        for _ in 0..2 {
            let mut size = 0u32;
            let ret = GetExtendedTcpTable(None, &mut size, false, AF_INET.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0);
            if ret != 122 && ret != 0 {
                return Some(out);
            }
            let mut buf = vec![0u8; (size as usize).max(4)];
            let ret = GetExtendedTcpTable(
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut size,
                false,
                AF_INET.0 as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            );
            if ret == 122 {
                continue;
            }
            if ret != 0 {
                return Some(out);
            }
            let n = *(buf.as_ptr() as *const u32) as usize;
            let rows = slice::from_raw_parts(buf.as_ptr().add(4) as *const MIB_TCPROW_OWNER_PID, n);
            for r in rows {
                out.push(ConnInfo {
                    proto: "TCP",
                    family: 4,
                    local_addr: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(),
                    local_port: u16::from_be((r.dwLocalPort & 0xffff) as u16),
                    remote_addr: Ipv4Addr::from(r.dwRemoteAddr.to_ne_bytes()).to_string(),
                    remote_port: u16::from_be((r.dwRemotePort & 0xffff) as u16),
                    state: tcp_state_name(r.dwState).to_string(),
                    pid: r.dwOwningPid,
                });
            }
            break;
        }
    }
    Some(out)
}

fn tcp6_table() -> Option<Vec<ConnInfo>> {
    let mut out = Vec::new();
    unsafe {
        for _ in 0..2 {
            let mut size = 0u32;
            let _ = GetExtendedTcpTable(None, &mut size, false, AF_INET6.0 as u32, TCP_TABLE_OWNER_PID_ALL, 0);
            let mut buf = vec![0u8; (size as usize).max(4)];
            let ret = GetExtendedTcpTable(
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut size,
                false,
                AF_INET6.0 as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            );
            if ret == 122 {
                continue;
            }
            if ret != 0 {
                return Some(out);
            }
            let n = *(buf.as_ptr() as *const u32) as usize;
            let rows = slice::from_raw_parts(buf.as_ptr().add(4) as *const MIB_TCP6ROW_OWNER_PID, n);
            for r in rows {
                out.push(ConnInfo {
                    proto: "TCP",
                    family: 6,
                    local_addr: Ipv6Addr::from(r.ucLocalAddr).to_string(),
                    local_port: u16::from_be((r.dwLocalPort & 0xffff) as u16),
                    remote_addr: Ipv6Addr::from(r.ucRemoteAddr).to_string(),
                    remote_port: u16::from_be((r.dwRemotePort & 0xffff) as u16),
                    state: tcp_state_name(r.dwState).to_string(),
                    pid: r.dwOwningPid,
                });
            }
            break;
        }
    }
    Some(out)
}

fn udp4_table() -> Option<Vec<ConnInfo>> {
    let mut out = Vec::new();
    unsafe {
        for _ in 0..2 {
            let mut size = 0u32;
            let _ = GetExtendedUdpTable(None, &mut size, false, AF_INET.0 as u32, UDP_TABLE_OWNER_PID, 0);
            let mut buf = vec![0u8; (size as usize).max(4)];
            let ret = GetExtendedUdpTable(
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut size,
                false,
                AF_INET.0 as u32,
                UDP_TABLE_OWNER_PID,
                0,
            );
            if ret == 122 {
                continue;
            }
            if ret != 0 {
                return Some(out);
            }
            let n = *(buf.as_ptr() as *const u32) as usize;
            let rows = slice::from_raw_parts(buf.as_ptr().add(4) as *const MIB_UDPROW_OWNER_PID, n);
            for r in rows {
                out.push(ConnInfo {
                    proto: "UDP",
                    family: 4,
                    local_addr: Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()).to_string(),
                    local_port: u16::from_be((r.dwLocalPort & 0xffff) as u16),
                    remote_addr: String::new(),
                    remote_port: 0,
                    state: "—".to_string(),
                    pid: r.dwOwningPid,
                });
            }
            break;
        }
    }
    Some(out)
}

fn udp6_table() -> Option<Vec<ConnInfo>> {
    let mut out = Vec::new();
    unsafe {
        for _ in 0..2 {
            let mut size = 0u32;
            let _ = GetExtendedUdpTable(None, &mut size, false, AF_INET6.0 as u32, UDP_TABLE_OWNER_PID, 0);
            let mut buf = vec![0u8; (size as usize).max(4)];
            let ret = GetExtendedUdpTable(
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut size,
                false,
                AF_INET6.0 as u32,
                UDP_TABLE_OWNER_PID,
                0,
            );
            if ret == 122 {
                continue;
            }
            if ret != 0 {
                return Some(out);
            }
            let n = *(buf.as_ptr() as *const u32) as usize;
            let rows = slice::from_raw_parts(buf.as_ptr().add(4) as *const MIB_UDP6ROW_OWNER_PID, n);
            for r in rows {
                out.push(ConnInfo {
                    proto: "UDP",
                    family: 6,
                    local_addr: Ipv6Addr::from(r.ucLocalAddr).to_string(),
                    local_port: u16::from_be((r.dwLocalPort & 0xffff) as u16),
                    remote_addr: String::new(),
                    remote_port: 0,
                    state: "—".to_string(),
                    pid: r.dwOwningPid,
                });
            }
            break;
        }
    }
    Some(out)
}

/// 当前系统 TCP/UDP 连接表快照
pub fn list_connections() -> Vec<ConnInfo> {
    let mut v = Vec::new();
    if let Some(t) = tcp4_table() {
        v.extend(t);
    }
    if let Some(t) = tcp6_table() {
        v.extend(t);
    }
    if let Some(t) = udp4_table() {
        v.extend(t);
    }
    if let Some(t) = udp6_table() {
        v.extend(t);
    }
    v
}