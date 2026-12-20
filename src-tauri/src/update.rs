//! 应用内更新：查询 GitHub 最新 Release、通过 GitHub 加速源下载更新包并校验，
//! 退出当前进程后由独立 PowerShell 脚本替换/安装并重新启动。

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const REPO: &str = "gitgitss/NetPulse";

/// 内置 GitHub 加速前缀（按顺序尝试，最后回退 GitHub 直连）
const BUILTIN_MIRRORS: [(&str, &str); 3] = [
    ("gh-proxy.org", "https://gh-proxy.org/"),
    ("ghfile.geekertao.top", "https://ghfile.geekertao.top/"),
    ("gh-proxy.com", "https://gh-proxy.com/"),
];

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct UpdateStatus {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    /// idle | checking | up_to_date | available | downloading | ready | installing | error
    pub phase: String,
    pub release_url: String,
    pub release_notes: String,
    pub published_at: String,
    pub asset_name: String,
    pub asset_size: u64,
    pub downloaded: u64,
    pub total_size: u64,
    pub percent: f64,
    pub speed_bps: u64,
    pub source: String,
    pub source_url: String,
    pub error: Option<String>,
    /// installed：通过 NSIS 安装包静默更新；portable：直接替换自身 exe
    pub install_mode: String,
    #[serde(skip)]
    pub asset_url: String,
    #[serde(skip)]
    pub asset_digest: Option<String>,
    #[serde(skip)]
    pub ready_path: Option<PathBuf>,
}

impl UpdateStatus {
    fn new() -> Self {
        Self {
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            latest_version: String::new(),
            has_update: false,
            phase: "idle".into(),
            release_url: String::new(),
            release_notes: String::new(),
            published_at: String::new(),
            asset_name: String::new(),
            asset_size: 0,
            downloaded: 0,
            total_size: 0,
            percent: 0.0,
            speed_bps: 0,
            source: String::new(),
            source_url: String::new(),
            error: None,
            install_mode: detect_install_mode(),
            asset_url: String::new(),
            asset_digest: None,
            ready_path: None,
        }
    }
}

static STATUS: OnceLock<Mutex<UpdateStatus>> = OnceLock::new();
static CHECKING: AtomicBool = AtomicBool::new(false);
static DOWNLOADING: AtomicBool = AtomicBool::new(false);
static INSTALLING: AtomicBool = AtomicBool::new(false);

fn status_lock() -> &'static Mutex<UpdateStatus> {
    STATUS.get_or_init(|| Mutex::new(UpdateStatus::new()))
}

pub fn status() -> UpdateStatus {
    status_lock().lock().unwrap().clone()
}

fn update_dir() -> PathBuf {
    std::env::temp_dir().join("NetPulseUpdate")
}

fn detect_install_mode() -> String {
    let exe = std::env::current_exe().ok();
    let data = crate::util::data_dir();
    if let Some(exe) = exe {
        if let Some(parent) = exe.parent() {
            let a = parent.to_string_lossy().replace('/', "\\").to_lowercase();
            let b = data.to_string_lossy().replace('/', "\\").to_lowercase();
            if a == b || parent.join("uninstall.exe").exists() {
                return "installed".into();
            }
        }
    }
    "portable".into()
}

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))
}

fn asset_name_for(version: &str, mode: &str) -> String {
    if mode == "installed" {
        format!("NetPulse_{version}_x64-setup.exe")
    } else {
        "NetPulse.exe".into()
    }
}

fn default_release_url(version: &str) -> String {
    format!("https://github.com/{REPO}/releases/tag/v{version}")
}

fn default_asset_url(version: &str, asset_name: &str) -> String {
    format!("https://github.com/{REPO}/releases/download/v{version}/{asset_name}")
}

fn parse_version(s: &str) -> (u64, u64, u64) {
    let clean = s.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean
        .split('.')
        .map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>());
    let a = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let b = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let c = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    (a, b, c)
}

fn is_newer(latest: &str, current: &str) -> bool {
    parse_version(latest) > parse_version(current)
}

fn curl_exe() -> String {
    let p = r"C:\Windows\System32\curl.exe";
    if Path::new(p).exists() {
        p.to_string()
    } else {
        "curl".to_string()
    }
}

fn hide_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

fn proxy_env_set() -> bool {
    [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ]
    .iter()
    .any(|k| std::env::var_os(k).is_some())
}

fn normalize_prefix(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return None;
    }
    if !s.starts_with("http://") && !s.starts_with("https://") {
        s = format!("https://{s}");
    }
    if !s.ends_with('/') {
        s.push('/');
    }
    Some(s)
}

/// 生成加速源 + 直连候选；返回 (显示名称, URL 前缀，空前缀代表 GitHub 直连)
fn candidate_sources(custom: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in custom.split(|c| c == ',' || c == ';' || c == '\n' || c == '\r') {
        if let Some(prefix) = normalize_prefix(raw) {
            if seen.insert(prefix.clone()) {
                let name = prefix
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .split('/')
                    .next()
                    .unwrap_or("自定义");
                out.push((format!("自定义加速源 {name}"), prefix));
            }
        }
    }
    for (label, prefix) in BUILTIN_MIRRORS {
        if seen.insert(prefix.to_string()) {
            out.push((format!("{label} 加速源"), prefix.to_string()));
        }
    }
    out.push(("GitHub 直连".into(), String::new()));
    out
}

fn effective_url(url: &str, prefix: &str) -> String {
    if prefix.is_empty() {
        url.to_string()
    } else {
        format!("{prefix}{url}")
    }
}

struct ReleaseInfo {
    version: String,
    release_url: String,
    release_notes: String,
    published_at: String,
    asset_name: String,
    asset_url: String,
    asset_size: u64,
    asset_digest: Option<String>,
}

fn run_curl_json(url: &str) -> Result<Vec<u8>, String> {
    let mut last_err = String::new();
    let variants: Vec<bool> = if proxy_env_set() {
        vec![false, true]
    } else {
        vec![false]
    };
    for no_proxy in variants {
        let mut cmd = Command::new(curl_exe());
        hide_console(&mut cmd);
        cmd.args([
            "-sS",
            "-L",
            "--fail",
            "--ssl-no-revoke",
            "--connect-timeout",
            "8",
            "--max-time",
            "20",
            "-A",
            "NetPulse-Updater",
            "-H",
            "Accept: application/vnd.github+json",
        ]);
        if no_proxy {
            cmd.args(["--noproxy", "*"]);
        }
        cmd.arg(url);
        cmd.stdin(Stdio::null());
        match cmd.output() {
            Ok(out) if out.status.success() && !out.stdout.is_empty() => return Ok(out.stdout),
            Ok(out) => {
                let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
                last_err = if e.is_empty() {
                    format!("HTTP 请求失败（退出码 {:?}）", out.status.code())
                } else {
                    e.lines().last().unwrap_or("").to_string()
                };
            }
            Err(e) => last_err = format!("无法启动 curl：{e}"),
        }
    }
    Err(last_err)
}

fn fetch_latest_tag_fallback(custom: &str) -> Result<String, String> {
    let latest_page = format!("https://github.com/{REPO}/releases/latest");
    let mut last_err = String::new();
    let variants: Vec<bool> = if proxy_env_set() {
        vec![false, true]
    } else {
        vec![false]
    };
    for (label, prefix) in candidate_sources(custom) {
        let url = effective_url(&latest_page, &prefix);
        for &no_proxy in &variants {
            let mut cmd = Command::new(curl_exe());
            hide_console(&mut cmd);
            cmd.args([
                "-sS",
                "-L",
                "--fail",
                "--ssl-no-revoke",
                "--connect-timeout",
                "6",
                "--max-time",
                "15",
                "-A",
                "NetPulse-Updater",
                "-o",
                "NUL",
                "-w",
                "%{url_effective}",
            ]);
            if no_proxy {
                cmd.args(["--noproxy", "*"]);
            }
            cmd.arg(&url);
            cmd.stdin(Stdio::null());
            match cmd.output() {
                Ok(out) if out.status.success() => {
                    let eff = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if let Some(idx) = eff.rfind("/tag/") {
                        let raw = &eff[idx + 5..];
                        let tag = raw
                            .split(|c: char| c == '?' || c == '#' || c == '/' || c.is_whitespace())
                            .next()
                            .unwrap_or("");
                        let ver = tag.trim_start_matches(['v', 'V']);
                        if !ver.is_empty()
                            && ver.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
                        {
                            return Ok(ver.to_string());
                        }
                    }
                    last_err = format!("{label}：未能从跳转地址解析版本号");
                }
                Ok(out) => {
                    let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    last_err = format!(
                        "{label}：{}",
                        if e.is_empty() {
                            "请求失败".to_string()
                        } else {
                            e.lines().last().unwrap_or("请求失败").to_string()
                        }
                    );
                }
                Err(e) => last_err = format!("{label}：无法启动 curl：{e}"),
            }
        }
    }
    Err(format!("检查更新失败：{last_err}"))
}

fn fetch_release(custom: &str) -> Result<ReleaseInfo, String> {
    let mode = detect_install_mode();
    let api_url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    match run_curl_json(&api_url) {
        Ok(bytes) => {
            let v: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|e| format!("GitHub API 返回数据解析失败：{e}"))?;
            let tag = v
                .get("tag_name")
                .and_then(|x| x.as_str())
                .ok_or_else(|| "GitHub API 未返回版本号".to_string())?;
            let version = tag.trim_start_matches(['v', 'V']).to_string();
            if version.is_empty() {
                return Err("GitHub API 返回了空版本号".into());
            }
            let release_url = v
                .get("html_url")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| default_release_url(&version));
            let release_notes = v
                .get("body")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let published_at = v
                .get("published_at")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let asset_name = asset_name_for(&version, &mode);
            let mut asset_url = default_asset_url(&version, &asset_name);
            let mut asset_size = 0u64;
            let mut asset_digest = None;
            if let Some(assets) = v.get("assets").and_then(|x| x.as_array()) {
                if let Some(a) = assets
                    .iter()
                    .find(|a| a.get("name").and_then(|x| x.as_str()) == Some(asset_name.as_str()))
                {
                    if let Some(u) = a.get("browser_download_url").and_then(|x| x.as_str()) {
                        asset_url = u.to_string();
                    }
                    asset_size = a.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
                    asset_digest = a
                        .get("digest")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string());
                }
            }
            Ok(ReleaseInfo {
                version,
                release_url,
                release_notes,
                published_at,
                asset_name,
                asset_url,
                asset_size,
                asset_digest,
            })
        }
        Err(api_err) => {
            // API 不通时，退回通过 GitHub Release 最新页跳转地址解析版本
            match fetch_latest_tag_fallback(custom) {
                Ok(version) => {
                    let asset_name = asset_name_for(&version, &mode);
                    let asset_url = default_asset_url(&version, &asset_name);
                    Ok(ReleaseInfo {
                        version: version.clone(),
                        release_url: default_release_url(&version),
                        release_notes: String::new(),
                        published_at: String::new(),
                        asset_name,
                        asset_url,
                        asset_size: 0,
                        asset_digest: None,
                    })
                }
                Err(tag_err) => Err(format!("{api_err}；{tag_err}")),
            }
        }
    }
}

pub fn check_update(custom_accelerator: &str) -> Result<UpdateStatus, String> {
    if DOWNLOADING.load(Ordering::SeqCst) {
        return Ok(status());
    }
    if CHECKING.swap(true, Ordering::SeqCst) {
        return Ok(status());
    }
    {
        let mut s = status_lock().lock().unwrap();
        if s.phase == "ready" || s.phase == "installing" {
            CHECKING.store(false, Ordering::SeqCst);
            return Ok(s.clone());
        }
        s.phase = "checking".into();
        s.error = None;
        s.latest_version.clear();
        s.has_update = false;
        s.release_url.clear();
        s.release_notes.clear();
        s.published_at.clear();
        s.asset_name.clear();
        s.asset_size = 0;
        s.asset_url.clear();
        s.asset_digest = None;
        s.downloaded = 0;
        s.total_size = 0;
        s.percent = 0.0;
        s.speed_bps = 0;
        s.source.clear();
        s.source_url.clear();
    }

    let res = fetch_release(custom_accelerator);
    CHECKING.store(false, Ordering::SeqCst);
    match res {
        Ok(rel) => {
            let mut s = status_lock().lock().unwrap();
            let current = s.current_version.clone();
            s.latest_version = rel.version.clone();
            s.has_update = is_newer(&rel.version, &current);
            s.phase = if s.has_update {
                "available".into()
            } else {
                "up_to_date".into()
            };
            s.release_url = rel.release_url;
            s.release_notes = clean_notes(&rel.release_notes);
            s.published_at = rel.published_at;
            s.asset_name = rel.asset_name;
            s.asset_size = rel.asset_size;
            s.total_size = rel.asset_size;
            s.asset_url = rel.asset_url;
            s.asset_digest = rel.asset_digest;
            s.downloaded = 0;
            s.percent = 0.0;
            s.speed_bps = 0;
            s.error = None;
            s.source.clear();
            s.source_url.clear();
            s.ready_path = None;
            Ok(s.clone())
        }
        Err(e) => {
            let mut s = status_lock().lock().unwrap();
            s.phase = "error".into();
            s.error = Some(e.clone());
            Err(e)
        }
    }
}

fn clean_notes(raw: &str) -> String {
    // 更新说明只展示纯文本，去掉 Markdown 链接语法噪音并限制长度
    let text = raw
        .replace("\r\n", "\n")
        .replace("**", "")
        .replace("### ", "")
        .replace("## ", "")
        .replace("# ", "");
    let trimmed = text.trim();
    if trimmed.chars().count() > 1600 {
        trimmed.chars().take(1600).collect::<String>() + "…"
    } else {
        trimmed.to_string()
    }
}

pub fn start_download(custom_accelerator: String) -> Result<UpdateStatus, String> {
    if DOWNLOADING.swap(true, Ordering::SeqCst) {
        return Err("更新正在下载中，请稍候".into());
    }
    let plan = {
        let s = status_lock().lock().unwrap();
        if s.phase == "ready" {
            if let Some(p) = &s.ready_path {
                if p.exists() {
                    DOWNLOADING.store(false, Ordering::SeqCst);
                    return Ok(s.clone());
                }
            }
        }
        if !s.has_update || s.latest_version.is_empty() || s.asset_url.is_empty() {
            DOWNLOADING.store(false, Ordering::SeqCst);
            return Err("没有可下载的更新，请先检查更新".into());
        }
        (
            s.latest_version.clone(),
            s.asset_name.clone(),
            s.asset_url.clone(),
            if s.asset_size > 0 {
                s.asset_size
            } else {
                s.total_size
            },
            s.asset_digest.clone(),
            s.install_mode.clone(),
        )
    };
    let initial = {
        let mut s = status_lock().lock().unwrap();
        s.phase = "downloading".into();
        s.downloaded = 0;
        s.speed_bps = 0;
        s.percent = 0.0;
        s.error = None;
        s.source.clear();
        s.source_url.clear();
        s.total_size = plan.3;
        s.clone()
    };

    std::thread::Builder::new()
        .name("netpulse-update".into())
        .spawn(move || {
            let res = do_download(&plan, &custom_accelerator);
            match res {
                Ok((path, size, label, url)) => {
                    if let Ok(mut s) = status_lock().lock() {
                        s.phase = "ready".into();
                        s.ready_path = Some(path);
                        s.downloaded = size;
                        s.total_size = if s.total_size > 0 { s.total_size } else { size };
                        s.percent = 100.0;
                        s.speed_bps = 0;
                        s.source = label;
                        s.source_url = url;
                        s.error = None;
                    }
                }
                Err(e) => {
                    if let Ok(mut s) = status_lock().lock() {
                        s.phase = "error".into();
                        s.error = Some(e);
                        s.speed_bps = 0;
                    }
                }
            }
            DOWNLOADING.store(false, Ordering::SeqCst);
        })
        .map_err(|e| {
            DOWNLOADING.store(false, Ordering::SeqCst);
            let mut s = status_lock().lock().unwrap();
            s.phase = "error".into();
            s.error = Some(format!("无法创建下载线程：{e}"));
            format!("无法创建下载线程：{e}")
        })?;
    Ok(initial)
}

fn probe_size(url: &str, no_proxy: bool) -> Option<u64> {
    let mut cmd = Command::new(curl_exe());
    hide_console(&mut cmd);
    cmd.args([
        "-sS",
        "-L",
        "--fail",
        "--ssl-no-revoke",
        "--connect-timeout",
        "6",
        "--max-time",
        "15",
        "-I",
        "-A",
        "NetPulse-Updater",
    ]);
    if no_proxy {
        cmd.args(["--noproxy", "*"]);
    }
    cmd.arg(url);
    cmd.stdin(Stdio::null());
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut size = None;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(n) = v.trim().parse::<u64>() {
                    if n > 0 {
                        size = Some(n);
                    }
                }
            }
        }
    }
    size
}

fn sha256_file(path: &Path) -> Option<String> {
    let mut cmd = Command::new("certutil.exe");
    hide_console(&mut cmd);
    cmd.arg("-hashfile").arg(path).arg("SHA256");
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for token in text.split_whitespace() {
        if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(token.to_ascii_lowercase());
        }
    }
    None
}

fn validate_file(
    path: &Path,
    expected_size: u64,
    digest: Option<&str>,
    _mode: &str,
) -> Result<u64, String> {
    let meta = fs::metadata(path).map_err(|e| format!("下载文件不存在：{e}"))?;
    let size = meta.len();
    if size < 100_000 {
        return Err(format!("文件过小（{size} 字节）"));
    }
    if expected_size > 0 && size != expected_size {
        return Err(format!("文件大小不符（期望 {expected_size}，实际 {size}）"));
    }
    let mut f = fs::File::open(path).map_err(|e| format!("无法读取下载文件：{e}"))?;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic)
        .map_err(|e| format!("读取文件头失败：{e}"))?;
    if &magic != b"MZ" {
        return Err("下载结果不是有效的 Windows 可执行文件".into());
    }
    drop(f);
    if let Some(d) = digest {
        if let Some(expect) = d
            .strip_prefix("sha256:")
            .or_else(|| d.strip_prefix("SHA256:"))
        {
            if let Some(actual) = sha256_file(path) {
                if !actual.eq_ignore_ascii_case(expect.trim()) {
                    return Err(format!(
                        "SHA-256 校验失败（期望 {}…，实际 {}…）",
                        &expect[..expect.len().min(12)],
                        &actual[..12.min(actual.len())]
                    ));
                }
            }
        }
    }
    Ok(size)
}

fn do_download(
    plan: &(String, String, String, u64, Option<String>, String),
    custom_accelerator: &str,
) -> Result<(PathBuf, u64, String, String), String> {
    let (version, asset_name, asset_url, asset_size, digest, _mode) = plan;
    let dir = update_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新缓存目录失败：{e}"))?;
    let final_path = dir.join(asset_name);
    let part_path = dir.join(format!("{asset_name}.part"));
    let log_out = dir.join("curl_stdout.log");
    let log_err = dir.join("curl_stderr.log");
    let _ = fs::remove_file(&part_path);
    let mut last_err = String::new();
    let mut attempts = 0usize;

    for (label, prefix) in candidate_sources(custom_accelerator) {
        let url = effective_url(asset_url, &prefix);
        let mut variants = vec![false];
        if proxy_env_set() {
            variants.push(true);
        }
        for no_proxy in variants {
            attempts += 1;
            let _ = fs::remove_file(&part_path);
            let used_label = if no_proxy {
                format!("{label}（已绕过系统代理）")
            } else {
                label.clone()
            };
            {
                let mut s = status_lock().lock().unwrap();
                s.source = used_label.clone();
                s.source_url = url.clone();
                s.downloaded = 0;
                s.speed_bps = 0;
                s.percent = 0.0;
                s.error = None;
                s.phase = "downloading".into();
            }
            let mut total = *asset_size;
            if total == 0 {
                if let Some(n) = probe_size(&url, no_proxy) {
                    total = n;
                }
            }
            {
                let mut s = status_lock().lock().unwrap();
                s.total_size = total;
            }

            let mut cmd = Command::new(curl_exe());
            hide_console(&mut cmd);
            cmd.args([
                "-L",
                "--fail",
                "--silent",
                "--show-error",
                "--ssl-no-revoke",
                "--connect-timeout",
                "8",
                "--max-time",
                "900",
                "--speed-limit",
                "1024",
                "--speed-time",
                "20",
                "-A",
                "NetPulse-Updater",
            ]);
            if no_proxy {
                cmd.args(["--noproxy", "*"]);
            }
            cmd.arg("-o")
                .arg(&part_path)
                .args(["-w", "%{http_code} %{size_download}"])
                .arg(&url);
            cmd.stdin(Stdio::null());
            match fs::File::create(&log_out) {
                Ok(f) => {
                    cmd.stdout(Stdio::from(f));
                }
                Err(_) => {
                    cmd.stdout(Stdio::null());
                }
            }
            match fs::File::create(&log_err) {
                Ok(f) => {
                    cmd.stderr(Stdio::from(f));
                }
                Err(_) => {
                    cmd.stderr(Stdio::null());
                }
            }
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    last_err = format!("{used_label}：无法启动 curl：{e}");
                    continue;
                }
            };
            let started = Instant::now();
            let exit_status = loop {
                match child.try_wait() {
                    Ok(Some(st)) => break Some(st),
                    Ok(None) => {
                        let bytes = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
                        let elapsed = started.elapsed().as_millis().max(1) as u64;
                        let speed = bytes.saturating_mul(1000) / elapsed;
                        if let Ok(mut s) = status_lock().lock() {
                            s.downloaded = bytes;
                            s.speed_bps = speed;
                            s.percent = if total > 0 {
                                ((bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
                            } else {
                                0.0
                            };
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(_) => break None,
                }
            };
            let exited_ok = exit_status.map(|s| s.success()).unwrap_or(false);
            if !exited_ok {
                let err_txt = fs::read_to_string(&log_err).unwrap_or_default();
                let out_txt = fs::read_to_string(&log_out).unwrap_or_default();
                let reason = if !err_txt.trim().is_empty() {
                    err_txt
                        .trim()
                        .lines()
                        .last()
                        .unwrap_or("下载失败")
                        .to_string()
                } else if !out_txt.trim().is_empty() {
                    out_txt.trim().to_string()
                } else {
                    "下载失败".to_string()
                };
                last_err = format!("{used_label}：{reason}");
                let _ = fs::remove_file(&part_path);
                continue;
            }
            match validate_file(&part_path, total, digest.as_deref(), _mode) {
                Ok(size) => {
                    if final_path.exists() {
                        let _ = fs::remove_file(&final_path);
                    }
                    fs::rename(&part_path, &final_path)
                        .map_err(|e| format!("保存更新包失败：{e}"))?;
                    return Ok((final_path, size, used_label, url));
                }
                Err(reason) => {
                    last_err = format!("{used_label}：{reason}");
                    let _ = fs::remove_file(&part_path);
                }
            }
        }
    }
    let _ = fs::remove_file(&part_path);
    let _ = version;
    Err(format!(
        "下载失败（已尝试 {attempts} 个下载源）：{last_err}"
    ))
}

fn ps_quote(s: &str) -> String {
    s.replace('\'', "''")
}

fn build_install_script(
    version: &str,
    downloaded: &Path,
    current_exe_path: &Path,
    mode: &str,
    log_path: &Path,
) -> String {
    let src = ps_quote(&downloaded.to_string_lossy());
    let dst = ps_quote(&current_exe_path.to_string_lossy());
    let mode_block = if mode == "installed" {
        format!(
            r#"$setup = '{src}'
$dst = '{dst}'
Write-Log "running installer: $setup"
try {{
  $p = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
  Write-Log ("installer exit code: " + $p.ExitCode)
}} catch {{
  Write-Log ("installer error: " + $_.Exception.Message)
}}
Start-Sleep -Milliseconds 600
if (Test-Path -LiteralPath $dst) {{
  Start-Process -FilePath $dst
  Write-Log 'restarted installed app'
}} else {{
  Write-Log 'installed exe missing after setup'
}}
"#
        )
    } else {
        format!(
            r#"$src = '{src}'
$dst = '{dst}'
$copied = $false
for ($i = 0; $i -lt 40; $i++) {{
  try {{
    Copy-Item -LiteralPath $src -Destination $dst -Force -ErrorAction Stop
    $copied = $true
    break
  }} catch {{
    Start-Sleep -Milliseconds 500
  }}
}}
if ($copied) {{
  Write-Log 'portable exe replaced'
  Start-Process -FilePath $dst
  Write-Log 'restarted portable app'
}} else {{
  Write-Log 'portable replace failed'
  if (Test-Path -LiteralPath $dst) {{ Start-Process -FilePath $dst }}
}}
"#
        )
    };
    let template = r#"$ErrorActionPreference = 'SilentlyContinue'
$log = '__LOG__'
function Write-Log($m) {
  Add-Content -LiteralPath $log -Value ((Get-Date -Format 'yyyy-MM-dd HH:mm:ss') + ' ' + $m) -Encoding UTF8
}
Write-Log 'update helper started for __VERSION__'
$oldPid = __PID__
$deadline = (Get-Date).AddSeconds(45)
while ((Get-Date) -lt $deadline) {
  if (-not (Get-Process -Id $oldPid -ErrorAction SilentlyContinue)) { break }
  Start-Sleep -Milliseconds 250
}
Start-Sleep -Milliseconds 500
__MODE_BLOCK__
Start-Sleep -Milliseconds 800
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
"#;
    template
        .replace("__LOG__", &ps_quote(&log_path.to_string_lossy()))
        .replace("__VERSION__", &version.replace('\'', ""))
        .replace("__PID__", &std::process::id().to_string())
        .replace("__MODE_BLOCK__", &mode_block)
}

fn prepare_install() -> Result<(), String> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("正在安装更新，请稍候".into());
    }
    let (version, ready_path, mode) = {
        let s = status_lock().lock().unwrap();
        if s.phase != "ready" {
            INSTALLING.store(false, Ordering::SeqCst);
            return Err("更新尚未下载完成".into());
        }
        let path = s
            .ready_path
            .clone()
            .ok_or_else(|| "更新包路径缺失".to_string())?;
        if !path.exists() {
            INSTALLING.store(false, Ordering::SeqCst);
            return Err("更新包已不存在，请重新下载".into());
        }
        (s.latest_version.clone(), path, s.install_mode.clone())
    };
    let exe = match current_exe() {
        Ok(p) => p,
        Err(e) => {
            INSTALLING.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    if mode != "installed" {
        // 便携模式需要替换当前 exe，先确认所在目录可写
        if let Some(parent) = exe.parent() {
            let probe = parent.join(format!(".netpulse_write_test_{}", std::process::id()));
            match fs::write(&probe, b"ok") {
                Ok(()) => {
                    let _ = fs::remove_file(&probe);
                }
                Err(e) => {
                    INSTALLING.store(false, Ordering::SeqCst);
                    return Err(format!(
                        "当前程序所在目录不可写（{e}），无法自动替换，请手动下载安装包更新"
                    ));
                }
            }
        }
    }
    let dir = update_dir();
    if let Err(e) = fs::create_dir_all(&dir) {
        INSTALLING.store(false, Ordering::SeqCst);
        return Err(format!("创建更新目录失败：{e}"));
    }
    let log_path = dir.join("apply.log");
    let script_path = dir.join("apply_update.ps1");
    let script = build_install_script(&version, &ready_path, &exe, &mode, &log_path);
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    if let Err(e) = fs::write(&script_path, bytes) {
        INSTALLING.store(false, Ordering::SeqCst);
        return Err(format!("写入更新脚本失败：{e}"));
    }
    let mut cmd = Command::new("powershell.exe");
    hide_console(&mut cmd);
    cmd.args([
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-File",
    ])
    .arg(&script_path)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    if let Err(e) = cmd.spawn() {
        INSTALLING.store(false, Ordering::SeqCst);
        return Err(format!("启动更新脚本失败：{e}"));
    }
    let mut s = status_lock().lock().unwrap();
    s.phase = "installing".into();
    s.error = None;
    Ok(())
}

/// 生成并启动更新脚本；调用方需在响应发送后退出当前进程，脚本会等待进程退出再替换/安装并重启。
pub fn start_install() -> Result<(), String> {
    prepare_install()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare() {
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("0.2.1", "0.2.1"));
        assert!(!is_newer("0.2.0", "0.2.1"));
        assert_eq!(parse_version("v1.2.3-beta"), (1, 2, 3));
    }

    #[test]
    fn asset_selection() {
        assert_eq!(asset_name_for("0.2.2", "installed"), "NetPulse_0.2.2_x64-setup.exe");
        assert_eq!(asset_name_for("0.2.2", "portable"), "NetPulse.exe");
    }

    #[test]
    fn sources_order_and_dedup() {
        let s = candidate_sources("https://gh-proxy.org/");
        assert_eq!(s.first().unwrap().0, "自定义加速源 gh-proxy.org");
        assert_eq!(s.last().unwrap().0, "GitHub 直连");
        let count = s.iter().filter(|(_, p)| p == "https://gh-proxy.org/").count();
        assert_eq!(count, 1);
    }

    #[test]
    fn install_script_contains_paths() {
        let script = build_install_script(
            "0.2.2",
            Path::new(r"C:\Temp\NetPulse_0.2.2_x64-setup.exe"),
            Path::new(r"C:\Users\a\AppData\Local\NetPulse\netpulse.exe"),
            "installed",
            Path::new(r"C:\Temp\NetPulseUpdate\apply.log"),
        );
        assert!(script.contains(r"C:\Temp\NetPulse_0.2.2_x64-setup.exe"));
        assert!(script.contains("'/S'"));
        assert!(script.contains("Start-Process -FilePath $dst"));
    }
}