interface IconProps {
  size?: number;
  className?: string;
}

export function WifiGlyph({ size = 16, className }: IconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" className={className} aria-hidden="true">
      <path d="M2.5 8.7a14 14 0 0 1 19 0" />
      <path d="M5.6 12.2a9.4 9.4 0 0 1 12.8 0" />
      <path d="M8.7 15.5a4.9 4.9 0 0 1 6.6 0" />
      <circle cx="12" cy="18.7" r="1.25" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function LanGlyph({ size = 16, className }: IconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" className={className} aria-hidden="true">
      <rect x="3" y="4" width="18" height="12" rx="2" />
      <path d="M8 20h8" />
      <path d="M12 16v4" />
    </svg>
  );
}

export function BoxGlyph({ size = 16, className }: IconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" className={className} aria-hidden="true">
      <path d="M12 3 4 7v10l8 4 8-4V7z" />
      <path d="M4 7l8 4 8-4" />
      <path d="M12 11v10" />
    </svg>
  );
}

export function DotGlyph({ size = 16, className }: IconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" className={className} aria-hidden="true">
      <circle cx="12" cy="12" r="8" />
      <circle cx="12" cy="12" r="2.2" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function KindIcon({ kind, size = 16 }: { kind: string; size?: number }) {
  if (kind === 'wifi') return <WifiGlyph size={size} />;
  if (kind === 'ethernet') return <LanGlyph size={size} />;
  if (kind === 'virtual') return <BoxGlyph size={size} />;
  return <DotGlyph size={size} />;
}

export function SignalBars({ value }: { value: number }) {
  return (
    <span className="sigbars" title={`信号质量 ${value}%`}>
      {[1, 2, 3, 4, 5].map((i) => (
        <i key={i} className={value >= i * 20 - 10 ? 'on' : ''} style={{ height: 3 + i * 2.2 }} />
      ))}
    </span>
  );
}

export function Chevron({ open, size = 12 }: { open?: boolean; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 12 12" className={`chevron ${open ? 'open' : ''}`} aria-hidden="true">
      <path d="M4 2.5 8 6 4 9.5" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function SearchGlyph({ size = 14, className }: IconProps) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" className={className} aria-hidden="true">
      <circle cx="11" cy="11" r="6.5" />
      <path d="M20 20l-4.2-4.2" />
    </svg>
  );
}