use crate::util::data_dir;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 界面刷新间隔（毫秒）：500 / 1000 / 2000 / 5000
    pub refresh_ms: u64,
    /// 历史流量保留天数
    pub retention_days: u32,
    /// 关闭主窗口时最小化到托盘
    pub close_to_tray: bool,
    /// 开机自启（计划任务）
    pub autostart: bool,
    /// 流量单位用 1024 进制（KB = 1024 B）；false 时用 1000 进制
    pub unit_binary: bool,
    /// 主题：system / light / dark
    pub theme: String,
    /// 远程 IP 反向 DNS 域名解析
    pub dns_resolve: bool,
    /// 加载 GeoIP 数据库显示 IP 归属地
    pub geoip_enabled: bool,
    /// 托盘悬停提示显示实时速率
    pub tray_tooltip: bool,
    /// 不统计也不显示这些进程（进程名，不含路径，忽略大小写）
    pub excluded_processes: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            refresh_ms: 1000,
            retention_days: 90,
            close_to_tray: true,
            autostart: false,
            unit_binary: true,
            theme: "system".into(),
            dns_resolve: true,
            geoip_enabled: true,
            tray_tooltip: true,
            excluded_processes: Vec::new(),
        }
    }
}

impl Settings {
    pub fn sanitize(&mut self) {
        if ![500u64, 1000, 2000, 5000].contains(&self.refresh_ms) {
            self.refresh_ms = 1000;
        }
        self.retention_days = self.retention_days.clamp(7, 3650);
        if !["system", "light", "dark"].contains(&self.theme.as_str()) {
            self.theme = "system".into();
        }
        let mut seen = std::collections::HashSet::new();
        self.excluded_processes = self
            .excluded_processes
            .iter()
            .map(|s| s.trim().trim_end_matches(".exe").to_string())
            .filter(|s| !s.is_empty() && seen.insert(s.to_ascii_lowercase()))
            .collect();
    }

    pub fn is_excluded(&self, name: &str) -> bool {
        let n = name.trim_end_matches(".exe");
        self.excluded_processes.iter().any(|e| e.eq_ignore_ascii_case(n))
    }
}

pub fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn load_settings() -> Settings {
    let mut s = match std::fs::read_to_string(settings_path()) {
        Ok(text) => serde_json::from_str::<Settings>(&text).unwrap_or_default(),
        Err(_) => Settings::default(),
    };
    s.sanitize();
    s
}

pub fn save_settings(s: &Settings) -> Result<(), String> {
    let path = settings_path();
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(())
}

const TASK_NAME: &str = "NetPulse";

/// 查询计划任务是否存在
pub fn autostart_enabled() -> bool {
    std::process::Command::new("schtasks")
        .args(["/Query", "/TN", TASK_NAME])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// 通过计划任务实现开机自启（/RL HIGHEST：登录时以最高权限静默启动，不弹 UAC）
pub fn set_autostart(enable: bool) -> Result<(), String> {
    if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let tr = format!("\"{}\"", exe.display());
        let out = std::process::Command::new("schtasks")
            .args([
                "/Create",
                "/F",
                "/TN",
                TASK_NAME,
                "/TR",
                &tr,
                "/SC",
                "ONLOGON",
                "/RL",
                "HIGHEST",
            ])
            .output()
            .map_err(|e| format!("无法启动 schtasks：{e}"))?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg2 = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Err(format!("创建计划任务失败：{msg} {msg2}").trim().to_string());
        }
        Ok(())
    } else {
        if !autostart_enabled() {
            return Ok(());
        }
        let out = std::process::Command::new("schtasks")
            .args(["/Delete", "/F", "/TN", TASK_NAME])
            .output()
            .map_err(|e| format!("无法启动 schtasks：{e}"))?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("删除计划任务失败：{msg}"));
        }
        Ok(())
    }
}