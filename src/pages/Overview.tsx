import { useEffect, useState } from 'react';
import {
  cmd,
  type IfaceView,
  type MetaInfo,
  type RankRow,
  type Settings,
  type Snapshot,
  type SplitPoint,
} from '../api';
import { KindIcon, SignalBars, WifiGlyph } from '../components/Icons';
import RateChart from '../components/RateChart';
import { fmtBps, fmtBytes, fmtRate, kindLabel } from '../format';
import { useUiHidden } from '../uiVisibility';

interface Props {
  snap: Snapshot | null;
  settings: Settings;
  meta: MetaInfo;
  points: SplitPoint[];
  onElevate: () => void;
}

const RANGES: { id: string; label: string; full: string }[] = [
  { id: '5m', label: '5 分钟', full: '近 5 分钟' },
  { id: '30m', label: '30 分钟', full: '近 30 分钟' },
  { id: '1h', label: '1 小时', full: '近 1 小时' },
  { id: '3h', label: '3 小时', full: '近 3 小时' },
  { id: '1d', label: '1 天', full: '近 1 天' },
  { id: '3d', label: '3 天', full: '近 3 天' },
  { id: '7d', label: '7 天', full: '近 7 天' },
  { id: '30d', label: '30 天', full: '近 30 天' },
];

export default function Overview({ snap, settings, meta, points, onElevate }: Props) {
  const binary = settings.unit_binary;
  const [range, setRange] = useState('5m');
  const [iface, setIface] = useState('');
  const [ssid, setSsid] = useState('');
  const [ranks, setRanks] = useState<{
    procLan: RankRow[];
    procWan: RankRow[];
    remoteLan: RankRow[];
    remoteWan: RankRow[];
  }>({ procLan: [], procWan: [], remoteLan: [], remoteWan: [] });
  const [rankLoaded, setRankLoaded] = useState(false);
  const uiHidden = useUiHidden();

  useEffect(() => {
    if (uiHidden) return;
    let alive = true;
    const load = async () => {
      try {
        const [pl, pw, rl, rw] = await Promise.all([
          cmd.getRank('proc', range, iface, ssid, 'lan'),
          cmd.getRank('proc', range, iface, ssid, 'wan'),
          cmd.getRank('remote', range, iface, ssid, 'lan'),
          cmd.getRank('remote', range, iface, ssid, 'wan'),
        ]);
        if (alive) {
          setRanks({ procLan: pl, procWan: pw, remoteLan: rl, remoteWan: rw });
          setRankLoaded(true);
        }
      } catch (e) {
        console.error(e);
      }
    };
    load();
    const id = window.setInterval(load, 2500);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [range, iface, ssid, uiHidden]);

  if (!snap) {
    return (
      <div className="page">
        <div className="center-hint">正在等待首个采样…</div>
      </div>
    );
  }
  const active = snap.ifaces.filter((i) => i.up);
  const inactive = snap.ifaces.filter((i) => !i.up);
  const rate = snap.rate;
  const today = snap.today;
  const session = snap.session;
  const peak = points.reduce(
    (m, p) => ({
      lanRx: Math.max(m.lanRx, p.lan.rx),
      lanTx: Math.max(m.lanTx, p.lan.tx),
      wanRx: Math.max(m.wanRx, p.wan.rx),
      wanTx: Math.max(m.wanTx, p.wan.tx),
    }),
    { lanRx: 0, lanTx: 0, wanRx: 0, wanTx: 0 },
  );
  const lanSeries = points.map((p) => ({ rx: p.lan.rx, tx: p.lan.tx }));
  const wanSeries = points.map((p) => ({ rx: p.wan.rx, tx: p.wan.tx }));
  const sampleCount = Math.min(60, points.length);
  const spanSec = Math.round((sampleCount * snap.refresh_ms) / 1000);

  const ifaceNames: string[] = [];
  const ssidNames: string[] = [];
  for (const it of snap.ifaces) {
    ifaceNames.push(it.name);
    const s = it.wifi?.ssid;
    if (s && !ssidNames.includes(s)) ssidNames.push(s);
  }
  // 隧道 / 未匹配到网卡的本端地址统一归到「未知网卡」
  if (!ifaceNames.includes('未知网卡')) ifaceNames.push('未知网卡');
  const curRange = RANGES.find((r) => r.id === range) ?? RANGES[0];
  const scopeParts: string[] = [];
  if (ssid) scopeParts.push(`Wi-Fi：${ssid}`);
  if (iface) scopeParts.push(`网卡：${iface}`);
  const scopeText = scopeParts.length ? scopeParts.join(' · ') : '全部网卡';
  const changeIface = (v: string) => {
    setIface(v);
    if (v && ssid) {
      const it = snap.ifaces.find((i) => i.name === v);
      if ((it?.wifi?.ssid ?? '') !== ssid) setSsid('');
    }
  };
  const changeSsid = (v: string) => {
    setSsid(v);
    if (v && iface) {
      const it = snap.ifaces.find((i) => i.name === iface);
      if ((it?.wifi?.ssid ?? '') !== v) setIface('');
    }
  };

  const rankedCards: { key: string; title: string; kind: 'proc' | 'remote'; net: 'lan' | 'wan'; rows: RankRow[] }[] = [
    { key: 'proc-lan', title: '进程排行 Top 10', kind: 'proc', net: 'lan', rows: ranks.procLan },
    { key: 'remote-lan', title: '远程 IP 排行 Top 10', kind: 'remote', net: 'lan', rows: ranks.remoteLan },
    { key: 'proc-wan', title: '进程排行 Top 10', kind: 'proc', net: 'wan', rows: ranks.procWan },
    { key: 'remote-wan', title: '远程 IP 排行 Top 10', kind: 'remote', net: 'wan', rows: ranks.remoteWan },
  ];
  const rankGroups: { net: 'lan' | 'wan'; label: string; cards: typeof rankedCards }[] = [
    { net: 'lan', label: '局域网', cards: rankedCards.filter((c) => c.net === 'lan') },
    { net: 'wan', label: '外网', cards: rankedCards.filter((c) => c.net === 'wan') },
  ];

  return (
    <div className="page page-scroll">
      {!snap.etw_active && (
        <div className="banner banner-warn">
          <div>
            <strong>受限模式：未启用 ETW 进程级流量采集</strong>
            <div className="muted">
              {snap.etw_error || '需要管理员权限。'}
              受限模式下无法按目的地址区分局域网与外网，网卡计数统一计入「外网」。
            </div>
          </div>
          {!meta.admin && (
            <button className="btn btn-primary" onClick={onElevate}>
              以管理员身份重启
            </button>
          )}
        </div>
      )}

      <section className="net-stat-grid">
        <NetStatCard
          net="lan"
          label="局域网"
          rate={rate.lan}
          today={today.lan}
          session={session.lan}
          peakRx={peak.lanRx}
          peakTx={peak.lanTx}
          binary={binary}
        />
        <NetStatCard
          net="wan"
          label="外网"
          rate={rate.wan}
          today={today.wan}
          session={session.wan}
          peakRx={peak.wanRx}
          peakTx={peak.wanTx}
          binary={binary}
        />
      </section>

      <section className="card chart-card">
        <div className="card-head">
          <h2>实时速率</h2>
          <div className="legend">
            <span className="lg rx">下载 {fmtRate(rate.lan.rx + rate.wan.rx, binary)}</span>
            <span className="lg tx">上传 {fmtRate(rate.lan.tx + rate.wan.tx, binary)}</span>
          </div>
        </div>
        <div className="chart-split">
          <div className="chart-col">
            <div className="chart-col-head">
              <span className="cell-strong">局域网</span>
              <span className="rx small">↓ {fmtRate(rate.lan.rx, binary)}</span>
              <span className="tx small">↑ {fmtRate(rate.lan.tx, binary)}</span>
            </div>
            <RateChart data={lanSeries} binary={binary} height={150} capacity={60} intervalMs={snap.refresh_ms} tick={snap.ts_ms} />
          </div>
          <div className="chart-col">
            <div className="chart-col-head">
              <span className="cell-strong">外网</span>
              <span className="rx small">↓ {fmtRate(rate.wan.rx, binary)}</span>
              <span className="tx small">↑ {fmtRate(rate.wan.tx, binary)}</span>
            </div>
            <RateChart data={wanSeries} binary={binary} height={150} capacity={60} intervalMs={snap.refresh_ms} tick={snap.ts_ms} />
          </div>
        </div>
        <div className="muted small">
          最近 {sampleCount} 次采样（约 {spanSec} 秒）· 全局速率由 ETW 统计并已排除 127.0.0.1 回环流量；
          {snap.etw_active
            ? ' 局域网 = 私有 / 保留地址及与本机同 /64 前缀的 IPv6 邻居，其余为外网'
            : ' 受限模式无法按目的地址区分局域网与外网，网卡计数统一计入外网'}
        </div>
      </section>

      <section>
        <h2 className="section-title">
          在用网卡 <span className="count">{active.length}</span>
        </h2>
        {active.length === 0 ? (
          <div className="card empty">没有处于连接状态的网卡</div>
        ) : (
          <div className="iface-grid">
            {active.map((it) => (
              <IfaceCard key={it.index} it={it} settings={settings} etwActive={snap.etw_active} />
            ))}
          </div>
        )}
      </section>

      <section className="rank-section">
        <div className="rank-toolbar">
          <div className="seg seg-wrap" role="tablist" aria-label="统计时间段">
            {RANGES.map((r) => (
              <button key={r.id} className={range === r.id ? 'on' : ''} onClick={() => setRange(r.id)}>
                {r.label}
              </button>
            ))}
          </div>
          <select className="select" value={iface} onChange={(e) => changeIface(e.target.value)} title="按网卡筛选">
            <option value="">全部网卡</option>
            {ifaceNames.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
          <select className="select" value={ssid} onChange={(e) => changeSsid(e.target.value)} title="按 Wi-Fi（SSID）筛选">
            <option value="">全部 Wi-Fi</option>
            {ssidNames.map((n) => (
              <option key={n} value={n}>
                {n}
              </option>
            ))}
          </select>
          <span className="muted small rank-scope" title={`${curRange.full} · ${scopeText}`}>
            {curRange.full} · {scopeText}
          </span>
        </div>

        <div className="rank-groups">
          {rankGroups.map((grp) => (
            <div key={grp.net} className={`rank-group rank-group-${grp.net}`}>
              <div className="rank-group-head">
                <span className={`net-dot net-${grp.net}`} />
                <h3>{grp.label}</h3>
                <span className="muted small">进程排行与远程 IP 排行</span>
              </div>
              <div className="rank-group-cols">
                {grp.cards.map((c) => (
                  <RankCard
                    key={c.key}
                    title={c.title}
                    kind={c.kind}
                    net={c.net}
                    rows={c.rows}
                    binary={binary}
                    loaded={rankLoaded}
                    etwActive={snap.etw_active}
                  />
                ))}
              </div>
            </div>
          ))}
        </div>

        <div className="muted small rank-note">
          5 分钟 / 30 分钟 / 1 小时为滚动窗口（本次运行内按分钟聚合，启动不足 1 小时时按已有数据）；3 小时及以上按整点小时桶聚合；按网卡 / Wi-Fi 的归属依据每条连接的本端 IP；
          局域网 / 外网按远端地址划分（私有 / 保留地址及同 /64 前缀的 IPv6 邻居算局域网，其余算外网）。
        </div>
      </section>

      {inactive.length > 0 && (
        <details className="card details">
          <summary>其他网卡（未连接 · {inactive.length}）</summary>
          <table className="table compact">
            <thead>
              <tr>
                <th>名称</th>
                <th>描述</th>
                <th>类型</th>
                <th>MAC</th>
                <th>状态</th>
              </tr>
            </thead>
            <tbody>
              {inactive.map((it) => (
                <tr key={it.index}>
                  <td>{it.name}</td>
                  <td className="muted">{it.description}</td>
                  <td>{kindLabel(it.kind)}</td>
                  <td className="mono muted">{it.mac || '—'}</td>
                  <td className="muted">{it.oper_up ? '未获取到 IP' : '已断开'}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </details>
      )}
    </div>
  );
}

function NetStatCard({
  net,
  label,
  rate,
  today,
  session,
  peakRx,
  peakTx,
  binary,
}: {
  net: 'lan' | 'wan';
  label: string;
  rate: { rx: number; tx: number };
  today: { rx: number; tx: number };
  session: { rx: number; tx: number };
  peakRx: number;
  peakTx: number;
  binary: boolean;
}) {
  return (
    <div className={`card net-stat-card net-card-${net}`}>
      <div className="net-card-head">
        <span className={`net-dot net-${net}`} />
        <h2>{label}</h2>
        <span className="muted small">实时网速与流量</span>
      </div>
      <div className="net-stat-items">
        <div className="net-stat-item">
          <div className="stat-label">实时下载</div>
          <div className="stat-value sm rx">{fmtRate(rate.rx, binary)}</div>
          <div className="stat-sub">峰值 {fmtRate(peakRx, binary)}</div>
        </div>
        <div className="net-stat-item">
          <div className="stat-label">实时上传</div>
          <div className="stat-value sm tx">{fmtRate(rate.tx, binary)}</div>
          <div className="stat-sub">峰值 {fmtRate(peakTx, binary)}</div>
        </div>
        <div className="net-stat-item">
          <div className="stat-label">今日流量</div>
          <div className="stat-value sm">{fmtBytes(today.rx + today.tx, binary)}</div>
          <div className="stat-sub">
            <span className="rx">↓ {fmtBytes(today.rx, binary)}</span>
            <span className="tx">↑ {fmtBytes(today.tx, binary)}</span>
          </div>
        </div>
        <div className="net-stat-item">
          <div className="stat-label">本次运行</div>
          <div className="stat-value sm">{fmtBytes(session.rx + session.tx, binary)}</div>
          <div className="stat-sub">
            <span className="rx">↓ {fmtBytes(session.rx, binary)}</span>
            <span className="tx">↑ {fmtBytes(session.tx, binary)}</span>
          </div>
        </div>
      </div>
    </div>
  );
}

function RankCard({
  title,
  kind,
  net,
  rows,
  binary,
  loaded,
  etwActive,
}: {
  title: string;
  kind: 'proc' | 'remote';
  net: 'lan' | 'wan';
  rows: RankRow[];
  binary: boolean;
  loaded: boolean;
  etwActive: boolean;
}) {
  const what = kind === 'proc' ? '进程' : '远程 IP';
  const netLabel = net === 'lan' ? '局域网' : '外网';
  return (
    <div className={`card rank-card rank-card-${net}`}>
      <div className="card-head">
        <h2>{title}</h2>
        <div className="rank-card-tags">
          <span className="muted small">按总流量</span>
          <span className={`net-tag net-${net}`}>{netLabel}</span>
        </div>
      </div>
      {!etwActive ? (
        <div className="empty-inline">需要 ETW（管理员权限）。按网卡 / Wi-Fi 的{what}流量依赖 ETW 逐流归属</div>
      ) : rows.length === 0 ? (
        <div className="empty-inline">{loaded ? `该时间段 / 筛选条件下暂无${netLabel}${what}流量` : '正在加载…'}</div>
      ) : (
        <table className="table compact">
          <thead>
            <tr>
              <th>{kind === 'proc' ? '进程' : '远程地址 / 归属'}</th>
              <th className="num">接收</th>
              <th className="num">发送</th>
              <th className="num">合计</th>
            </tr>
          </thead>
          <tbody>
            {rows.slice(0, 10).map((p) => (
              <tr key={p.name} title={p.name}>
                <td>
                  {kind === 'proc' ? (
                    <span className="cell-main">{p.name}</span>
                  ) : (
                    <>
                      <span className="cell-main mono">{p.name}</span>
                      <span className="cell-sub" title={`${p.geo?.label ?? ''}${p.host ? ' · ' + p.host : ''}`}>
                        {p.geo?.label ?? '—'}
                        {p.host ? ` · ${p.host}` : ''}
                      </span>
                    </>
                  )}
                </td>
                <td className="num rx">{fmtBytes(p.rx, binary)}</td>
                <td className="num tx">{fmtBytes(p.tx, binary)}</td>
                <td className="num">{fmtBytes(p.rx + p.tx, binary)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

function IfaceCard({ it, settings, etwActive }: { it: IfaceView; settings: Settings; etwActive: boolean }) {
  const binary = settings.unit_binary;
  const w = it.wifi;
  return (
    <div className="card iface-card">
      <div className="iface-head">
        <span className={`iface-icon kind-${it.kind}`}>
          <KindIcon kind={it.kind} size={18} />
        </span>
        <div className="iface-title">
          <div className="iface-name">{it.name}</div>
          <div className="iface-desc" title={it.description}>
            {it.description}
          </div>
        </div>
        <span className="pill pill-ok">{kindLabel(it.kind)} · 已连接</span>
      </div>

      {w && w.ssid ? (
        <div className="wifi-block">
          <div className="wifi-ssid-row">
            <span className="wifi-ssid">
              <WifiGlyph size={16} /> {w.ssid}
            </span>
            <span className="wifi-signal">
              <SignalBars value={w.signal} />
              <span className="mono">{w.signal}%</span>
              <span className="muted mono">{w.rssi} dBm</span>
            </span>
          </div>
          <dl className="kv kv-2">
            <div>
              <dt>频段 / 信道</dt>
              <dd>
                {w.band || '—'}
                {w.channel ? ` · 信道 ${w.channel}` : ''}
                {w.freq_mhz ? `（${w.freq_mhz} MHz）` : ''}
              </dd>
            </div>
            <div>
              <dt>协议</dt>
              <dd>{w.phy}</dd>
            </div>
            <div>
              <dt>链路速率</dt>
              <dd>
                {Math.round(w.rx_mbps)} / {Math.round(w.tx_mbps)} Mbps
              </dd>
            </div>
            <div>
              <dt>BSSID</dt>
              <dd className="mono">{w.bssid || '—'}</dd>
            </div>
          </dl>
        </div>
      ) : (
        <dl className="kv kv-2">
          <div>
            <dt>链路速率</dt>
            <dd>{fmtBps(it.rx_link_bps)}</dd>
          </div>
          <div>
            <dt>MAC</dt>
            <dd className="mono">{it.mac || '—'}</dd>
          </div>
        </dl>
      )}

      <dl className="kv kv-2">
        <div className="kv-wide">
          <dt>IP 地址</dt>
          <dd className="mono ips">
            {it.ips.length ? (
              it.ips.map((ip) => (
                <span key={ip} className="ip-chip">
                  {ip}
                </span>
              ))
            ) : (
              '—'
            )}
          </dd>
        </div>
        {w && w.ssid && (
          <div>
            <dt>MAC</dt>
            <dd className="mono">{it.mac || '—'}</dd>
          </div>
        )}
      </dl>

      <div className="iface-rates">
        {etwActive ? (
          <div className="iface-rates-split">
            <div className="irs-col">
              <div className="split-cap">局域网</div>
              <div className="irs-vals">
                <span className="rx">↓ {fmtRate(it.lan_rx_rate, binary)}</span>
                <span className="tx">↑ {fmtRate(it.lan_tx_rate, binary)}</span>
              </div>
            </div>
            <div className="irs-col">
              <div className="split-cap">外网</div>
              <div className="irs-vals">
                <span className="rx">↓ {fmtRate(it.wan_rx_rate, binary)}</span>
                <span className="tx">↑ {fmtRate(it.wan_tx_rate, binary)}</span>
              </div>
            </div>
          </div>
        ) : (
          <div className="iface-rates-now">
            <span className="muted">实时 · 合计</span>
            <span className="rx">↓ {fmtRate(it.rx_rate, binary)}</span>
            <span className="tx">↑ {fmtRate(it.tx_rate, binary)}</span>
          </div>
        )}
        <div className="muted small">
          开机以来 ↓ {fmtBytes(it.rx_bytes, binary)} · ↑ {fmtBytes(it.tx_bytes, binary)}
        </div>
      </div>
    </div>
  );
}