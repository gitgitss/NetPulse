# NetPulse

[![Latest Release](https://img.shields.io/github/v/release/gitgitss/NetPulse?label=release)](https://github.com/gitgitss/NetPulse/releases/latest)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

Windows 本地网络监视器：看不同网卡的当前 Wi-Fi 连接、实时网速、进程级流量、连接明细与远程 IP、历史流量统计。
Tauri 2（Rust 采集核心 + WebView2 前端）+ 原生托盘/窗口，单实例运行，数据全部留在本机。

## 下载

前往 [GitHub Releases](https://github.com/gitgitss/NetPulse/releases/latest) 下载最新版本：
- 安装版：`NetPulse_<版本>_x64-setup.exe`（按用户安装，依赖系统 WebView2，Win11 自带）
- 便携版：`NetPulse.exe`（免安装单文件，已内嵌前端）

## 功能

- **总览**
  - 顶部两张统计卡：「局域网」和「外网」各自集中显示实时下载、实时上传、今日流量与本次运行（网速与流量在同一张卡内）；实时曲线同样分两栏（局域网 / 外网各自独立纵轴），60 次采样（约 30 秒–5 分钟，取决于刷新间隔）；曲线为单调三次样条平滑曲线，按采样间隔匀速连续滚动，线条与填充裁剪在绘图区内不越界；帧间滚动由浏览器合成层 transform 完成（不触发 React 重渲染与 SVG 重绘，页面隐藏时暂停），兼顾低 CPU / GPU 占用；鼠标悬停在曲线上显示竖直参考线并高亮与下载 / 上传曲线的交点
  - 在用网卡卡片：Wi-Fi 显示 SSID、BSSID、信号质量 / RSSI、频段 / 信道 / 中心频率、协议（Wi-Fi 4/5/6/7）、链路速率、IP、MAC、实时速率（局域网 / 外网分栏）、开机以来计数；以太网/虚拟网卡显示链路速率、IP、MAC 等
  - 进程排行 Top 10、远程 IP 排行 Top 10（附 GeoIP 归属与反向域名）：页面底部按「局域网」「外网」两大组四列并排展示，局域网组内是进程排行 + 远程 IP 排行，外网组内同样（窗口宽度不足 1120px 时两组上下排列，每组内仍为两列）
    - 时间段：近 5 分钟 / 30 分钟 / 1 小时 / 3 小时 / 1 天 / 3 天 / 7 天 / 30 天，显示区间内接收、发送、合计，按总流量排序
    - 筛选：网卡（全部网卡 / 各网卡 / 未知网卡）、Wi-Fi（全部 Wi-Fi / 各 SSID）；选 Wi-Fi 时若当前网卡不属于该 SSID 会自动清空网卡选择
    - 5 分钟 / 30 分钟 / 1 小时为滚动窗口（内存分钟桶）；3 小时及以上用 SQLite 小时桶聚合
    - 进程排行中 mihomo / Clash 自动按来源拆分：本机流量显示为 `mihomo-本机`，局域网其他设备经代理的流量显示为 `mihomo-<局域网IP>`（网速与历史流量同样拆分）
  - 未连接的网卡折叠区
- **连接**：系统 TCP/UDP 连接表 + ETW 每流流量，进程网速直接并入同一张表；列包括进程、协议、本地地址、远程地址（带 局域 / 外网 标记）、归属地与域名、TCP 状态、下载速率、上传速率（下载 / 上传并排横向显示，不显示累计流量）；长 IPv6 地址与域名自动省略、悬停可看完整内容；点击任意列名排序（再次点击切换升序 / 降序，地址按 IP 数值 + 端口排序，空地址始终排在最后）；可按「全部网络 / 局域网 / 外网」筛选；刷新间隔可设置（1 / 2 / 5 / 10 / 30 秒，默认 2 秒；每次请求完成后才计时下一次，避免大连接表时请求堆积）；表格采用虚拟滚动，几千上万条连接也只渲染视口附近的行；「近期」表示系统表中已消失但 60 秒内有流量的连接（主要是 UDP 远端与短连接）；已退出进程会保留最近 10 分钟内的已知进程名，避免显示「进程 <pid>」
- **历史**
  - 顶部两张统计卡：「局域网」「外网」各自集中显示最近 N 天流量（含 ↓接收 / ↑发送 / 占比；今日流量在总览页查看）
  - 7 / 30 / 90 天每日流量柱状图、近 24 小时柱状图，各拆为「局域网 / 外网」两栏（局域网在左、外网在右）
  - 时段下钻：点击任意日期柱查看当天流量（总量、局域网、外网、涉及进程数 + 当日 24 小时分布 + 各进程 / 网卡 / Wi-Fi / 远程 IP 明细）；再点击某一小时柱查看该小时各进程具体流量，可返回当天；点击某个进程可继续查看该进程在不同远程 IP 上的流量排行（`mihomo-*` 需安装可选插件）
  - 按网卡 / 按 Wi-Fi（SSID）/ 按进程 / 按远程 IP 排行（含 局域网 / 外网 接收 / 发送、合计与占比）
  - 导出 CSV（每日汇总或当前明细，含局域网 / 外网列）
  - SQLite 按小时聚合，后台自动清理超过保留天数的数据
- **设置**：所有更改即时自动保存（无需手动保存按钮）；文本类输入（保留天数、不统计的进程）停止输入片刻后自动保存
  - 刷新间隔（0.5 / 1 / 2 / 5 秒）、连接页刷新间隔（1 / 2 / 5 / 10 / 30 秒，默认 2 秒）、主题（跟随系统 / 浅色 / 深色）
  - 渲染与性能：硬件加速开关（关闭后 WebView2 改用 CPU 软件渲染）、渲染 GPU 偏好（自动 / 低功耗核显优先 / 高性能独显优先，并展示检测到的显卡名，重启后生效，设置页可一键重启生效）、最小化 / 隐藏到托盘时的刷新间隔（1–30 秒，默认 5 秒）、隐藏后释放内存（不释放 / 1 / 5 / 10 / 30 分钟，默认 10 分钟：达到时长后挂起 WebView2 并清空图表缓存，恢复窗口时自动唤醒）
  - 关闭窗口最小化到托盘、轻量模式（关闭到托盘时销毁界面并退出 WebView2 渲染进程，仅保留托盘、后台采集与网页配置服务，默认开启；从托盘重新打开时自动重建窗口）、开机自启（计划任务、最高权限静默启动）
  - 1024 / 1000 进制流量单位
  - 历史保留天数（7–3650 天）、打开数据目录
  - GeoIP 归属地开关 + 一键下载 GeoLite2-City / ASN 数据库
  - 反向 DNS 域名解析开关、托盘悬停提示开关
  - 不统计的进程列表（进程名，忽略大小写）
  - 局域网规则（IP、IP:端口、`*:端口` 或单独端口，命中的远端端点计入局域网）
  - 网页配置端口：在后台开启 HTTP 端口，浏览器打开与桌面端完全一致的界面与功能（总览 / 连接 / 历史 / 设置，带随系统深浅色自动切换的 favicon）；可配置监听端口（默认 17890）、仅本机或局域网访问、访问密钥（`?key=` 或请求头 `X-NetPulse-Key`）、一键放行 Windows 防火墙；服务地址列表支持逐个复制，主按钮优先复制局域网地址
  - 插件：可选安装 Mihomo / Clash 目标归因插件（通过 Clash 控制 API 读取 `/connections` 的 sourceIP 与目标元数据）；仅区分来源 IP 的 `mihomo-本机` / `mihomo-局域网IP` 拆分已内置，无需插件
  - 软件更新：应用内检查 GitHub 最新 Release、显示更新说明与下载进度；更新包优先经 GitHub 加速源（内置 gh-proxy.org / ghfile.geekertao.top / gh-proxy.com，可自定义加速前缀，失败按顺序回退，最后 GitHub 直连）下载，校验大小、MZ 文件头与 SHA-256 后，安装版静默运行 NSIS 安装包、便携版直接替换 exe 并自动重启
  - 权限状态、ETW 状态、一键提权重启
- **系统集成**
  - 首次启动引导 UAC 提权；拒绝时降级为「受限模式」：仍显示网卡级速率、「今日 / 本次运行 / 历史」总量与按网卡 / 按 Wi-Fi 小时聚合，连接页可查看系统连接表与 IP 归属地（进程名走 Toolhelp 快照兜底），连接表的速率列留空
  - 原生托盘：左键显示主窗口，右键菜单「打开主窗口 / 退出」；悬停提示实时速率
  - 单实例：重复启动会聚焦已有窗口
  - 窗口位置 / 大小自动记忆；不透明纯色窗口背景（避免透明层叠加发灰并减少 DWM / GPU 合成开销）
  - 跟随系统强调色与深浅色；应用图标、标签页 favicon 与页内 Logo 随系统深浅色切换（浅色蓝色版本 / 深色深紫版本）；关闭按钮默认以轻量模式关闭到托盘（可在设置里关闭轻量模式或改为直接退出）

## 数据位置

`%LOCALAPPDATA%\NetPulse\`

| 文件 | 说明 |
| --- | --- |
| `traffic.db` | SQLite（WAL）：`total_hourly`、`iface_hourly`、`proc_hourly`、`ssid_hourly`、`remote_hourly`、`rank_hourly`（含 `lan_rx` / `lan_tx` 局域网列，旧库启动时自动 `ALTER TABLE` 补列），每 5 秒把内存聚合写入一次；`meta` 记录一次性数据迁移标记 |
| `settings.json` | 配置项 |
| `geoip/GeoLite2-City.mmdb`、`geoip/GeoLite2-ASN.mmdb` | 设置页里一键下载（来源：GitHub P3TERX/GeoLite.mmdb）；优先走系统代理，代理下载失败时自动去掉代理直连重试 |

## 采集原理与口径

| 数据 | 来源 |
| --- | --- |
| 网卡列表 / 计数 / 链路速率 | `GetIfTable2`（过滤 WFP 等 filter interface、loopback、tunnel、WAN Miniport 等） |
| 网卡 IP | `GetAdaptersAddresses`（去 link-local） |
| 当前 Wi-Fi（SSID/BSSID/信号/频段/信道/协议/速率） | WLAN API：`WlanQueryInterface` + `WlanGetNetworkBssList`，按网卡 GUID 对应；BSS 列表按网卡缓存（成功 15 秒 / 失败 4 秒），避开系统对多次调用的节流 |
| 进程 / 远程 IP / 每流字节数 | ETW 实时会话（`Microsoft-Windows-Kernel-Network`，事件 10/26/42/58 发送、11/27/43/59 接收） |
| 连接明细 | `GetExtendedTcpTable` / `GetExtendedUdpTable`（按 PID ALL）+ ETW 流；进程名 `OpenProcess` 失败时回退到 Toolhelp 进程快照（5 秒缓存） |
| 远程 IP 归属 | 本地 GeoLite2 mmdb（maxminddb） |
| 域名 | WinSock `GetNameInfoW` 反向解析（后台线程、缓存 10 分钟、内网不解析） |

口径说明：

- 全局速率与总量来自 ETW，**已排除 127.0.0.1 / ::1 回环流量**；若 ETW 未启用（受限模式）则退化为活跃物理网卡速率之和，总量/今日/小时历史按该速率积分累计，受限模式下全部计入「外网」。
- 局域网 / 外网按远端地址划分：私有地址（10/8、172.16/12、192.168/16）、CGNAT（100.64/10）、回环、链路本地、IPv6 ULA（fc00::/7）/链路本地，以及与本机网卡同 /64 前缀的 IPv6 邻居算「局域网」；其余（含 198.18/15 TUN 网段）算「外网」。无法解析远端（如纯广播）的事件按局域网处理。受限模式下采集的数据统一计入外网。
- 升级到分流版本前已落盘的历史数据会在首次启动时自动回填（`meta.lan_backfill_v1` 标记只执行一次）：用旧版保留的 `remote_hourly` / `rank_hourly` 远程 IP 记录重新判定局域网占比，回填 `total_hourly` 与远程 IP 排行；`iface_hourly`、`ssid_hourly`、`proc_hourly` 与进程排行没有逐条远端信息，按所属时段（网卡 / Wi-Fi 优先用该范围的远程 IP 记录）的同一占比折算。
- 受限模式下列表的「下载速率 / 上传速率 / 累计流量」为空（无 ETW 流数据），「归属地」仍基于系统连接表的远端 IP 查询。
- 使用系统代理（如 127.0.0.1:7897）时，远端流量会归属到代理进程；由于回环流量被排除，代理进程名下仍会计入它直连远端的部分，具体以实际流量路径为准。
- 「今日流量」按本地时区零点起算；历史按 UTC 整点小时桶存储、按本地时间展示日期。
- 按 Wi-Fi（SSID）统计只在流量发生时该网卡处于已连接 Wi-Fi 状态才会计入。
- 排行的网卡 / Wi-Fi 归属：用 ETW 逐流事件里的本端 IP 匹配网卡 IP 列表（`ip2iface`），再映射到该网卡当前 SSID；本端 IP 不在任何已列出网卡上（如 TUN 虚拟网卡）的流量归入「未知网卡」。「全部网卡」维度与历史表同源。
- 「近 5 分钟 / 30 分钟 / 1 小时」来自内存分钟桶（最多保留 60 个 1 分钟桶，每 tick 累加，重启后从当前时刻重新积累）；「近 3 小时 / 1 天 / 3 天 / 7 天 / 30 天」按整点小时桶求和（含当前未满整点，最早边界为整点对齐，例如 13:20 的「近 3 小时」覆盖 11:00 起的数据）。
- 网卡 / Wi-Fi 维度的进程与远程 IP 排行依赖 ETW 逐流事件，受限模式下该两块排行显示「需要 ETW」。

## 配置文件（settings.json）

```json
{
  "refresh_ms": 1000,
  "connections_refresh_ms": 2000,
  "retention_days": 90,
  "close_to_tray": true,
  "autostart": false,
  "unit_binary": true,
  "theme": "system",
  "dns_resolve": true,
  "geoip_enabled": true,
  "tray_tooltip": true,
  "excluded_processes": [],
  "lan_rules": [],
  "plugins": [],
  "web_console_enabled": false,
  "web_console_port": 17890,
  "web_console_lan": true,
  "web_console_token": ""
}
```

## 开发与构建

环境：Node 22+、Rust stable（MSVC 工具链）、VS 2022 Build Tools、WebView2 Runtime（Win11 自带）。

```powershell
npm install
npm run build                      # 构建前端到 dist/
cd src-tauri
$env:CARGO_TARGET_DIR = "D:\cargo-target\netpulse"   # 可选：避免占满 C 盘
cargo build --release              # 产物：release\netpulse.exe（或 --no-bundle 的 tauri build）
```

打包安装程序（NSIS）：

```powershell
npx tauri build
```

首次打包会从 GitHub 下载 NSIS 与插件到 `%LOCALAPPDATA%\tauri`；若本机代理访问 GitHub 不通，先清掉 `HTTP_PROXY` / `HTTPS_PROXY` 环境变量再执行。

已构建好的产物在 `release\` 目录：

| 文件 | 说明 |
| --- | --- |
| `release\NetPulse.exe` | 免安装单文件（已内嵌前端，约 12 MB）；非管理员启动时会请求 UAC，拒绝则进入受限模式 |
| `release\NetPulse_0.2.9_x64-setup.exe` | NSIS 安装包（约 3 MB，按用户安装；依赖系统 WebView2，Win11 自带） |

无 GUI 自检（需要管理员权限才有 ETW 数据，stdout 重定向到文件查看）：

```powershell
netpulse.exe --probe
```

`NETPULSE_NO_ELEVATE=1` 可强制不请求 UAC，直接以受限模式运行（调试用）。

## 目录结构

```
src/                     React 19 + TS 前端（总览 / 连接 / 历史 / 设置 4 页）
src-tauri/
  build.rs               递归收集 dist/ 生成内嵌前端资产清单
  src/
  net.rs                 网卡 / Wi-Fi 枚举
  etw.rs                 ETW 会话与事件解析、累计/增量聚合
  conns.rs               TCP/UDP 连接表
  procutil.rs            进程名查询、结束进程、MessageBox 确认
  store.rs               SQLite 小时聚合与历史查询
  config.rs              settings.json、开机自启计划任务
  geo.rs                 GeoIP（maxminddb）、反向 DNS 工作线程、mmdb 下载
  engine.rs              AppState、500ms 采样 tick、快照、托盘提示、--probe
  commands.rs            Tauri 命令（窗口、设置、连接、排行、历史、时段下钻、按进程远程 IP、导出、提权、结束进程）
  clash.rs               Mihomo / Clash 按来源拆分与可选控制 API 插件归因
  webcfg.rs              内嵌前端静态服务 + 全量 HTTP API + 访问密钥 + 网页端口管理
  lib.rs / main.rs       应用装配：单实例、托盘、主窗口创建/重建（轻量模式）、关闭到托盘
```

## 已知限制

- 仅支持 Windows（依赖 WLAN API / ETW / GetIfTable2 / WinSock）。
- 进程级与连接级精确流量需要管理员权限（ETW）；否则为受限模式。
- ETW 只统计本机进程；不计入回环流量，UDP 广播/组播的远程归因以 ETW 事件中的远端为准。
- 结束进程仅支持 `TerminateProcess`（不做优雅退出）；系统进程（PID ≤ 8）与自身被禁止结束。
- 历史数据按 5 秒批量落盘，异常断电可能丢失最后几秒数据。

## 许可证

本项目采用 [MIT + NO CLAUDE License (MITNC-1.0)](LICENSE)：除 Anthropic, PBC 及其关联方/代表/爬虫与模型等排除方外，其他人可按 MIT 风格条款自由使用、修改与分发；排除方不获得任何权利。该许可证属于 source-available，并非 OSI 认可的开源许可证。