use crate::util::{now_ms, w};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, UNICODE_STRING};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::ProcessStatus::EnumProcesses;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONWARNING, MB_YESNO};

const CACHE_TTL_MS: u64 = 15_000;
/// 进程退出后保留上次已知进程名的时长：连接页「近期」流与 TIME_WAIT 行仍能显示原进程名，
/// 而不是退回「进程 <pid>」。PID 被复用后若查到新进程会立即覆盖缓存。
const DEAD_NAME_TTL_MS: u64 = 10 * 60 * 1000;
static CACHE: LazyLock<Mutex<HashMap<u32, (String, u64)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static ALIVE_PIDS: LazyLock<Mutex<HashSet<u32>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

// 进程名快照兜底：OpenProcess 因权限（系统进程 / 提权进程）失败时，用 Toolhelp 快照拿 exe 名
static SNAP_CACHE: LazyLock<Mutex<(u64, HashMap<u32, String>)>> = LazyLock::new(|| Mutex::new((0, HashMap::new())));

unsafe fn toolhelp_process_map() -> HashMap<u32, String> {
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

#[cfg(target_pointer_width = "64")]
#[repr(C)]
struct SystemProcessInfoPrefix {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UNICODE_STRING,
    base_priority: i32,
    unique_process_id: usize,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<SystemProcessInfoPrefix>() == 0x58);
    assert!(std::mem::offset_of!(SystemProcessInfoPrefix, image_name) == 0x38);
    assert!(std::mem::offset_of!(SystemProcessInfoPrefix, unique_process_id) == 0x50);
};

type NtQuerySystemInformationFn =
    unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;

/// 通过 NtQuerySystemInformation(SystemProcessInformation) 快速枚举全部进程 PID→短名。
/// 相比 Toolhelp 快照耗时低一个数量级，适合采样线程高频刷新名称历史；失败时由调用方回退 Toolhelp。
#[cfg(target_pointer_width = "64")]
unsafe fn fast_process_map() -> Option<HashMap<u32, String>> {
    const NTDLL: &[u16] = &[110, 116, 100, 108, 108, 46, 100, 108, 108, 0];
    let ntdll = GetModuleHandleW(PCWSTR(NTDLL.as_ptr())).ok()?;
    let raw = GetProcAddress(ntdll, PCSTR(b"NtQuerySystemInformation\0".as_ptr()))?;
    let query: NtQuerySystemInformationFn = std::mem::transmute(raw);

    let mut cap = 1usize << 20;
    let mut buf = vec![0usize; cap / std::mem::size_of::<usize>()];
    let mut ret_len = 0u32;
    let mut status = query(5, buf.as_mut_ptr() as *mut c_void, cap as u32, &mut ret_len);
    if status == 0xC0000004u32 as i32 {
        cap = (ret_len as usize + 65536 + 7) & !7;
        buf = vec![0usize; cap / std::mem::size_of::<usize>()];
        status = query(5, buf.as_mut_ptr() as *mut c_void, cap as u32, &mut ret_len);
    }
    if status != 0 {
        return None;
    }
    let total = (ret_len as usize).min(buf.len() * std::mem::size_of::<usize>());
    let mut out = HashMap::new();
    let mut off = 0usize;
    let pfx = std::mem::size_of::<SystemProcessInfoPrefix>();
    while off + pfx <= total {
        let info = &*((buf.as_ptr() as *const u8).add(off) as *const SystemProcessInfoPrefix);
        let name_len = info.image_name.Length as usize;
        let ptr = info.image_name.Buffer.0;
        if name_len >= 2 && !ptr.is_null() {
            let units = std::slice::from_raw_parts(ptr, name_len / 2);
            let full = String::from_utf16_lossy(units);
            let full = full.trim_end_matches('\0');
            let base = full.rsplit('\\').next().unwrap_or(full);
            let pid = info.unique_process_id as u32;
            if !base.is_empty() && pid != 0 && pid != 4 {
                out.insert(pid, base.to_string());
            }
        }
        let next = info.next_entry_offset as usize;
        if next == 0 || next > total.saturating_sub(off) {
            break;
        }
        off += next;
    }
    Some(out)
}

#[cfg(not(target_pointer_width = "64"))]
unsafe fn fast_process_map() -> Option<HashMap<u32, String>> {
    None
}

unsafe fn build_snapshot_map() -> HashMap<u32, String> {
    match fast_process_map() {
        Some(m) if !m.is_empty() => m,
        _ => toolhelp_process_map(),
    }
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

fn enumerate_pids() -> Vec<u32> {
    let mut buf = vec![0u32; 4096];
    loop {
        let mut needed = 0u32;
        let cap_bytes = (buf.len() * std::mem::size_of::<u32>()) as u32;
        if unsafe { EnumProcesses(buf.as_mut_ptr(), cap_bytes, &mut needed) }.is_err() {
            return Vec::new();
        }
        let count = needed as usize / std::mem::size_of::<u32>();
        if count < buf.len() {
            buf.truncate(count);
            return buf;
        }
        buf = vec![0u32; buf.len() * 2];
    }
}

/// 枚举当前所有进程并刷新名称缓存。由后台线程每 100ms 用 EnumProcesses 快速轮询 PID
/// （单次约 0.02ms），只对新出现的 PID 查询名称：短命进程（哪怕存活一两百毫秒）也能在退出前
/// 留下进程名，连接页「近期」与 TIME_WAIT 不会退回「进程 <pid>」；PID 被复用时会重新覆盖旧名。
pub fn refresh_process_names() {
    let pids = enumerate_pids();
    if pids.is_empty() {
        return;
    }
    let mut new_pids: Vec<u32>;
    let first_scan;
    {
        let mut alive = ALIVE_PIDS.lock().unwrap();
        first_scan = alive.is_empty();
        new_pids = if first_scan {
            pids.iter()
                .copied()
                .filter(|p| *p > 4)
                .collect()
        } else {
            pids.iter()
                .copied()
                .filter(|p| *p > 4 && !alive.contains(p))
                .collect()
        };
        alive.clear();
        alive.extend(pids.iter().copied());
    }
    let now = now_ms();
    // 刷新仍在运行进程的最后存活时间（用于进程退出后的名称保留窗口）
    if let Ok(mut c) = CACHE.lock() {
        for p in &pids {
            if let Some(e) = c.get_mut(p) {
                e.1 = now;
            }
        }
    }
    if first_scan {
        let map = unsafe { build_snapshot_map() };
        if let Ok(mut c) = CACHE.lock() {
            for (pid, name) in map {
                if pid > 4 {
                    c.insert(pid, (name, now));
                }
            }
        }
        return;
    }
    if new_pids.is_empty() {
        return;
    }
    // 只对新 PID 逐个查名；遇到无权限进程再回退一次完整快照
    let mut missing = Vec::new();
    for pid in new_pids.drain(..) {
        if let Some(n) = unsafe { query_name(pid) } {
            if let Ok(mut c) = CACHE.lock() {
                c.insert(pid, (n, now));
            }
        } else {
            missing.push(pid);
        }
    }
    if !missing.is_empty() {
        let map = unsafe { build_snapshot_map() };
        if let Ok(mut c) = CACHE.lock() {
            for pid in missing {
                if let Some(name) = map.get(&pid) {
                    c.insert(pid, (name.clone(), now));
                }
            }
        }
    }
}

/// 后台进程名跟踪线程（约 100ms 轮询一次）。
pub fn spawn_name_tracker() {
    std::thread::spawn(|| loop {
        refresh_process_names();
        std::thread::sleep(Duration::from_millis(100));
    });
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
    let cached = CACHE.lock().ok().and_then(|c| c.get(&pid).cloned());
    if let Some((n, t)) = &cached {
        if now.saturating_sub(*t) < CACHE_TTL_MS {
            return Some(n.clone());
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
            if let Some(n) = snapshot_name(pid) {
                if let Ok(mut c) = CACHE.lock() {
                    c.insert(pid, (n.clone(), now));
                }
                return Some(n);
            }
            // 进程已退出：短时间内继续使用上次缓存的进程名（供近期连接 / TIME_WAIT 展示）
            if let Some((n, t)) = cached {
                if now.saturating_sub(t) < DEAD_NAME_TTL_MS {
                    return Some(n);
                }
            }
            None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_snapshot_contains_self() {
        let map = unsafe { fast_process_map() }.unwrap_or_default();
        assert!(!map.is_empty(), "进程快照为空");
        assert!(
            map.get(&std::process::id()).is_some_and(|n| !n.is_empty()),
            "进程快照未包含当前进程"
        );
    }

    #[test]
    fn process_tracker_tracks_self() {
        refresh_process_names();
        assert!(
            proc_name_opt(std::process::id()).is_some_and(|n| !n.is_empty()),
            "刷新后缓存未包含当前进程"
        );
    }
}