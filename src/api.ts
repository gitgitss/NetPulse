import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export interface Pair {
  rx: number;
  tx: number;
}

/** 局域网 / 外网 分流计数 */
export interface Split {
  lan: Pair;
  wan: Pair;
}

export interface SplitPoint {
  lan: Pair;
  wan: Pair;
}

export function splitTotal(s: Split | null | undefined): Pair {
  if (!s) return { rx: 0, tx: 0 };
  return { rx: s.lan.rx + s.wan.rx, tx: s.lan.tx + s.wan.tx };
}

export interface WifiInfo {
  ssid: string;
  bssid: string;
  signal: number;
  rssi: number;
  band: string;
  band_g: number;
  channel: number;
  freq_mhz: number;
  phy: string;
  rx_mbps: number;
  tx_mbps: number;
  security: string;
  profile: string;
}

export interface IfaceView {
  index: number;
  name: string;
  description: string;
  kind: string; // wifi | ethernet | virtual | other
  oper_up: boolean;
  hardware: boolean;
  up: boolean;
  ips: string[];
  mac: string;
  rx_rate: number;
  tx_rate: number;
  lan_rx_rate: number;
  lan_tx_rate: number;
  wan_rx_rate: number;
  wan_tx_rate: number;
  rx_bytes: number;
  tx_bytes: number;
  rx_link_bps: number;
  tx_link_bps: number;
  wifi: WifiInfo | null;
}

export interface ProcView {
  pid: number;
  name: string;
  rate: Split;
  total: Split;
}

export interface GeoBrief {
  label: string;
  place: string;
  org: string;
  private: boolean;
}

export interface RemoteView {
  ip: string;
  rx_rate: number;
  tx_rate: number;
  rx_total: number;
  tx_total: number;
  lan: boolean;
  geo: GeoBrief | null;
  host: string | null;
}

export interface Snapshot {
  ts_ms: number;
  admin: boolean;
  etw_active: boolean;
  etw_error: string | null;
  refresh_ms: number;
  rate: Split;
  cum: Split;
  session: Split;
  today: Split;
  ifaces: IfaceView[];
  procs: ProcView[];
  remotes: RemoteView[];
}

export interface MetaInfo {
  admin: boolean;
  etw_active: boolean;
  etw_error: string | null;
  data_dir: string;
  version: string;
  accent: string;
  mica: boolean;
  gpus: string[];
  effective_hw_accel: boolean;
  effective_render_gpu: string;
}

export interface Settings {
  refresh_ms: number;
  connections_refresh_ms: number;
  retention_days: number;
  close_to_tray: boolean;
  lightweight_mode: boolean;
  autostart: boolean;
  unit_binary: boolean;
  theme: string; // system | light | dark
  dns_resolve: boolean;
  geoip_enabled: boolean;
  tray_tooltip: boolean;
  excluded_processes: string[];
  lan_rules: string[];
  plugins: string[];
  web_console_enabled: boolean;
  web_console_port: number;
  web_console_lan: boolean;
  web_console_token: string;
  update_accelerator: string;
  hw_accel: boolean;
  render_gpu: string; // auto | low | high
  background_refresh_ms: number;
  release_memory_minutes: number;
}

export interface UpdateStatus {
  current_version: string;
  latest_version: string;
  has_update: boolean;
  phase: 'idle' | 'checking' | 'up_to_date' | 'available' | 'downloading' | 'ready' | 'installing' | 'error' | string;
  release_url: string;
  release_notes: string;
  published_at: string;
  asset_name: string;
  asset_size: number;
  downloaded: number;
  total_size: number;
  percent: number;
  speed_bps: number;
  source: string;
  source_url: string;
  error: string | null;
  install_mode: string;
}

export interface WebConsoleStatus {
  enabled: boolean;
  running: boolean;
  port: number;
  lan: boolean;
  urls: string[];
  error: string | null;
  token_set: boolean;
}

export interface ClashStatus {
  connected: boolean;
  endpoint: string;
  active_connections: number;
  listen_ports: number[];
}

export interface ConnView {
  proto: string;
  family: number;
  local_addr: string;
  local_port: number;
  remote_addr: string;
  remote_port: number;
  state: string;
  pid: number;
  process: string;
  rx: number;
  tx: number;
  rx_rate: number;
  tx_rate: number;
  last_seen: number;
  host: string | null;
  geo: GeoBrief | null;
  lan: boolean;
  recent: boolean;
}

export interface DayStat {
  date: string;
  rx: number;
  tx: number;
  lan_rx: number;
  lan_tx: number;
}

export interface HourStat {
  hour: number;
  rx: number;
  tx: number;
  lan_rx: number;
  lan_tx: number;
}

export interface HistoryData {
  days: DayStat[];
  total: Pair;
  hourly: HourStat[];
  generated_at: number;
}

export interface KeyStat {
  name: string;
  rx: number;
  tx: number;
  lan_rx: number;
  lan_tx: number;
}

export interface PeriodHour {
  hour: number;
  rx: number;
  tx: number;
  lan_rx: number;
  lan_tx: number;
}

export interface PeriodData {
  start: number;
  end: number;
  rx: number;
  tx: number;
  lan_rx: number;
  lan_tx: number;
  hourly: PeriodHour[];
  iface: KeyStat[];
  ssid: KeyStat[];
  proc: KeyStat[];
  remote: KeyStat[];
}

export type NetClass = 'all' | 'lan' | 'wan';

export interface RankRow {
  name: string;
  rx: number;
  tx: number;
  geo: GeoBrief | null;
  host: string | null;
}

export interface GeoStatus {
  city: boolean;
  asn: boolean;
  dir: string;
}

// ---------------------------------------------------------------------------
// 传输层：桌面端走 Tauri invoke/event；网页配置端口走内置 HTTP API。
// 同一套 React 界面因此可以在桌面窗口和浏览器中呈现完全一致的页面与功能。
// ---------------------------------------------------------------------------

const hasTauri =
  typeof window !== 'undefined' && ('__TAURI_INTERNALS__' in window || '__TAURI__' in window);
export const isWeb = !hasTauri;

const KEY_STORAGE = 'np_key';
let webToken = '';
let authOverlayShown = false;

if (isWeb && typeof window !== 'undefined') {
  document.documentElement.dataset.web = '1';
  try {
    const u = new URL(window.location.href);
    const k = u.searchParams.get('key');
    if (k) {
      webToken = k;
      localStorage.setItem(KEY_STORAGE, k);
      u.searchParams.delete('key');
      history.replaceState(null, '', u.pathname + (u.search || '') + u.hash);
    } else {
      webToken = localStorage.getItem(KEY_STORAGE) || '';
    }
  } catch {
    // 忽略 URL / localStorage 不可用的情况
  }
}

function showAuthOverlay() {
  if (!isWeb || authOverlayShown) return;
  authOverlayShown = true;
  const mask = document.createElement('div');
  mask.className = 'web-auth-mask';
  const box = document.createElement('div');
  box.className = 'web-auth-box';
  const title = document.createElement('h3');
  title.textContent = '需要访问密钥';
  const desc = document.createElement('p');
  desc.textContent =
    '已在 NetPulse 设置中启用网页配置访问密钥，请输入密钥后继续（也可直接用带 ?key=密钥 的链接打开）。';
  const row = document.createElement('div');
  row.className = 'web-auth-row';
  const input = document.createElement('input');
  input.className = 'input';
  input.type = 'password';
  input.placeholder = '访问密钥';
  input.autocomplete = 'off';
  const btn = document.createElement('button');
  btn.className = 'btn btn-primary';
  btn.textContent = '进入';
  const err = document.createElement('p');
  err.className = 'web-auth-err';
  row.append(input, btn);
  box.append(title, desc, row, err);
  mask.append(box);
  document.body.append(mask);
  const submit = async () => {
    const v = input.value.trim();
    if (!v) {
      err.textContent = '请输入访问密钥';
      return;
    }
    btn.disabled = true;
    try {
      const res = await fetch('/api/settings', {
        headers: { 'X-NetPulse-Key': v },
        cache: 'no-store',
      });
      if (res.ok) {
        webToken = v;
        try {
          localStorage.setItem(KEY_STORAGE, v);
        } catch {
          // ignore
        }
        location.reload();
      } else {
        err.textContent = res.status === 401 ? '密钥不正确' : `验证失败 (${res.status})`;
        btn.disabled = false;
      }
    } catch {
      err.textContent = '无法连接 NetPulse 网页配置服务';
      btn.disabled = false;
    }
  };
  btn.onclick = submit;
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') submit();
  });
  setTimeout(() => input.focus(), 30);
}

async function httpJson<T>(path: string, init?: RequestInit): Promise<T> {
  const headers = new Headers(init?.headers || {});
  if (webToken) headers.set('X-NetPulse-Key', webToken);
  const res = await fetch(path, { ...init, headers, cache: 'no-store' });
  if (res.status === 401) {
    showAuthOverlay();
    throw new Error('需要访问密钥');
  }
  const text = await res.text();
  let data: unknown = null;
  if (text) {
    try {
      data = JSON.parse(text);
    } catch {
      data = null;
    }
  }
  if (!res.ok) {
    let msg = `请求失败 (${res.status})`;
    if (data && typeof data === 'object' && 'error' in data) {
      msg = String((data as { error: unknown }).error);
    }
    throw new Error(msg);
  }
  return data as T;
}

function postJson<T>(path: string, body: unknown): Promise<T> {
  return httpJson<T>(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
}

function qs(params: Record<string, unknown>): string {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null) p.set(k, String(v));
  }
  return p.toString();
}

function triggerDownload(filename: string, content: string) {
  const blob = new Blob([content], { type: 'text/csv;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function afterWebSettingsSaved(saved: Settings) {
  if (!isWeb) return;
  const newToken = saved.web_console_token ?? '';
  if (newToken !== webToken) {
    webToken = newToken;
    try {
      localStorage.setItem(KEY_STORAGE, webToken);
    } catch {
      // ignore
    }
  }
  try {
    const curPort = Number(window.location.port || (window.location.protocol === 'https:' ? 443 : 80));
    if (saved.web_console_enabled && saved.web_console_port && saved.web_console_port !== curPort) {
      const host = window.location.hostname;
      const localHost = host === '127.0.0.1' || host === 'localhost' || host === '::1' || host === '[::1]';
      if (!saved.web_console_lan && !localHost) {
        window.alert(
          `监听端口已改为 ${saved.web_console_port}，且已限制仅本机访问，当前局域网连接将断开。请在运行 NetPulse 的本机打开 http://127.0.0.1:${saved.web_console_port}/`,
        );
      } else {
        const url = `${window.location.protocol}//${host}:${saved.web_console_port}/${
          webToken ? '?key=' + encodeURIComponent(webToken) : ''
        }`;
        window.setTimeout(() => {
          window.location.href = url;
        }, 120);
      }
    }
  } catch {
    // ignore
  }
  if (!saved.web_console_enabled) {
    window.setTimeout(() => {
      window.alert('网页配置服务已停用，当前页面将无法继续连接。可在桌面端设置中重新启用。');
    }, 80);
  }
}

type SettingsListener = (s: Settings) => void;
const webSettingsListeners = new Set<SettingsListener>();
// 本地设置写入序号：写入期间及完成后，丢弃写入前发出的轮询响应，避免旧设置回弹
let settingsMutationSeq = 0;

function notifyWebSettings(saved: Settings) {
  for (const l of Array.from(webSettingsListeners)) l(saved);
}

async function webInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const a = args || {};
  switch (command) {
    case 'get_snapshot':
      return httpJson<T>('/api/snapshot');
    case 'get_meta':
      return httpJson<T>('/api/meta');
    case 'get_settings':
      return httpJson<T>('/api/settings');
    case 'update_settings': {
      settingsMutationSeq++;
      const saved = await postJson<Settings>('/api/settings', a.settings);
      settingsMutationSeq++;
      afterWebSettingsSaved(saved);
      notifyWebSettings(saved);
      return saved as unknown as T;
    }
    case 'set_autostart': {
      settingsMutationSeq++;
      const saved = await postJson<Settings>('/api/autostart', { enable: a.enable });
      settingsMutationSeq++;
      afterWebSettingsSaved(saved);
      notifyWebSettings(saved);
      return saved as unknown as T;
    }
    case 'get_connections':
      return httpJson<T>('/api/connections');
    case 'get_rank':
      return httpJson<T>(
        '/api/rank?' +
          qs({ kind: a.kind, range: a.range, iface: a.iface, ssid: a.ssid, net: a.net }),
      );
    case 'get_history':
      return httpJson<T>('/api/history?' + qs({ days: a.days }));
    case 'get_breakdown':
      return httpJson<T>('/api/breakdown?' + qs({ kind: a.kind, days: a.days }));
    case 'get_period':
      return httpJson<T>('/api/period?' + qs({ start_hour: a.startHour, end_hour: a.endHour }));
    case 'get_proc_remotes':
      return httpJson<T>(
        '/api/proc_remotes?' +
          qs({ process: a.process, start_hour: a.startHour, end_hour: a.endHour }),
      );
    case 'get_clash_status':
      return httpJson<T>('/api/clash');
    case 'get_web_console_status':
      return httpJson<T>('/api/web');
    case 'web_console_firewall': {
      const r = await postJson<{ ok: boolean; message: string }>('/api/firewall', {});
      return r.message as unknown as T;
    }
    case 'export_csv': {
      const r = await httpJson<{ filename: string; content: string }>(
        '/api/export_csv?' + qs({ kind: a.kind, days: a.days }),
      );
      triggerDownload(r.filename, r.content);
      return r.filename as unknown as T;
    }
    case 'geoip_status':
      return httpJson<T>('/api/geoip/status');
    case 'download_geoip':
      return postJson<T>('/api/geoip/download', {});
    case 'update_status':
      return httpJson<T>('/api/update/status');
    case 'update_check':
      return postJson<T>('/api/update/check', {});
    case 'update_download':
      return postJson<T>('/api/update/download', {});
    case 'update_install':
      return postJson<T>('/api/update/install', {});
    case 'open_data_dir':
      throw new Error('网页端无法打开运行主机上的目录，请在桌面端设置页点击「打开目录」');
    case 'elevate':
      throw new Error('网页端无法提权重启，请在运行 NetPulse 的本机以管理员身份启动');
    case 'kill_process': {
      const ok = window.confirm(
        `确定要结束进程「${String(a.name ?? '')}」（PID ${String(a.pid ?? '')}）吗？\n该进程未保存的数据可能会丢失。`,
      );
      if (!ok) return false as unknown as T;
      return postJson<T>('/api/kill_process', { pid: a.pid, name: a.name });
    }
    case 'window_ready':
    case 'win_minimize':
    case 'win_hide':
    case 'win_close':
    case 'quit_app':
      return undefined as T;
    case 'restart_app':
      throw new Error('请在桌面端点击「立即重启」，网页端无法直接重启运行主机');
    case 'win_toggle_maximize':
      return false as T;
    default:
      throw new Error(`未知命令：${command}`);
  }
}

function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return isWeb ? webInvoke<T>(command, args) : invoke<T>(command, args);
}

/** 订阅实时采样：桌面端监听 Tauri tick 事件；网页端轮询 /api/snapshot */
export async function listenTick(cb: (s: Snapshot) => void): Promise<() => void> {
  if (!isWeb) {
    const un = await listen<Snapshot>('tick', (e) => cb(e.payload));
    return () => {
      un();
    };
  }
  let stopped = false;
  let timer: number | undefined;
  let delay = 1000;
  const poll = async () => {
    if (stopped) return;
    const started = performance.now();
    let next = delay;
    try {
      const s = await httpJson<Snapshot | null>('/api/snapshot');
      if (!stopped && s) {
        cb(s);
        next = Math.min(5000, Math.max(300, Number(s.refresh_ms) || 1000));
        delay = next;
      } else if (!s) {
        next = 300;
      }
    } catch {
      next = 1500;
    }
    if (stopped) return;
    const elapsed = performance.now() - started;
    timer = window.setTimeout(poll, Math.max(50, next - elapsed));
  };
  poll();
  return () => {
    stopped = true;
    if (timer !== undefined) window.clearTimeout(timer);
  };
}

/** 订阅设置变化：桌面端监听 Tauri settings 事件；网页端轮询 /api/settings */
export async function listenSettings(cb: (s: Settings) => void): Promise<() => void> {
  if (!isWeb) {
    const un: UnlistenFn = await listen<Settings>('settings', (e) => cb(e.payload));
    return () => {
      un();
    };
  }
  let stopped = false;
  let timer: number | undefined;
  let last = '';
  const emit: SettingsListener = (s) => {
    last = JSON.stringify(s);
    cb(s);
  };
  webSettingsListeners.add(emit);
  const poll = async () => {
    if (stopped) return;
    const seq = settingsMutationSeq;
    try {
      const s = await httpJson<Settings>('/api/settings');
      if (!stopped && seq === settingsMutationSeq) {
        const newToken = s.web_console_token ?? '';
        if (newToken !== webToken) {
          webToken = newToken;
          try {
            localStorage.setItem(KEY_STORAGE, webToken);
          } catch {
            // ignore
          }
        }
        const j = JSON.stringify(s);
        if (j !== last) {
          last = j;
          cb(s);
        }
      }
    } catch {
      // 网络短暂中断或服务已停用；保持页面，等待恢复
    }
    if (!stopped) timer = window.setTimeout(poll, 1200);
  };
  timer = window.setTimeout(poll, 1200);
  return () => {
    stopped = true;
    webSettingsListeners.delete(emit);
    if (timer !== undefined) window.clearTimeout(timer);
  };
}

export const cmd = {
  getSnapshot: () => call<Snapshot | null>('get_snapshot'),
  getMeta: () => call<MetaInfo>('get_meta'),
  getSettings: () => call<Settings>('get_settings'),
  updateSettings: (settings: Settings) => call<Settings>('update_settings', { settings }),
  setAutostart: (enable: boolean) => call<Settings>('set_autostart', { enable }),
  getConnections: () => call<ConnView[]>('get_connections'),
  getRank: (kind: 'proc' | 'remote', range: string, iface: string, ssid: string, net: NetClass) =>
    call<RankRow[]>('get_rank', { kind, range, iface, ssid, net }),
  getHistory: (days: number) => call<HistoryData>('get_history', { days }),
  getBreakdown: (kind: string, days: number) => call<KeyStat[]>('get_breakdown', { kind, days }),
  getPeriod: (startHour: number, endHour: number) =>
    call<PeriodData>('get_period', { startHour, endHour }),
  getProcRemotes: (process: string, startHour: number, endHour: number) =>
    call<KeyStat[]>('get_proc_remotes', { process, startHour, endHour }),
  getClashStatus: () => call<ClashStatus>('get_clash_status'),
  getWebConsoleStatus: () => call<WebConsoleStatus>('get_web_console_status'),
  webConsoleFirewall: () => call<string>('web_console_firewall'),
  exportCsv: (kind: string, days: number) => call<string | null>('export_csv', { kind, days }),
  geoipStatus: () => call<GeoStatus>('geoip_status'),
  downloadGeoip: () => call<GeoStatus>('download_geoip'),
  updateStatus: () => call<UpdateStatus>('update_status'),
  updateCheck: () => call<UpdateStatus>('update_check'),
  updateDownload: () => call<UpdateStatus>('update_download'),
  updateInstall: () => call<void>('update_install'),
  openDataDir: () => call<void>('open_data_dir'),
  elevate: () => call<void>('elevate'),
  killProcess: (pid: number, name: string) => call<boolean>('kill_process', { pid, name }),
  windowReady: () => call<void>('window_ready'),
  winMinimize: () => call<void>('win_minimize'),
  winToggleMaximize: () => call<boolean>('win_toggle_maximize'),
  winHide: () => call<void>('win_hide'),
  winClose: () => call<void>('win_close'),
  restartApp: () => call<void>('restart_app'),
  quitApp: () => call<void>('quit_app'),
};

/** 桌面端监听主窗口后台/恢复事件（隐藏、最小化、托盘恢复） */
export async function listenUiVisibility(cb: (visible: boolean) => void): Promise<() => void> {
  if (isWeb) return () => {};
  const un = await listen<boolean>('ui-visibility', (e) => cb(e.payload));
  return () => {
    un();
  };
}

/** 桌面端监听「隐藏后释放内存」事件：清空图表缓存等 */
export async function listenReleaseMemory(cb: () => void): Promise<() => void> {
  if (isWeb) return () => {};
  const un = await listen('ui-release-memory', () => cb());
  return () => {
    un();
  };
}