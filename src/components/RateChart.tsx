import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from 'react';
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

interface Pt {
  x: number;
  y: number;
}

interface CurveSeg {
  x0: number;
  dx: number;
  y0: number;
  y1: number;
  c1y: number;
  c2y: number;
}

interface Curve {
  line: string;
  area: string;
  segs: CurveSeg[];
}

/// 单调三次 Hermite 样条：曲线平滑且不会在尖峰处过冲出界
function buildCurve(points: Pt[], base: number): Curve {
  const n = points.length;
  if (n === 0) return { line: '', area: '', segs: [] };
  if (n === 1) {
    const p = points[0];
    return {
      line: `M${p.x.toFixed(2)},${p.y.toFixed(2)}`,
      area: `M${p.x.toFixed(2)},${p.y.toFixed(2)} L${p.x.toFixed(2)},${base.toFixed(2)} Z`,
      segs: [],
    };
  }

  const dx: number[] = [];
  const slope: number[] = [];
  for (let i = 0; i < n - 1; i++) {
    const d = points[i + 1].x - points[i].x;
    dx.push(d);
    slope.push(d === 0 ? 0 : (points[i + 1].y - points[i].y) / d);
  }

  const m: number[] = new Array(n).fill(0);
  m[0] = slope[0];
  m[n - 1] = slope[n - 2];
  for (let i = 1; i < n - 1; i++) {
    const s0 = slope[i - 1];
    const s1 = slope[i];
    if (s0 * s1 <= 0) {
      m[i] = 0;
    } else {
      const w1 = 2 * dx[i] + dx[i - 1];
      const w2 = dx[i] + 2 * dx[i - 1];
      m[i] = (w1 + w2) / (w1 / s0 + w2 / s1);
    }
  }

  let d = `M${points[0].x.toFixed(2)},${points[0].y.toFixed(2)}`;
  const segs: CurveSeg[] = [];
  for (let i = 0; i < n - 1; i++) {
    const p0 = points[i];
    const p1 = points[i + 1];
    const step = p1.x - p0.x;
    const c1x = p0.x + step / 3;
    const c2x = p1.x - step / 3;
    const c1y = p0.y + (m[i] * step) / 3;
    const c2y = p1.y - (m[i + 1] * step) / 3;
    d += ` C${c1x.toFixed(2)},${c1y.toFixed(2)} ${c2x.toFixed(2)},${c2y.toFixed(2)} ${p1.x.toFixed(2)},${p1.y.toFixed(2)}`;
    segs.push({ x0: p0.x, dx: step, y0: p0.y, y1: p1.y, c1y, c2y });
  }

  const last = points[n - 1];
  const first = points[0];
  const area = `${d} L${last.x.toFixed(2)},${base.toFixed(2)} L${first.x.toFixed(2)},${base.toFixed(2)} Z`;
  return { line: d, area, segs };
}

function yOnCurve(segs: CurveSeg[], x: number): number | null {
  if (segs.length === 0) return null;
  const first = segs[0];
  const last = segs[segs.length - 1];
  if (x < first.x0 || x > last.x0 + last.dx) return null;
  let lo = 0;
  let hi = segs.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    const s = segs[mid];
    if (x > s.x0 + s.dx) lo = mid + 1;
    else hi = mid;
  }
  const s = segs[lo];
  if (s.dx <= 0) return s.y0;
  const t = Math.min(1, Math.max(0, (x - s.x0) / s.dx));
  const u = 1 - t;
  return u * u * u * s.y0 + 3 * u * u * t * s.c1y + 3 * u * t * t * s.c2y + t * t * t * s.y1;
}

interface Props {
  data: RatePoint[];
  binary: boolean;
  capacity?: number;
  height?: number;
  intervalMs?: number;
  tick?: number;
}

export default function RateChart({ data, binary, capacity = 60, height = 150, intervalMs = 1000, tick = 0 }: Props) {
  const W = 600;
  const H = 140;
  const TOP = 10;

  const clipId = `rc-clip-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`;
  const plotRef = useRef<HTMLDivElement>(null);
  const startRef = useRef<number>(performance.now());
  const [phase, setPhase] = useState(0);
  const [hoverX, setHoverX] = useState<number | null>(null);

  // 每个新采样到来时，从头开始匀速推进一个采样间隔
  useLayoutEffect(() => {
    startRef.current = performance.now();
    setPhase(0);
  }, [tick, intervalMs]);

  useEffect(() => {
    let raf = 0;
    const loop = (now: number) => {
      const dur = Math.max(100, intervalMs);
      const next = Math.min(1, Math.max(0, (now - startRef.current) / dur));
      setPhase((prev) => (Math.abs(prev - next) > 0.0005 ? next : prev));
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(raf);
  }, [intervalMs]);

  // 画布两端各留一个采样用于平顺滑入 / 滑出
  const slots = capacity + 2;
  const padded: RatePoint[] = [];
  const real = data.slice(-slots);
  for (let i = 0; i < slots - real.length; i++) padded.push({ rx: 0, tx: 0 });
  padded.push(...real);

  const maxVal = Math.max(1024, ...padded.map((p) => Math.max(p.rx, p.tx)));
  const niceMax = niceCeil(maxVal);
  const spacing = W / capacity;
  const xAt = (i: number) => W + spacing * (1 - phase) - spacing * (slots - 1 - i);
  const yAt = (v: number) => H - (v / niceMax) * (H - TOP);

  const rxPts: Pt[] = padded.map((p, i) => ({ x: xAt(i), y: yAt(p.rx) }));
  const txPts: Pt[] = padded.map((p, i) => ({ x: xAt(i), y: yAt(p.tx) }));
  const rxCurve = buildCurve(rxPts, H);
  const txCurve = buildCurve(txPts, H);

  const hoverRx = hoverX === null ? null : yOnCurve(rxCurve.segs, hoverX);
  const hoverTx = hoverX === null ? null : yOnCurve(txCurve.segs, hoverX);

  const onMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const rect = plotRef.current?.getBoundingClientRect();
    if (!rect || rect.width <= 0) return;
    const xv = ((e.clientX - rect.left) / rect.width) * W;
    setHoverX(Math.min(W, Math.max(0, xv)));
  };

  const gridY = (f: number) => TOP + (H - TOP) * f;

  return (
    <div className="ratechart">
      <div className="ratechart-y">
        <span>{fmtRate(niceMax, binary)}</span>
        <span>{fmtRate(niceMax / 2, binary)}</span>
        <span>0</span>
      </div>
      <div
        className="ratechart-plot"
        ref={plotRef}
        onPointerMove={onMove}
        onPointerLeave={() => setHoverX(null)}
      >
        <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" style={{ height }}>
          <defs>
            <clipPath id={clipId}>
              <rect x="0" y="0" width={W} height={H} />
            </clipPath>
          </defs>
          <g clipPath={`url(#${clipId})`}>
            {[0.25, 0.5, 0.75].map((f) => (
              <line
                key={f}
                x1="0"
                x2={W}
                y1={gridY(f)}
                y2={gridY(f)}
                className="grid"
                vectorEffect="non-scaling-stroke"
              />
            ))}
            <path d={rxCurve.area} className="area-rx" />
            <path d={txCurve.area} className="area-tx" />
            <path d={txCurve.line} className="line-tx" vectorEffect="non-scaling-stroke" />
            <path d={rxCurve.line} className="line-rx" vectorEffect="non-scaling-stroke" />
            {hoverX !== null && (
              <>
                <line
                  x1={hoverX}
                  x2={hoverX}
                  y1="0"
                  y2={H}
                  className="hover-line"
                  vectorEffect="non-scaling-stroke"
                />
                {hoverRx !== null && (
                  <circle
                    cx={hoverX}
                    cy={hoverRx}
                    r={4}
                    className="hover-dot dot-rx"
                    vectorEffect="non-scaling-stroke"
                  />
                )}
                {hoverTx !== null && (
                  <circle
                    cx={hoverX}
                    cy={hoverTx}
                    r={4}
                    className="hover-dot dot-tx"
                    vectorEffect="non-scaling-stroke"
                  />
                )}
              </>
            )}
          </g>
        </svg>
      </div>
    </div>
  );
}