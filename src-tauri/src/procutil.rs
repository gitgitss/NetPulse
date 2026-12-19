use crate::util::{now_ms, w};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use windows::core::PCWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONWARNING, MB_YESNO};

const CACHE_TTL_MS: u64 = 15_000;
static CACHE: LazyLock<Mutex<HashMap<u32, (String, u64)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

// 进程名快照兜底：OpenProcess 因权限（系统进程 / 提权进程）失败时，用 Toolhelp 快照拿 exe 名
static SNAP_CACHE: LazyLock<Mutex<(u64, HashMap<u32, String>)>> = LazyLock::new(|| Mutex::new((0, HashMap::new())));

unsafe fn build_snapshot_map() -> HashMap<u32, String> {
    let mut out = HashMap::new();
    let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
        return out;
    };
    let mut pe = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if Process32FirstW(snap, &mut pe).is_ok() {
        loop {
            let len = pe
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(pe.szExeFile.len());
            if len > 0 {
                out.insert(pe.th32ProcessID, String::from_utf16_lossy(&pe.szExeFile[..len]));
            }
            if Process32NextW(snap, &mut pe).is_err() {
                break;
            }
        }
    }
    let _ = CloseHandle(snap);
    out
}

fn snapshot_name(pid: u32) -> Option<String> {
    let now = now_ms();
    if let Ok(mut g) = SNAP_CACHE.lock() {
        if g.0 == 0 || now.saturating_sub(g.0) > 5_000 {
            *g = (now, unsafe { build_snapshot_map() });
        }
        return g.1.get(&pid).cloned();
    }
    None
}

unsafe fn query_name(pid: u32) -> Option<String> {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 520];
    let mut size = buf.len() as u32;
    let r = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), windows::core::PWSTR(buf.as_mut_ptr()), &mut size);
    let _ = CloseHandle(h);
    if r.is_ok() && size > 0 {
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        let base = full.rsplit('\\').next().unwrap_or(&full).to_string();
        Some(base)
    } else {
        None
    }
}

/// 进程短名（带 15s 缓存）。进程已退出且无缓存时返回 None。
pub fn proc_name_opt(pid: u32) -> Option<String> {
    if pid == 0 {
        return Some("System Idle Process".into());
    }
    if pid == 4 {
        return Some("System".into());
    }
    let now = now_ms();
    if let Ok(c) = CACHE.lock() {
        if let Some((n, t)) = c.get(&pid) {
            if now.saturating_sub(*t) < CACHE_TTL_MS {
                return Some(n.clone());
            }
        }
    }
    match unsafe { query_name(pid) } {
        Some(n) => {
            if let Ok(mut c) = CACHE.lock() {
                c.insert(pid, (n.clone(), now));
            }
            Some(n)
        }
        None => {
            let n = snapshot_name(pid)?;
            if let Ok(mut c) = CACHE.lock() {
                c.insert(pid, (n.clone(), now));
            }
            Some(n)
        }
    }
}

/// 进程短名；查不到时返回 "进程 <pid>"（用于连接明细等需要占位的场景）
pub fn proc_name(pid: u32) -> String {
    proc_name_opt(pid).unwrap_or_else(|| format!("进程 {pid}"))
}

/// 是否能用 TerminateProcess 结束（排除系统关键 PID 与自身）
pub fn can_kill(pid: u32) -> bool {
    pid > 8 && pid != std::process::id()
}

/// 结束进程（调用方应先确认）
pub fn kill_pid(pid: u32) -> Result<(), String> {
    if !can_kill(pid) {
        return Err("不能结束系统进程或 NetPulse 自身".into());
    }
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, false, pid).map_err(|e| format!("打开进程失败：{e}"))?;
        let r = TerminateProcess(h, 1);
        let _ = CloseHandle(h);
        r.map_err(|e| format!("结束进程失败：{e}"))
    }
}

/// 原生 MessageBox 是/否确认框
pub fn confirm_yes_no(title: &str, text: &str) -> bool {
    let t = w(title);
    let x = w(text);
    let r = unsafe {
        MessageBoxW(
            None,
            PCWSTR(x.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_YESNO | MB_ICONWARNING,
        )
    };
    r == IDYES
}