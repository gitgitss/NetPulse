import { invoke } from '@tauri-apps/api/core';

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
}

export interface Settings {
  refresh_ms: number;
  retention_days: number;
  close_to_tray: boolean;
  autostart: boolean;
  unit_binary: boolean;
  theme: string; // system | light | dark
  dns_resolve: boolean;
  geoip_enabled: boolean;
  tray_tooltip: boolean;
  excluded_processes: string[];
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

export const cmd = {
  getSnapshot: () => invoke<Snapshot | null>('get_snapshot'),
  getMeta: () => invoke<MetaInfo>('get_meta'),
  getSettings: () => invoke<Settings>('get_settings'),
  updateSettings: (settings: Settings) => invoke<Settings>('update_settings', { settings }),
  setAutostart: (enable: boolean) => invoke<Settings>('set_autostart', { enable }),
  getConnections: () => invoke<ConnView[]>('get_connections'),
  getRank: (kind: 'proc' | 'remote', range: string, iface: string, ssid: string, net: NetClass) =>
    invoke<RankRow[]>('get_rank', { kind, range, iface, ssid, net }),
  getHistory: (days: number) => invoke<HistoryData>('get_history', { days }),
  getBreakdown: (kind: string, days: number) => invoke<KeyStat[]>('get_breakdown', { kind, days }),
  getPeriod: (startHour: number, endHour: number) =>
    invoke<PeriodData>('get_period', { startHour, endHour }),
  exportCsv: (kind: string, days: number) => invoke<string | null>('export_csv', { kind, days }),
  geoipStatus: () => invoke<GeoStatus>('geoip_status'),
  downloadGeoip: () => invoke<GeoStatus>('download_geoip'),
  openDataDir: () => invoke<void>('open_data_dir'),
  elevate: () => invoke<void>('elevate'),
  killProcess: (pid: number, name: string) => invoke<boolean>('kill_process', { pid, name }),
  windowReady: () => invoke<void>('window_ready'),
  winMinimize: () => invoke<void>('win_minimize'),
  winToggleMaximize: () => invoke<boolean>('win_toggle_maximize'),
  winHide: () => invoke<void>('win_hide'),
  winClose: () => invoke<void>('win_close'),
  quitApp: () => invoke<void>('quit_app'),
};