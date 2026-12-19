import { fmtRate } from '../format';

export interface RatePoint {
  rx: number;
  tx: number;
}

function niceCeil(v: number): number {
  if (v <= 1024) return 1024;
  const exp = Math.floor(Math.log10(v));
  const base = Math.pow(10, exp);
  const f = v / base;
  const m = f <= 1 ? 1 : f <= 2 ? 2 : f <= 2.5 ? 2.5 : f <= 5 ? 5 : 10;
  return m * base;
}

interface Props {
  data: RatePoint[];
  binary: boolean;
  capacity?: number;
  height?: number;
}

export default function RateChart({ data, binary, capacity = 60, height = 150 }: Props) {
  const W = 600;
  const H = 140;
  const PAD = 4;
  const padded: RatePoint[] = [];
  const pad = Math.max(0, capacity - data.length);
  for (let i = 0; i < pad; i++) padded.push({ rx: 0, tx: 0 });
  padded.push(...data);
  const maxVal = Math.max(1024, ...padded.map((p) => Math.max(p.rx, p.tx)));
  const niceMax = niceCeil(maxVal);
  const x = (i: number) => (i / Math.max(1, capacity - 1)) * W;
  const y = (v: number) => H - PAD - (v / niceMax) * (H - PAD * 2);
  const line = (key: 'rx' | 'tx') =>
    padded
      .map((p, i) => `${i === 0 ? 'M' : 'L'}${x(i).toFixed(1)},${y(p[key]).toFixed(1)}`)
      .join(' ');
  const area = (key: 'rx' | 'tx') => `${line(key)} L${W},${H} L0,${H} Z`;

  return (
    <div className="ratechart">
      <div className="ratechart-y">
        <span>{fmtRate(niceMax, binary)}</span>
        <span>{fmtRate(niceMax / 2, binary)}</span>
        <span>0</span>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" style={{ height }}>
        {[0.25, 0.5, 0.75].map((f) => (
          <line key={f} x1="0" x2={W} y1={H * f} y2={H * f} className="grid" vectorEffect="non-scaling-stroke" />
        ))}
        <path d={area('rx')} className="area-rx" />
        <path d={area('tx')} className="area-tx" />
        <path d={line('tx')} className="line-tx" vectorEffect="non-scaling-stroke" />
        <path d={line('rx')} className="line-rx" vectorEffect="non-scaling-stroke" />
      </svg>
    </div>
  );
}