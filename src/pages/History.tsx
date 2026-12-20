import { useCallback, useEffect, useMemo, useState } from 'react';
import { cmd, type HistoryData, type KeyStat, type PeriodData, type Settings } from '../api';
import { fmtBytes, fmtClockHour, fmtPct, fmtShortDate } from '../format';
import { useUiHidden } from '../uiVisibility';

interface Props {
  settings: Settings;
}

type Tab = 'iface' | 'ssid' | 'proc' | 'remote';

type Drill =
  | { kind: 'day'; date: string; start: number; end: number }
  | { kind: 'hour'; hour: number; day?: { date: string; start: number; end: number } };

interface ProcTarget {
  name: string;
  start: number;
  end: number;
}

interface ChartItem {
  label: string;
  rx: number;
  tx: number;
  tip: string;
}

const TABS: { id: Tab; label: string }[] = [
  { id: 'iface', label: '按网卡' },
  { id: 'ssid', label: '按 Wi-Fi' },
  { id: 'proc', label: '按进程' },
  { id: 'remote', label: '按远程 IP' },
];

const DAY_OPTS = [7, 30, 90];

function dayBounds(date: string): { start: number; end: number } {
  const [y, m, d] = date.split('-').map(Number);
  const start = Math.floor(new Date(y, (m || 1) - 1, d || 1, 0, 0, 0).getTime() / 1000);
  return { start, end: start + 23 * 3600 };
}

function fmtHourRange(hour: number): string {
  const p = (n: number) => String(n).padStart(2, '0');
  const d = new Date(hour * 1000);
  const e = new Date((hour + 3600) * 1000);
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:00 – ${p(e.getHours())}:00`;
}

function StackBars({
  items,
  binary,
  height = 180,
  onPick,
  activeIndex,
}: {
  items: ChartItem[];
  binary: boolean;
  height?: number;
  onPick?: (idx: number) => void;
  activeIndex?: number;
}) {
  const max = Math.max(1, ...items.map((i) => i.rx + i.tx));
  const lastIdx = items.length - 1;
  const labelEvery = Math.max(1, Math.ceil(items.length / 12));
  const showLabel = (idx: number) =>
    idx === lastIdx || (idx % labelEvery === 0 && lastIdx - idx >= labelEvery);
  return (
    <div className="stackchart">
      <div className="stackchart-y" style={{ height }}>
        <span>{fmtBytes(max, binary)}</span>
        <span>{fmtBytes(max / 2, binary)}</span>
        <span>0</span>
      </div>
      <div className="stackchart-main">
        <div className="stackbars" style={{ height }}>
          {items.map((it, idx) => {
            const total = it.rx + it.tx;
            const pct = (total / max) * 100;
            const rxPct = total > 0 ? (it.rx / total) * 100 : 0;
            return (
              <div
                key={idx}
                className={`stackcol ${onPick ? 'clickable' : ''} ${activeIndex === idx ? 'sel' : ''}`}
                title={it.tip}
                onClick={onPick ? () => onPick(idx) : undefined}
              >
                <div className="stackbar" style={{ height: `${total > 0 ? Math.max(2, pct) : 0}%` }}>
                  {total > 0 && (
                    <>
                      <div className="seg-tx" style={{ height: `${100 - rxPct}%` }} />
                      <div className="seg-rx" style={{ height: `${rxPct}%` }} />
                    </>
                  )}
                </div>
              </div>
            );
          })}
        </div>
        <div className="stacklabels">
          {items.map((it, idx) => (
            <span key={idx}>{showLabel(idx) ? it.label : ''}</span>
          ))}
        </div>
      </div>
    </div>
  );
}

function BreakdownTable({
  rows,
  binary,
  nameHeader,
  empty,
  onRowClick,
  selectedName,
}: {
  rows: KeyStat[];
  binary: boolean;
  nameHeader: string;
  empty: string;
  onRowClick?: (name: string) => void;
  selectedName?: string | null;
}) {
  const sumRows = rows.slice(0, 100).reduce((s, r) => s + r.rx + r.tx, 0);
  return (
    <>
      <table className="table split-table">
        <thead>
          <tr>
            <th rowSpan={2}>{nameHeader}</th>
            <th colSpan={2} className="num group-th">
              局域网
            </th>
            <th colSpan={2} className="num group-th">
              外网
            </th>
            <th rowSpan={2} className="num">
              合计
            </th>
            <th rowSpan={2} className="share-col">
              占比
            </th>
          </tr>
          <tr>
            <th className="num sub-th">接收</th>
            <th className="num sub-th">发送</th>
            <th className="num sub-th">接收</th>
            <th className="num sub-th">发送</th>
          </tr>
        </thead>
        <tbody>
          {rows.length === 0 && (
            <tr>
              <td colSpan={7} className="empty-inline">
                {empty}
              </td>
            </tr>
          )}
          {rows.slice(0, 100).map((r) => {
            const t = r.rx + r.tx;
            const lrx = Math.min(r.rx, r.lan_rx);
            const ltx = Math.min(r.tx, r.lan_tx);
            const wrx = Math.max(0, r.rx - lrx);
            const wtx = Math.max(0, r.tx - ltx);
            return (
              <tr
                key={r.name}
                className={`${onRowClick ? 'row-click' : ''} ${selectedName === r.name ? 'row-open' : ''}`}
                onClick={onRowClick ? () => onRowClick(r.name) : undefined}
                title={onRowClick ? '点击查看该进程访问不同远程 IP 的流量排行' : undefined}
              >
                <td className="mono">
                  {r.name}
                  {onRowClick && selectedName === r.name && <span className="proc-open-tag"> · 已展开</span>}
                </td>
                <td className="num rx">{lrx > 0 ? fmtBytes(lrx, binary) : '—'}</td>
                <td className="num tx">{ltx > 0 ? fmtBytes(ltx, binary) : '—'}</td>
                <td className="num rx">{wrx > 0 ? fmtBytes(wrx, binary) : '—'}</td>
                <td className="num tx">{wtx > 0 ? fmtBytes(wtx, binary) : '—'}</td>
                <td className="num">{fmtBytes(t, binary)}</td>
                <td className="share-col">
                  <div className="share">
                    <div className="share-bar">
                      <i style={{ width: `${sumRows > 0 ? Math.max(1, (t / sumRows) * 100) : 0}%` }} />
                    </div>
                    <span className="mono small">{fmtPct(t, sumRows)}</span>
                  </div>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {rows.length > 100 && (
        <div className="muted small pad">仅显示前 100 项（共 {rows.length} 项），完整数据可导出 CSV 查看</div>
      )}
    </>
  );
}

function ProcRemoteTable({
  processName,
  startHour,
  endHour,
  binary,
  onClose,
}: {
  processName: string;
  startHour: number;
  endHour: number;
  binary: boolean;
  onClose?: () => void;
}) {
  const [rows, setRows] = useState<KeyStat[]>([]);
  const [loading, setLoading] = useState(true);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setErr(null);
    cmd
      .getProcRemotes(processName, startHour, endHour)
      .then((r) => {
        if (alive) {
          setRows(r);
          setLoading(false);
        }
      })
      .catch((e) => {
        console.error(e);
        if (alive) {
          setRows([]);
          setErr(String(e));
          setLoading(false);
        }
      });
    return () => {
      alive = false;
    };
  }, [processName, startHour, endHour]);

  return (
    <div className="proc-remote-panel">
      <div className="proc-remote-head">
        <div>
          <span className="cell-strong">{processName}</span>
          <span className="muted small"> · 访问不同远程 IP / 域名的流量排行</span>
        </div>
        {onClose && (
          <button className="btn" onClick={onClose}>
            收起
          </button>
        )}
      </div>
      {loading ? (
        <div className="empty-inline">正在加载该进程的远程 IP 明细…</div>
      ) : err ? (
        <div className="empty-inline">{err}</div>
      ) : (
        <BreakdownTable
          rows={rows}
          binary={binary}
          nameHeader="远程 IP / 域名"
          empty="该时段暂无该进程按远程目标统计的流量（此明细从当前版本开始采集，旧历史无法反推；mihomo-* 的逐目标明细需在设置页「插件」中安装可选的 Mihomo / Clash 目标归因）"
        />
      )}
    </div>
  );
}

function NetTrafficCard({
  net,
  label,
  days,
  total,
  rx,
  tx,
  share,
  binary,
}: {
  net: 'lan' | 'wan';
  label: string;
  days: number;
  total: number;
  rx: number;
  tx: number;
  share: string;
  binary: boolean;
}) {
  return (
    <div className={`card net-stat-card net-card-${net}`}>
      <div className="net-card-head">
        <span className={`net-dot net-${net}`} />
        <h2>{label}</h2>
        <span className="muted small">最近 {days} 天流量</span>
      </div>
      <div className="net-stat-items single">
        <div className="net-stat-item">
          <div className="stat-label">最近 {days} 天</div>
          <div className="stat-value sm">{fmtBytes(total, binary)}</div>
          <div className="stat-sub">
            <span className="rx">↓ {fmtBytes(rx, binary)}</span>
            <span className="tx">↑ {fmtBytes(tx, binary)}</span>
            <span>占 {share}</span>
          </div>
        </div>
      </div>
    </div>
  );
}

export default function History({ settings }: Props) {
  const binary = settings.unit_binary;
  const uiHidden = useUiHidden();
  const [days, setDays] = useState(7);
  const [data, setData] = useState<HistoryData | null>(null);
  const [tab, setTab] = useState<Tab>('iface');
  const [rows, setRows] = useState<KeyStat[]>([]);
  const [loading, setLoading] = useState(true);
  const [exporting, setExporting] = useState<string | null>(null);
  const [exportMsg, setExportMsg] = useState<string | null>(null);

  // 时段下钻
  const [drill, setDrill] = useState<Drill | null>(null);
  const [period, setPeriod] = useState<PeriodData | null>(null);
  const [pLoading, setPLoading] = useState(false);
  const [pTab, setPTab] = useState<Tab>('proc');
  const [drillProc, setDrillProc] = useState<ProcTarget | null>(null);
  const [mainProc, setMainProc] = useState<ProcTarget | null>(null);

  const loadHistory = useCallback(async (d: number) => {
    try {
      setData(await cmd.getHistory(d));
    } catch (e) {
      console.error(e);
    } finally {
      setLoading(false);
    }
  }, []);

  const loadBreakdown = useCallback(async (t: Tab, d: number) => {
    try {
      setRows(await cmd.getBreakdown(t, d));
    } catch (e) {
      console.error(e);
      setRows([]);
    }
  }, []);

  useEffect(() => {
    if (!uiHidden) loadHistory(days);
  }, [days, loadHistory, uiHidden]);

  useEffect(() => {
    if (!uiHidden) loadBreakdown(tab, days);
  }, [tab, days, loadBreakdown, uiHidden]);

  useEffect(() => {
    if (uiHidden) return;
    const id = window.setInterval(() => {
      loadHistory(days);
      loadBreakdown(tab, days);
    }, 30_000);
    return () => window.clearInterval(id);
  }, [days, tab, loadHistory, loadBreakdown, uiHidden]);

  // 加载下钻时段的流量明细
  useEffect(() => {
    if (!drill) {
      setPeriod(null);
      return;
    }
    let alive = true;
    const [s, e] = drill.kind === 'day' ? [drill.start, drill.end] : [drill.hour, drill.hour];
    setPLoading(true);
    cmd
      .getPeriod(s, e)
      .then((p) => {
        if (alive) {
          setPeriod(p);
          setPLoading(false);
        }
      })
      .catch((err) => {
        console.error(err);
        if (alive) {
          setPeriod(null);
          setPLoading(false);
        }
      });
    return () => {
      alive = false;
    };
  }, [drill]);

  useEffect(() => {
    setDrillProc(null);
  }, [drill, pTab]);

  useEffect(() => {
    setMainProc(null);
  }, [tab, days]);

  const daysData = data?.days ?? [];

  const dailyLanItems = useMemo<ChartItem[]>(
    () =>
      daysData.map((d) => {
        const lrx = Math.min(d.rx, d.lan_rx);
        const ltx = Math.min(d.tx, d.lan_tx);
        return {
          label: fmtShortDate(d.date),
          rx: lrx,
          tx: ltx,
          tip: `${d.date} · 局域网\n接收 ${fmtBytes(lrx, binary)}\n发送 ${fmtBytes(ltx, binary)}\n点击查看当日流量明细`,
        };
      }),
    [daysData, binary],
  );

  const dailyWanItems = useMemo<ChartItem[]>(
    () =>
      daysData.map((d) => {
        const lrx = Math.min(d.rx, d.lan_rx);
        const ltx = Math.min(d.tx, d.lan_tx);
        const wrx = Math.max(0, d.rx - lrx);
        const wtx = Math.max(0, d.tx - ltx);
        return {
          label: fmtShortDate(d.date),
          rx: wrx,
          tx: wtx,
          tip: `${d.date} · 外网\n接收 ${fmtBytes(wrx, binary)}\n发送 ${fmtBytes(wtx, binary)}\n点击查看当日流量明细`,
        };
      }),
    [daysData, binary],
  );

  const hourly = data?.hourly ?? [];
  const hourLanItems = useMemo<ChartItem[]>(
    () =>
      hourly.map((h) => {
        const lrx = Math.min(h.rx, h.lan_rx);
        const ltx = Math.min(h.tx, h.lan_tx);
        return {
          label: fmtClockHour(h.hour),
          rx: lrx,
          tx: ltx,
          tip: `${fmtHourRange(h.hour)} · 局域网\n接收 ${fmtBytes(lrx, binary)}\n发送 ${fmtBytes(ltx, binary)}\n点击查看该小时流量明细`,
        };
      }),
    [hourly, binary],
  );

  const hourWanItems = useMemo<ChartItem[]>(
    () =>
      hourly.map((h) => {
        const lrx = Math.min(h.rx, h.lan_rx);
        const ltx = Math.min(h.tx, h.lan_tx);
        const wrx = Math.max(0, h.rx - lrx);
        const wtx = Math.max(0, h.tx - ltx);
        return {
          label: fmtClockHour(h.hour),
          rx: wrx,
          tx: wtx,
          tip: `${fmtHourRange(h.hour)} · 外网\n接收 ${fmtBytes(wrx, binary)}\n发送 ${fmtBytes(wtx, binary)}\n点击查看该小时流量明细`,
        };
      }),
    [hourly, binary],
  );

  const detailHours = useMemo(() => {
    if (!drill || drill.kind !== 'day' || !period) return null;
    const map = new Map(period.hourly.map((h) => [h.hour, h]));
    const hours: number[] = [];
    const lan: ChartItem[] = [];
    const wan: ChartItem[] = [];
    for (let i = 0; i < 24; i++) {
      const h = drill.start + i * 3600;
      hours.push(h);
      const x = map.get(h);
      const rx = x?.rx ?? 0;
      const tx = x?.tx ?? 0;
      const lrx = Math.min(rx, x?.lan_rx ?? 0);
      const ltx = Math.min(tx, x?.lan_tx ?? 0);
      const wrx = Math.max(0, rx - lrx);
      const wtx = Math.max(0, tx - ltx);
      const label = fmtClockHour(h);
      lan.push({
        label,
        rx: lrx,
        tx: ltx,
        tip: `${fmtHourRange(h)} · 局域网\n接收 ${fmtBytes(lrx, binary)}\n发送 ${fmtBytes(ltx, binary)}\n点击查看该小时明细`,
      });
      wan.push({
        label,
        rx: wrx,
        tx: wtx,
        tip: `${fmtHourRange(h)} · 外网\n接收 ${fmtBytes(wrx, binary)}\n发送 ${fmtBytes(wtx, binary)}\n点击查看该小时明细`,
      });
    }
    return { hours, lan, wan };
  }, [drill, period, binary]);

  const onExport = async (kind: string) => {
    setExporting(kind);
    try {
      const path = await cmd.exportCsv(kind, days);
      setExportMsg(path ? `已导出：${path}` : '已取消导出');
    } catch (e) {
      setExportMsg(String(e));
    }
    setExporting(null);
    window.setTimeout(() => setExportMsg(null), 8000);
  };

  const pickDay = (idx: number) => {
    const d = daysData[idx];
    if (!d) return;
    setDrill({ kind: 'day', date: d.date, ...dayBounds(d.date) });
    setPTab('proc');
  };

  const pickHour = (idx: number) => {
    const h = hourly[idx];
    if (!h) return;
    setDrill({ kind: 'hour', hour: h.hour });
    setPTab('proc');
  };

  const openDrillProc = (name: string) => {
    if (!drill) return;
    const [s, e] = drill.kind === 'day' ? [drill.start, drill.end] : [drill.hour, drill.hour];
    setDrillProc((prev) => (prev?.name === name ? null : { name, start: s, end: e }));
  };

  const openMainProc = (name: string) => {
    const nowSec = Math.floor(Date.now() / 1000);
    const curHour = nowSec - (nowSec % 3600);
    setMainProc((prev) =>
      prev?.name === name
        ? null
        : { name, start: curHour - days * 86400, end: curHour },
    );
  };

  const tabLabel = TABS.find((t) => t.id === tab)?.label ?? tab;
  const total = data?.total ?? { rx: 0, tx: 0 };
  const totalAll = total.rx + total.tx;
  const totalLanRx = daysData.reduce((s, d) => s + Math.min(d.rx, d.lan_rx), 0);
  const totalLanTx = daysData.reduce((s, d) => s + Math.min(d.tx, d.lan_tx), 0);
  const totalLan = totalLanRx + totalLanTx;
  const totalWanRx = Math.max(0, total.rx - totalLanRx);
  const totalWanTx = Math.max(0, total.tx - totalLanTx);
  const totalWan = totalWanRx + totalWanTx;

  const dayActiveIdx =
    drill?.kind === 'day' ? daysData.findIndex((d) => d.date === drill.date) : -1;
  const hourActiveIdx =
    drill?.kind === 'hour' ? hourly.findIndex((h) => h.hour === drill.hour) : -1;

  return (
    <div className="page page-scroll">
      <div className="toolbar">
        <div className="seg">
          {DAY_OPTS.map((d) => (
            <button key={d} className={days === d ? 'on' : ''} onClick={() => setDays(d)}>
              {d} 天
            </button>
          ))}
        </div>
        <button
          className="btn"
          onClick={() => {
            loadHistory(days);
            loadBreakdown(tab, days);
          }}
        >
          刷新
        </button>
        <button className="btn" disabled={exporting !== null} onClick={() => onExport('daily')}>
          {exporting === 'daily' ? '导出中…' : '导出每日 CSV'}
        </button>
        <button className="btn" disabled={exporting !== null} onClick={() => onExport(tab)}>
          {exporting === tab ? '导出中…' : `导出「${tabLabel}」CSV`}
        </button>
        {exportMsg && <span className="toolbar-msg">{exportMsg}</span>}
      </div>

      <section className="net-stat-grid">
        <NetTrafficCard
          net="lan"
          label="局域网"
          days={days}
          total={totalLan}
          rx={totalLanRx}
          tx={totalLanTx}
          share={fmtPct(totalLan, totalAll)}
          binary={binary}
        />
        <NetTrafficCard
          net="wan"
          label="外网"
          days={days}
          total={totalWan}
          rx={totalWanRx}
          tx={totalWanTx}
          share={fmtPct(totalWan, totalAll)}
          binary={binary}
        />
      </section>

      <section className="card chart-card">
        <div className="card-head">
          <h2>每日流量 · 最近 {days} 天</h2>
          <div className="legend">
            <span className="lg rx">接收</span>
            <span className="lg tx">发送</span>
          </div>
        </div>
        {loading && !data ? (
          <div className="empty-inline">正在加载…</div>
        ) : (
          <div className="chart-split">
            <div className="chart-col">
              <div className="chart-col-head">
                <span className="cell-strong">局域网</span>
              </div>
              <StackBars items={dailyLanItems} binary={binary} onPick={pickDay} activeIndex={dayActiveIdx >= 0 ? dayActiveIdx : undefined} />
            </div>
            <div className="chart-col">
              <div className="chart-col-head">
                <span className="cell-strong">外网</span>
              </div>
              <StackBars items={dailyWanItems} binary={binary} onPick={pickDay} activeIndex={dayActiveIdx >= 0 ? dayActiveIdx : undefined} />
            </div>
          </div>
        )}
        <div className="muted small">点击任意柱子，查看该日（以及该日内各小时、各进程）的具体流量</div>
      </section>

      <section className="card chart-card">
        <div className="card-head">
          <h2>近 24 小时</h2>
          <div className="legend">
            <span className="lg rx">接收</span>
            <span className="lg tx">发送</span>
          </div>
        </div>
        {loading && !data ? (
          <div className="empty-inline">正在加载…</div>
        ) : (
          <div className="chart-split">
            <div className="chart-col">
              <div className="chart-col-head">
                <span className="cell-strong">局域网</span>
              </div>
              <StackBars
                items={hourLanItems}
                binary={binary}
                height={130}
                onPick={pickHour}
                activeIndex={hourActiveIdx >= 0 ? hourActiveIdx : undefined}
              />
            </div>
            <div className="chart-col">
              <div className="chart-col-head">
                <span className="cell-strong">外网</span>
              </div>
              <StackBars
                items={hourWanItems}
                binary={binary}
                height={130}
                onPick={pickHour}
                activeIndex={hourActiveIdx >= 0 ? hourActiveIdx : undefined}
              />
            </div>
          </div>
        )}
        <div className="muted small">点击任意柱子，查看该小时的流量与各进程明细</div>
      </section>

      {drill && (
        <section className="card detail-card">
          <div className="card-head detail-head">
            <div>
              <h2>
                {drill.kind === 'day' ? `${drill.date} · 全天流量` : `${fmtHourRange(drill.hour)} · 时段流量`}
              </h2>
              <span className="muted small">
                {drill.kind === 'day'
                  ? '按本地时间 00:00 – 24:00；点击下方柱状图可继续查看某一小时的各进程流量'
                  : '该小时内的流量明细，默认显示各进程的具体流量'}
              </span>
            </div>
            <div className="detail-actions">
              {drill.kind === 'hour' && drill.day && (
                <button
                  className="btn"
                  onClick={() =>
                    setDrill({
                      kind: 'day',
                      date: drill.day!.date,
                      start: drill.day!.start,
                      end: drill.day!.end,
                    })
                  }
                >
                  ← 返回 {drill.day.date}
                </button>
              )}
              <button className="btn" onClick={() => setDrill(null)}>
                关闭
              </button>
            </div>
          </div>

          {pLoading && !period ? (
            <div className="empty-inline">正在加载该时段数据…</div>
          ) : period ? (
            <>
              <div className="stat-grid detail-stats">
                <div className="card stat">
                  <div className="stat-label">时段合计</div>
                  <div className="stat-value">{fmtBytes(period.rx + period.tx, binary)}</div>
                  <div className="stat-sub">
                    <span className="rx">↓ {fmtBytes(period.rx, binary)}</span>
                    <span className="tx">↑ {fmtBytes(period.tx, binary)}</span>
                  </div>
                </div>
                <div className="card stat">
                  <div className="stat-label">局域网</div>
                  <div className="stat-value">
                    {fmtBytes(Math.min(period.rx, period.lan_rx) + Math.min(period.tx, period.lan_tx), binary)}
                  </div>
                  <div className="stat-sub">
                    <span className="rx">↓ {fmtBytes(Math.min(period.rx, period.lan_rx), binary)}</span>
                    <span className="tx">↑ {fmtBytes(Math.min(period.tx, period.lan_tx), binary)}</span>
                  </div>
                </div>
                <div className="card stat">
                  <div className="stat-label">外网</div>
                  <div className="stat-value">
                    {fmtBytes(
                      Math.max(0, period.rx - Math.min(period.rx, period.lan_rx)) +
                        Math.max(0, period.tx - Math.min(period.tx, period.lan_tx)),
                      binary,
                    )}
                  </div>
                  <div className="stat-sub">
                    <span className="rx">
                      ↓ {fmtBytes(Math.max(0, period.rx - Math.min(period.rx, period.lan_rx)), binary)}
                    </span>
                    <span className="tx">
                      ↑ {fmtBytes(Math.max(0, period.tx - Math.min(period.tx, period.lan_tx)), binary)}
                    </span>
                  </div>
                </div>
                <div className="card stat">
                  <div className="stat-label">涉及进程数</div>
                  <div className="stat-value">{period.proc.length}</div>
                  <div className="stat-sub">按进程明细见下方表格</div>
                </div>
              </div>

              {drill.kind === 'day' && detailHours && (
                <div className="detail-hours">
                  <div className="detail-sub-head">
                    <h3>当日 24 小时分布</h3>
                    <span className="muted small">点击柱子进入该小时，查看具体进程流量</span>
                  </div>
                  <div className="chart-split">
                    <div className="chart-col">
                      <div className="chart-col-head">
                        <span className="cell-strong">局域网</span>
                      </div>
                      <StackBars
                        items={detailHours.lan}
                        binary={binary}
                        height={120}
                        onPick={(i) =>
                          setDrill({
                            kind: 'hour',
                            hour: detailHours.hours[i],
                            day: { date: drill.date, start: drill.start, end: drill.end },
                          })
                        }
                      />
                    </div>
                    <div className="chart-col">
                      <div className="chart-col-head">
                        <span className="cell-strong">外网</span>
                      </div>
                      <StackBars
                        items={detailHours.wan}
                        binary={binary}
                        height={120}
                        onPick={(i) =>
                          setDrill({
                            kind: 'hour',
                            hour: detailHours.hours[i],
                            day: { date: drill.date, start: drill.start, end: drill.end },
                          })
                        }
                      />
                    </div>
                  </div>
                </div>
              )}

              <div className="detail-breakdown">
                <div className="tabs-inline">
                  {TABS.map((t) => (
                    <button key={t.id} className={pTab === t.id ? 'on' : ''} onClick={() => setPTab(t.id)}>
                      {t.label}
                    </button>
                  ))}
                </div>
                {pTab === 'proc' && (
                  <div className="muted small proc-hint">点击任意进程行，查看该进程在该时段访问不同远程 IP 的流量排行</div>
                )}
                <BreakdownTable
                  rows={period[pTab]}
                  binary={binary}
                  nameHeader={
                    pTab === 'remote'
                      ? '远程 IP'
                      : pTab === 'ssid'
                        ? 'Wi-Fi 名称（SSID）'
                        : pTab === 'iface'
                          ? '网卡'
                          : '进程'
                  }
                  empty={
                    pTab === 'ssid'
                      ? '该时段没有按 Wi-Fi 统计的数据'
                      : pTab === 'proc'
                        ? '该时段没有进程级流量数据（需要 ETW 管理员权限采集）'
                        : '该时段暂无数据'
                  }
                  onRowClick={pTab === 'proc' ? openDrillProc : undefined}
                  selectedName={pTab === 'proc' ? drillProc?.name : null}
                />
                {pTab === 'proc' && drillProc && (
                  <ProcRemoteTable
                    processName={drillProc.name}
                    startHour={drillProc.start}
                    endHour={drillProc.end}
                    binary={binary}
                    onClose={() => setDrillProc(null)}
                  />
                )}
              </div>
            </>
          ) : (
            <div className="empty-inline">该时段暂无数据</div>
          )}
        </section>
      )}

      <section className="card table-card">
        <div className="card-head">
          <h2>明细排行</h2>
          <span className="muted small">最近 {days} 天 · 按总量排序</span>
        </div>
        <div className="tabs-inline">
          {TABS.map((t) => (
            <button key={t.id} className={tab === t.id ? 'on' : ''} onClick={() => setTab(t.id)}>
              {t.label}
            </button>
          ))}
        </div>
        {tab === 'proc' && <div className="muted small proc-hint">点击任意进程行，查看该进程在该时段访问不同远程 IP 的流量排行</div>}
        <BreakdownTable
          rows={rows}
          binary={binary}
          nameHeader={
            tab === 'remote' ? '远程 IP' : tab === 'ssid' ? 'Wi-Fi 名称（SSID）' : tab === 'iface' ? '网卡' : '进程'
          }
          empty={
            tab === 'ssid'
              ? '该时间范围内没有按 Wi-Fi 统计的数据（仅在连接 Wi-Fi 时累计）'
              : loading
                ? '正在加载…'
                : '该时间范围内暂无数据'
          }
          onRowClick={tab === 'proc' ? openMainProc : undefined}
          selectedName={tab === 'proc' ? mainProc?.name : null}
        />
        {tab === 'proc' && mainProc && (
          <ProcRemoteTable
            processName={mainProc.name}
            startHour={mainProc.start}
            endHour={mainProc.end}
            binary={binary}
            onClose={() => setMainProc(null)}
          />
        )}
      </section>

      <div className="footnote muted small">
        历史数据每 5 秒写入一次 SQLite（traffic.db），按小时聚合、按本地时间展示日期；127.0.0.1 等回环流量不计入；局域网 / 外网按远端地址划分；升级前已落盘的历史数据已按当时的远端 IP 记录回填局域网 / 外网占比（缺少逐条远端信息的进程 / 网卡 / Wi-Fi 明细按所属时段或范围的同一占比折算）。由于系统代理会把远端流量归到代理进程名下，按进程统计里会看到代理程序的流量较大，这是正常现象。设置页「局域网规则」可按 IP:端口、IP 或端口自定义哪些远端端点计入局域网；在「按进程」列表点击某个进程行，可展开该进程在该时段访问不同远程 IP / 域名的流量排行（从当前版本开始采集，旧历史无法反推）。mihomo 进程已内置按来源拆分为 mihomo-本机、mihomo-局域网IP（旧历史里未拆分的 mihomo 记录已归入 mihomo-本机）；在设置页「插件」中安装可选的 Mihomo / Clash 目标归因后，点击对应 mihomo-* 行可进一步查看该来源访问的具体远程 IP / 域名。
      </div>
    </div>
  );
}