import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { cmd, type ConnView, type MetaInfo, type Settings } from '../api';
import { SearchGlyph } from '../components/Icons';
import { fmtRate, stateClass } from '../format';
import { useUiHidden } from '../uiVisibility';

interface Props {
  settings: Settings;
  meta: MetaInfo;
  onElevate: () => void;
}

type SortKey = 'process' | 'proto' | 'local' | 'remote' | 'geo' | 'state' | 'rx' | 'tx';
type SortDir = 'asc' | 'desc';

interface SortState {
  key: SortKey;
  dir: SortDir;
}

const ROW_H_DEFAULT = 45;
const OVERSCAN = 8;
const CONN_REFRESH_OPTIONS = [1000, 2000, 5000, 10000, 30000];

const collator = new Intl.Collator('zh-Hans-CN', { numeric: true, sensitivity: 'base' });

function fmtAddr(addr: string, port: number, family: number): string {
  if (!addr) return '—';
  const a = family === 6 ? `[${addr}]` : addr;
  return port ? `${a}:${port}` : a;
}

function computeIpKey(addr: string, family: number): bigint | null {
  if (!addr) return null;
  if (family === 4) {
    const parts = addr.split('.');
    if (parts.length !== 4) return null;
    let n = 0n;
    for (const p of parts) {
      const v = Number(p);
      if (!Number.isInteger(v) || v < 0 || v > 255) return null;
      n = (n << 8n) + BigInt(v);
    }
    return n;
  }
  let s = addr.split('%')[0].toLowerCase();
  if (!s.includes(':')) return null;
  const lastColon = s.lastIndexOf(':');
  const v4tail = s.slice(lastColon + 1);
  if (v4tail.includes('.')) {
    const v4 = v4tail.split('.').map(Number);
    if (v4.length !== 4 || v4.some((v) => !Number.isInteger(v) || v < 0 || v > 255)) return null;
    s = `${s.slice(0, lastColon + 1)}${(((v4[0] << 8) | v4[1]) >>> 0).toString(16)}:${(((v4[2] << 8) | v4[3]) >>> 0).toString(16)}`;
  }
  const halves = s.split('::');
  if (halves.length > 2) return null;
  const head = halves[0] ? halves[0].split(':') : [];
  const tail = halves.length === 2 && halves[1] ? halves[1].split(':') : [];
  const missing = 8 - head.length - tail.length;
  if ((halves.length === 1 && missing !== 0) || (halves.length === 2 && missing < 0)) return null;
  const groups = [...head, ...Array<string>(Math.max(0, missing)).fill('0'), ...tail];
  if (groups.length !== 8) return null;
  let n = 0n;
  for (const g of groups) {
    const v = parseInt(g, 16);
    if (!Number.isFinite(v) || v < 0 || v > 0xffff) return null;
    n = (n << 16n) + BigInt(v);
  }
  return n;
}

const ipKeyCache = new Map<string, bigint | null>();
function ipKey(addr: string, family: number): bigint | null {
  const key = `${family}|${addr}`;
  const hit = ipKeyCache.get(key);
  if (hit !== undefined) return hit;
  const v = computeIpKey(addr, family);
  if (ipKeyCache.size > 50_000) ipKeyCache.clear();
  ipKeyCache.set(key, v);
  return v;
}

function cmpText(a: string, b: string, dir: number): number {
  const x = a.trim();
  const y = b.trim();
  if (!x && !y) return 0;
  if (!x) return 1;
  if (!y) return -1;
  return collator.compare(x, y) * dir;
}

function cmpAddr(a: ConnView, b: ConnView, local: boolean, dir: number): number {
  const aa = local ? a.local_addr : a.remote_addr;
  const bb = local ? b.local_addr : b.remote_addr;
  if (!aa && !bb) return 0;
  if (!aa) return 1;
  if (!bb) return -1;
  if (a.family !== b.family) return (a.family - b.family) * dir;
  const ka = ipKey(aa, a.family);
  const kb = ipKey(bb, b.family);
  if (ka !== null && kb !== null && ka !== kb) return (ka < kb ? -1 : 1) * dir;
  const ap = local ? a.local_port : a.remote_port;
  const bp = local ? b.local_port : b.remote_port;
  if (ap !== bp) return (ap - bp) * dir;
  return aa.localeCompare(bb) * dir;
}

export default function Connections({ settings, meta, onElevate }: Props) {
  const [conns, setConns] = useState<ConnView[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [query, setQuery] = useState('');
  const [proto, setProto] = useState<'all' | 'TCP' | 'UDP'>('all');
  const [stateF, setStateF] = useState<'all' | 'ESTABLISHED' | 'LISTEN' | '近期'>('all');
  const [netF, setNetF] = useState<'all' | 'lan' | 'wan'>('all');
  const [sort, setSort] = useState<SortState>({ key: 'rx', dir: 'desc' });
  const binary = settings.unit_binary;
  const uiHidden = useUiHidden();
  const refreshMs = CONN_REFRESH_OPTIONS.includes(Number(settings.connections_refresh_ms))
    ? Number(settings.connections_refresh_ms)
    : 2000;

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const rafRef = useRef<number | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportH, setViewportH] = useState(720);
  const [rowH, setRowH] = useState(ROW_H_DEFAULT);

  const toggleSort = (key: SortKey) => {
    setSort((prev) =>
      prev.key === key
        ? { key, dir: prev.dir === 'asc' ? 'desc' : 'asc' }
        : { key, dir: key === 'rx' || key === 'tx' ? 'desc' : 'asc' },
    );
  };

  const arrow = (key: SortKey) =>
    sort.key === key ? <span className="arrow">{sort.dir === 'asc' ? '↑' : '↓'}</span> : null;

  // 串行轮询：上一次请求返回后才开始计时下一次，避免连接表很大 / 响应慢时请求越堆越多
  useEffect(() => {
    if (uiHidden) return;
    let alive = true;
    let timer: number | undefined;
    const load = async () => {
      try {
        const c = await cmd.getConnections();
        if (!alive) return;
        setConns(c);
        setLoaded(true);
      } catch (e) {
        console.error(e);
      }
      if (alive) timer = window.setTimeout(load, refreshMs);
    };
    load();
    return () => {
      alive = false;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [uiHidden, refreshMs]);

  const counts = useMemo(() => {
    let est = 0;
    let listen = 0;
    let recent = 0;
    let udp = 0;
    let lan = 0;
    for (const c of conns) {
      if (c.state === 'ESTABLISHED') est++;
      if (c.state === 'LISTEN') listen++;
      if (c.recent) recent++;
      if (c.proto === 'UDP') udp++;
      if (c.lan) lan++;
    }
    return { all: conns.length, est, listen, recent, udp, lan, wan: conns.length - lan };
  }, [conns]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    let list = conns.filter((c) => {
      if (proto !== 'all' && c.proto !== proto) return false;
      if (netF === 'lan' && !c.lan) return false;
      if (netF === 'wan' && c.lan) return false;
      if (stateF !== 'all') {
        if (stateF === '近期') {
          if (!c.recent) return false;
        } else if (c.state !== stateF) {
          return false;
        }
      }
      if (!q) return true;
      const hay =
        `${c.process} ${c.pid} ${c.remote_addr} ${c.remote_port} ${c.local_addr} ${c.local_port} ${c.host ?? ''} ${c.geo?.label ?? ''} ${c.state}`.toLowerCase();
      return hay.includes(q);
    });
    const dir = sort.dir === 'asc' ? 1 : -1;
    list = [...list].sort((a, b) => {
      let r = 0;
      switch (sort.key) {
        case 'process':
          r = cmpText(a.process, b.process, dir) || (a.pid - b.pid) * dir;
          break;
        case 'proto':
          r = cmpText(a.proto, b.proto, dir) || (a.family - b.family) * dir;
          break;
        case 'local':
          r = cmpAddr(a, b, true, dir);
          break;
        case 'remote':
          r = cmpAddr(a, b, false, dir);
          break;
        case 'geo':
          r = cmpText(a.geo?.label || a.host || '', b.geo?.label || b.host || '', dir);
          if (r === 0) r = cmpText(a.host ?? '', b.host ?? '', dir);
          break;
        case 'state':
          r = cmpText(a.state, b.state, dir);
          break;
        case 'rx':
          r = (a.rx_rate - b.rx_rate) * dir;
          break;
        case 'tx':
          r = (a.tx_rate - b.tx_rate) * dir;
          break;
      }
      if (r !== 0) return r;
      return b.rx_rate + b.tx_rate - (a.rx_rate + a.tx_rate) || cmpText(a.process, b.process, 1) || a.pid - b.pid;
    });
    return list;
  }, [conns, query, proto, stateF, netF, sort]);

  // 筛选 / 排序条件改变时回到表头
  useEffect(() => {
    const el = scrollRef.current;
    if (el) el.scrollTop = 0;
    setScrollTop(0);
  }, [query, proto, stateF, netF, sort]);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const update = () => setViewportH(el.clientHeight || 720);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // 首次渲染后实测行高，保证虚拟滚动偏移精确
  useLayoutEffect(() => {
    const tr = scrollRef.current?.querySelector<HTMLTableRowElement>('tbody tr.conn-row');
    if (!tr) return;
    const h = tr.getBoundingClientRect().height;
    if (h > 20 && Math.abs(h - rowH) > 0.5) setRowH(h);
  }, [filtered.length, rowH]);

  const handleScroll = useCallback(() => {
    if (rafRef.current !== null) return;
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = null;
      const el = scrollRef.current;
      if (el) setScrollTop(el.scrollTop);
    });
  }, []);

  useEffect(
    () => () => {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
    },
    [],
  );

  // 只渲染视口附近的少量行：几千上万条连接时不再生成海量 DOM，网页端也不会卡死
  const rowHUse = rowH > 20 ? rowH : ROW_H_DEFAULT;
  const startIdx = filtered.length === 0 ? 0 : Math.max(0, Math.floor(scrollTop / rowHUse) - OVERSCAN);
  const endIdx =
    filtered.length === 0
      ? 0
      : Math.min(filtered.length, Math.ceil((scrollTop + viewportH) / rowHUse) + OVERSCAN);
  const visible = filtered.slice(startIdx, endIdx);
  const topPad = startIdx * rowHUse;
  const bottomPad = Math.max(0, (filtered.length - endIdx) * rowHUse);
  const refreshSec = Math.max(1, Math.round(refreshMs / 1000));

  return (
    <div className="page page-fill">
      {!meta.etw_active && (
        <div className="banner banner-warn banner-slim">
          <div>
            <strong>ETW 未启用</strong>
            <span className="muted"> — 仅显示系统连接表；流量、域名与近期 UDP 远端不可用。</span>
          </div>
          {!meta.admin && (
            <button className="btn btn-primary" onClick={onElevate}>
              以管理员身份重启
            </button>
          )}
        </div>
      )}

      <div className="toolbar">
        <div className="searchbox">
          <SearchGlyph />
          <input
            type="text"
            placeholder="搜索进程、IP、端口、域名"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            spellCheck={false}
          />
        </div>
        <div className="seg">
          {(['all', 'TCP', 'UDP'] as const).map((p) => (
            <button key={p} className={proto === p ? 'on' : ''} onClick={() => setProto(p)}>
              {p === 'all' ? '全部协议' : p}
            </button>
          ))}
        </div>
        <div className="seg" title="按远端地址划分：私有 / 保留地址及同 /64 前缀的 IPv6 邻居算局域网">
          {(
            [
              ['all', '全部网络'],
              ['lan', '局域网'],
              ['wan', '外网'],
            ] as const
          ).map(([v, l]) => (
            <button key={v} className={netF === v ? 'on' : ''} onClick={() => setNetF(v)}>
              {l}
            </button>
          ))}
        </div>
        <select className="select" value={stateF} onChange={(e) => setStateF(e.target.value as typeof stateF)}>
          <option value="all">全部状态</option>
          <option value="ESTABLISHED">ESTABLISHED</option>
          <option value="LISTEN">LISTEN</option>
          <option value="近期">近期（ETW）</option>
        </select>
        <span className="muted small">
          共 {filtered.length} 条 · 已建立 {counts.est} · 监听 {counts.listen} · UDP {counts.udp} · 近期 {counts.recent} · 局域网 {counts.lan} · 外网 {counts.wan}
        </span>
      </div>

      <div className="card table-card conns-card" ref={scrollRef} onScroll={handleScroll}>
        <table className="table conns-table">
          <colgroup>
            <col style={{ width: '16%' }} />
            <col style={{ width: '5.5%' }} />
            <col style={{ width: '15%' }} />
            <col style={{ width: '21.5%' }} />
            <col style={{ width: '18%' }} />
            <col style={{ width: '9%' }} />
            <col style={{ width: '7.5%' }} />
            <col style={{ width: '7.5%' }} />
          </colgroup>
          <thead>
            <tr>
              <th className="th-sort" onClick={() => toggleSort('process')}>
                进程{arrow('process')}
              </th>
              <th className="th-sort" onClick={() => toggleSort('proto')}>
                协议{arrow('proto')}
              </th>
              <th className="th-sort" onClick={() => toggleSort('local')}>
                本地地址{arrow('local')}
              </th>
              <th className="th-sort" onClick={() => toggleSort('remote')}>
                远程地址{arrow('remote')}
              </th>
              <th className="th-sort" onClick={() => toggleSort('geo')}>
                归属地 / 域名{arrow('geo')}
              </th>
              <th className="th-sort" onClick={() => toggleSort('state')}>
                状态{arrow('state')}
              </th>
              <th className="num th-sort" onClick={() => toggleSort('rx')}>
                下载速率{arrow('rx')}
              </th>
              <th className="num th-sort" onClick={() => toggleSort('tx')}>
                上传速率{arrow('tx')}
              </th>
            </tr>
          </thead>
          <tbody>
            {filtered.length === 0 && (
              <tr>
                <td colSpan={8} className="empty-inline">
                  {loaded ? (query ? '没有匹配的连接' : '暂无连接') : '正在读取连接表…'}
                </td>
              </tr>
            )}
            {topPad > 0 && (
              <tr className="conn-spacer" aria-hidden="true">
                <td colSpan={8} style={{ height: topPad }} />
              </tr>
            )}
            {visible.map((c, j) => (
              <tr
                className="conn-row"
                key={`${c.proto}-${c.pid}-${c.local_addr}-${c.local_port}-${c.remote_addr}-${c.remote_port}-${startIdx + j}`}
              >
                <td>
                  <span className="cell-main" title={c.process}>
                    {c.process}
                  </span>
                  <span className="cell-sub">PID {c.pid}</span>
                </td>
                <td>
                  <span className={`proto proto-${c.proto.toLowerCase()}`}>{c.proto}</span>
                  <span className="cell-sub-inline muted">v{c.family}</span>
                </td>
                <td className="mono addr-cell" title={fmtAddr(c.local_addr, c.local_port, c.family)}>
                  <div className="addr-wrap">
                    <span className="addr-text">{fmtAddr(c.local_addr, c.local_port, c.family)}</span>
                  </div>
                </td>
                <td className="mono addr-cell remote" title={fmtAddr(c.remote_addr, c.remote_port, c.family)}>
                  <div className="addr-wrap">
                    <span className="addr-text">{fmtAddr(c.remote_addr, c.remote_port, c.family)}</span>
                    {c.remote_addr && <span className={`net-tag ${c.lan ? 'net-lan' : 'net-wan'}`}>{c.lan ? '局域' : '外网'}</span>}
                  </div>
                </td>
                <td className="geo-cell" title={`${c.geo?.label ?? ''}${c.host ? ' · ' + c.host : ''}`}>
                  {c.geo ? <span className={`cell-main ${c.geo.private ? 'muted' : ''}`}>{c.geo.label}</span> : <span className="cell-main muted">—</span>}
                  {c.host && <span className="cell-sub mono">{c.host}</span>}
                </td>
                <td>
                  <span className={`state ${stateClass(c.state)}`}>{c.state}</span>
                </td>
                <td className="num rx">{c.rx_rate > 0 ? fmtRate(c.rx_rate, binary) : '—'}</td>
                <td className="num tx">{c.tx_rate > 0 ? fmtRate(c.tx_rate, binary) : '—'}</td>
              </tr>
            ))}
            {bottomPad > 0 && (
              <tr className="conn-spacer" aria-hidden="true">
                <td colSpan={8} style={{ height: bottomPad }} />
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <div className="footnote muted small">
        每 {refreshSec} 秒刷新（可在设置 → 连接页刷新间隔调整）· 状态取系统 TCP/UDP 连接表，速率与流量来自 ETW；「近期」为系统表中已消失但 60 秒内有流量的连接 · 远程 IP 归属与域名异步加载后自动显示
      </div>
    </div>
  );
}