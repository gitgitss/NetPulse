use crate::util::data_dir;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 界面刷新间隔（毫秒）：500 / 1000 / 2000 / 5000
    pub refresh_ms: u64,
    /// 连接页刷新间隔（毫秒）：1000 / 2000 / 5000 / 10000 / 30000
    pub connections_refresh_ms: u64,
    /// 历史流量保留天数
    pub retention_days: u32,
    /// 关闭主窗口时最小化到托盘
    pub close_to_tray: bool,
    /// 轻量模式：关闭到托盘时销毁界面（WebView2）释放内存，只保留后台采集、托盘和网页配置服务
    pub lightweight_mode: bool,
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
    /// 自定义局域网规则：每项可为 IP、IP:端口、单独端口；命中的远端端点计入局域网
    pub lan_rules: Vec<String>,
    /// 已安装的插件标识（在设置页「插件」中勾选安装）
    pub plugins: Vec<String>,
    /// 网页配置服务：启用后在本机开一个 HTTP 配置端口，可不打开主窗口直接用浏览器访问
    pub web_console_enabled: bool,
    /// 网页配置服务监听端口
    pub web_console_port: u16,
    /// 网页配置服务是否允许局域网访问（true = 0.0.0.0，false = 仅 127.0.0.1）
    pub web_console_lan: bool,
    /// 网页配置服务访问密钥；留空则不校验
    pub web_console_token: String,
    /// 更新下载加速地址（可选，多个用逗号分隔；留空自动使用内置 GitHub 加速源并按顺序回退）
    pub update_accelerator: String,
    /// 是否启用 WebView2 硬件加速（false = 使用 CPU 软件渲染，重启后生效）
    pub hw_accel: bool,
    /// 渲染 GPU 偏好：auto / low（核显优先）/ high（独显优先），仅在开启硬件加速时生效，重启后生效
    pub render_gpu: String,
    /// 窗口最小化或隐藏到托盘后的界面刷新间隔（毫秒）
    pub background_refresh_ms: u64,
    /// 窗口隐藏后释放 WebView2 / 图表内存的等待分钟数（0 = 不释放）
    pub release_memory_minutes: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            refresh_ms: 1000,
            connections_refresh_ms: 2000,
            retention_days: 90,
            close_to_tray: true,
            lightweight_mode: true,
            autostart: false,
            unit_binary: true,
            theme: "system".into(),
            dns_resolve: true,
            geoip_enabled: true,
            tray_tooltip: true,
            excluded_processes: Vec::new(),
            lan_rules: Vec::new(),
            plugins: Vec::new(),
            web_console_enabled: false,
            web_console_port: 17890,
            web_console_lan: true,
            web_console_token: String::new(),
            update_accelerator: String::new(),
            hw_accel: true,
            render_gpu: "auto".into(),
            background_refresh_ms: 5000,
            release_memory_minutes: 10,
        }
    }
}

impl Settings {
    pub fn sanitize(&mut self) {
        if ![500u64, 1000, 2000, 5000].contains(&self.refresh_ms) {
            self.refresh_ms = 1000;
        }
        if ![1000u64, 2000, 5000, 10000, 30000].contains(&self.connections_refresh_ms) {
            self.connections_refresh_ms = 2000;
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
        let mut seen_rules = std::collections::HashSet::new();
        let mut rules = Vec::new();
        for raw in &self.lan_rules {
            for part in raw.split(|c| c == '\n' || c == '\r' || c == ',' || c == ';') {
                let s = part.trim();
                if s.is_empty() {
                    continue;
                }
                if seen_rules.insert(s.to_ascii_lowercase()) {
                    rules.push(s.to_string());
                }
            }
        }
        self.lan_rules = rules;
        let mut seen_plugins = std::collections::HashSet::new();
        self.plugins = self
            .plugins
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && seen_plugins.insert(s.clone()))
            .collect();
        if self.web_console_port < 1024 {
            self.web_console_port = 17890;
        }
        self.web_console_token = self.web_console_token.trim().to_string();
        if self.web_console_token.chars().count() > 128 {
            self.web_console_token = self.web_console_token.chars().take(128).collect();
        }
        self.update_accelerator = self.update_accelerator.trim().to_string();
        if self.update_accelerator.chars().count() > 300 {
            self.update_accelerator = self.update_accelerator.chars().take(300).collect();
        }
        if !["auto", "low", "high"].contains(&self.render_gpu.as_str()) {
            self.render_gpu = "auto".into();
        }
        if ![1000u64, 2000, 5000, 10000, 30000].contains(&self.background_refresh_ms) {
            self.background_refresh_ms = 5000;
        }
        if ![0u64, 1, 5, 10, 30].contains(&self.release_memory_minutes) {
            self.release_memory_minutes = 10;
        }
    }

    pub fn has_plugin(&self, id: &str) -> bool {
        self.plugins.iter().any(|p| p.eq_ignore_ascii_case(id))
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