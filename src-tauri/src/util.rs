use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn now_secs() -> i64 {
    (now_ms() / 1000) as i64
}

/// 字节计数对（rx = 接收，tx = 发送）
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Pair {
    pub rx: u64,
    pub tx: u64,
}

impl Pair {
    pub fn add(&mut self, o: &Pair) {
        self.rx = self.rx.saturating_add(o.rx);
        self.tx = self.tx.saturating_add(o.tx);
    }
    pub fn add_rx_tx(&mut self, rx: u64, tx: u64) {
        self.rx = self.rx.saturating_add(rx);
        self.tx = self.tx.saturating_add(tx);
    }
    pub fn total(&self) -> u64 {
        self.rx.saturating_add(self.tx)
    }
}

/// 局域网 / 外网 分流计数
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Split {
    pub lan: Pair,
    pub wan: Pair,
}

impl Split {
    pub fn add(&mut self, o: &Split) {
        self.lan.add(&o.lan);
        self.wan.add(&o.wan);
    }
    pub fn add_side(&mut self, lan: bool, rx: u64, tx: u64) {
        if lan {
            self.lan.add_rx_tx(rx, tx);
        } else {
            self.wan.add_rx_tx(rx, tx);
        }
    }
    pub fn side(&self, lan: bool) -> Pair {
        if lan {
            self.lan
        } else {
            self.wan
        }
    }
    pub fn total(&self) -> Pair {
        let mut p = self.lan;
        p.add(&self.wan);
        p
    }
    pub fn is_zero(&self) -> bool {
        self.lan.rx == 0 && self.lan.tx == 0 && self.wan.rx == 0 && self.wan.tx == 0
    }
}

/// UTF-16 数组（带结尾 0）转 String
pub fn w16_trim(a: &[u16]) -> String {
    let end = a.iter().position(|&c| c == 0).unwrap_or(a.len());
    String::from_utf16_lossy(&a[..end])
}

/// Rust 字符串转以 0 结尾的 UTF-16
pub fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let d = base.join("NetPulse");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn is_admin() -> bool {
    unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() }
}

/// 用 "runas" 动词重新启动自身（UAC 提权）。返回 true 表示新进程已拉起，当前进程应退出。
pub fn try_elevate() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut cmdline = format!("\"{}\"", exe.display());
    for a in std::env::args().skip(1) {
        cmdline.push(' ');
        if a.contains(' ') || a.contains('"') {
            cmdline.push('"');
            cmdline.push_str(&a.replace('"', "\\\""));
            cmdline.push('"');
        } else {
            cmdline.push_str(&a);
        }
    }
    let verb = w("runas");
    let file = w(&exe.display().to_string());
    let params = w(&cmdline);
    let r = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            None,
            SW_SHOWNORMAL,
        )
    };
    r.0 as isize > 32
}

pub fn open_folder(path: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let verb = w("open");
    let file = w(path);
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// 读取系统强调色（HKCU\Software\Microsoft\Windows\DWM\AccentColor，0xAABBGGRR）→ "#RRGGBB"
pub fn read_accent() -> String {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let sub = w("Software\\Microsoft\\Windows\\DWM");
    let val = w("AccentColor");
    let mut data: u32 = 0;
    let mut size: u32 = 4;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if rc.0 != 0 {
        return "#0078d4".into();
    }
    let r = data & 0xff;
    let g = (data >> 8) & 0xff;
    let b = (data >> 16) & 0xff;
    format!("#{:02x}{:02x}{:02x}", r, g, b)
}

pub fn is_virtual_gpu_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "virtual",
        "remote",
        "basic display",
        "indirect",
        "parsec",
        "gameviewer",
        "spacedesk",
        "mirror",
        "iddsampledriver",
        "meta display",
        "oray",
        "sunlogin",
        "todesk",
    ]
    .iter()
    .any(|k| n.contains(k))
}

/// 枚举本机实体显示适配器名称（读取显示类注册表项的 DriverDesc，过滤虚拟/远程显示适配器），用于设置页展示检测到的 GPU
pub fn list_gpus() -> Vec<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut out: Vec<String> = Vec::new();
    for i in 0..32 {
        let sub = format!(
            "SYSTEM\\CurrentControlSet\\Control\\Class\\{{4d36e968-e325-11ce-bfc1-08002be10318}}\\{:04}",
            i
        );
        let sub_w = w(&sub);
        let val_w = w("DriverDesc");
        let mut buf = [0u16; 512];
        let mut size: u32 = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(sub_w.as_ptr()),
                PCWSTR(val_w.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
                Some(&mut size),
            )
        };
        if rc.0 != 0 {
            continue;
        }
        let name = w16_trim(&buf).trim().to_string();
        if name.is_empty()
            || is_virtual_gpu_name(&name)
            || out.iter().any(|x| x.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        out.push(name);
    }
    out
}

/// 速率格式化（用于托盘提示），bytes/s → "1.2 MB/s"
#[allow(dead_code)]
pub fn fmt_rate(bytes_per_s: f64, binary: bool) -> String {
    let unit = if binary { 1024.0 } else { 1000.0 };
    let units = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut v = bytes_per_s.max(0.0);
    let mut i = 0;
    while v >= unit && i < units.len() - 1 {
        v /= unit;
        i += 1;
    }
    if i == 0 {
        format!("{:.0} {}", v, units[i])
    } else if v >= 100.0 {
        format!("{:.0} {}", v, units[i])
    } else if v >= 10.0 {
        format!("{:.1} {}", v, units[i])
    } else {
        format!("{:.2} {}", v, units[i])
    }
}

/// 字节数格式化（用于历史统计文本）
pub fn fmt_bytes(bytes: u64, binary: bool) -> String {
    let unit = if binary { 1024.0 } else { 1000.0 };
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= unit && i < units.len() - 1 {
        v /= unit;
        i += 1;
    }
    if i == 0 {
        format!("{:.0} {}", v, units[i])
    } else if v >= 100.0 {
        format!("{:.0} {}", v, units[i])
    } else if v >= 10.0 {
        format!("{:.1} {}", v, units[i])
    } else {
        format!("{:.2} {}", v, units[i])
    }
}