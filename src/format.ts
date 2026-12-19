export function fmtBytes(bytes: number, binary = true): string {
  const unit = binary ? 1024 : 1000;
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = Math.max(0, bytes);
  let i = 0;
  while (v >= unit && i < units.length - 1) {
    v /= unit;
    i++;
  }
  if (i === 0) return `${v.toFixed(0)} ${units[i]}`;
  if (v >= 100) return `${v.toFixed(0)} ${units[i]}`;
  if (v >= 10) return `${v.toFixed(1)} ${units[i]}`;
  return `${v.toFixed(2)} ${units[i]}`;
}

export function fmtRate(bytesPerSec: number, binary = true): string {
  return `${fmtBytes(bytesPerSec, binary)}/s`;
}

export function fmtBps(bps: number): string {
  if (!bps || bps <= 0) return '—';
  if (bps >= 1e9) return `${(bps / 1e9).toFixed(bps >= 1e10 ? 0 : 1)} Gbps`;
  if (bps >= 1e6) return `${(bps / 1e6).toFixed(bps >= 1e8 ? 0 : 1)} Mbps`;
  if (bps >= 1e3) return `${(bps / 1e3).toFixed(0)} Kbps`;
  return `${bps} bps`;
}

export function fmtMac(mac: string): string {
  return mac || '—';
}

export function fmtPct(part: number, total: number): string {
  if (!total) return '0%';
  const p = (part / total) * 100;
  return p >= 10 ? `${p.toFixed(0)}%` : `${p.toFixed(1)}%`;
}

export function fmtClockHour(hourSec: number): string {
  const d = new Date(hourSec * 1000);
  return `${String(d.getHours()).padStart(2, '0')}:00`;
}

export function fmtShortDate(date: string): string {
  // "2026-12-19" -> "12-19"
  return date.length >= 10 ? date.slice(5) : date;
}

export function fmtTimeAgo(tsMs: number): string {
  if (!tsMs) return '—';
  const s = Math.max(0, Math.round((Date.now() - tsMs) / 1000));
  if (s < 5) return '刚刚';
  if (s < 60) return `${s} 秒前`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} 分钟前`;
  return `${Math.floor(m / 60)} 小时前`;
}

export function kindLabel(kind: string): string {
  switch (kind) {
    case 'wifi':
      return 'Wi-Fi';
    case 'ethernet':
      return '以太网';
    case 'virtual':
      return '虚拟网卡';
    default:
      return '其他';
  }
}

export function stateClass(state: string): string {
  switch (state) {
    case 'ESTABLISHED':
      return 'st-ok';
    case 'LISTEN':
      return 'st-listen';
    case '近期':
      return 'st-recent';
    case 'TIME_WAIT':
    case 'CLOSE_WAIT':
    case 'FIN_WAIT1':
    case 'FIN_WAIT2':
    case 'LAST_ACK':
      return 'st-closing';
    default:
      return 'st-other';
  }
}