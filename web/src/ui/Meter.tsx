// Usage against a limit. One bar of flat segments (used, then reserved, and so on) with 2px gaps,
// rounded at both ends. Past the limit the bar rescales to the total and a tick marks the limit,
// so going over reads as the bar running past the line, not as a full bar.
import type { CSSProperties, ReactNode } from "react";

export interface MeterSegment {
  label: string;
  value: number;
  /** A CSS colour, usually a `--series-*` or status token. */
  color: string;
}

export interface MeterProps {
  /** What is measured, at the top left. */
  label: ReactNode;
  /** The figure at the top right of the label line, or the large figure under it. */
  aside?: ReactNode;
  figure?: ReactNode;
  segments: MeterSegment[];
  /** The limit. Absent or null means no limit: the bar is scaled to `scale` or the total. */
  limit?: number | null;
  /** The bar's full width when there is no limit. */
  scale?: number;
  /** Format a segment's value for the legend. */
  format?: (n: number) => string;
  legend?: boolean;
  compact?: boolean;
  className?: string;
}

/** Each segment's share of the bar and where the limit tick sits, both 0 to 1. Exported for tests. */
export function meterGeometry(segments: MeterSegment[], limit?: number | null, scale?: number) {
  const total = segments.reduce((s, x) => s + Math.max(0, x.value), 0);
  const full = Math.max(limit ?? 0, scale ?? 0, total, Number.EPSILON);
  const shares = segments.map((s) => Math.max(0, s.value) / full);
  const tick = limit != null && total > limit ? limit / full : null;
  return { total, shares, tick, over: limit != null && total > limit };
}

export function Meter({ label, aside, figure, segments, limit, scale, format = (n) => String(n), legend, compact, className }: MeterProps) {
  const { shares, tick } = meterGeometry(segments, limit, scale);
  const drawn = segments.map((s, i) => ({ ...s, share: shares[i] })).filter((s) => s.share > 0);
  const describe = segments.map((s) => `${s.label} ${format(s.value)}`).join(", ") + (limit != null ? `, limit ${format(limit)}` : "");
  return (
    <div className={`meter ${compact ? "is-compact" : ""} ${className ?? ""}`}>
      <div className="meter-label">
        <span>{label}</span>
        {aside ? <span>{aside}</span> : null}
      </div>
      {figure ? <div className="meter-figure">{figure}</div> : null}
      <div className="meter-bar" role="img" aria-label={describe}>
        {drawn.map((s) => (
          <span key={s.label} className="meter-seg" style={{ width: `${s.share * 100}%`, background: s.color }} />
        ))}
        {tick != null ? <span className="meter-tick" style={{ left: `${tick * 100}%` }} /> : null}
      </div>
      {legend ? (
        <div className="meter-legend">
          {segments.map((s) => (
            <span key={s.label}>
              <i className="swatch" style={{ "--sw": s.color } as CSSProperties} />
              {s.label} <b>{format(s.value)}</b>
            </span>
          ))}
          {limit != null ? (
            <span>
              Limit <b>{format(limit)}</b>
            </span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
