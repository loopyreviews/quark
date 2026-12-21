// SVG charts with Qubit's conventions: drawn at their final state (no entry animation), a hairline
// grid, axis labels in the soft ink, a crosshair and a night tooltip on hover, and a legend whose
// entries focus one series (the rest fade) until clicked again or Escape. Named with aria-label on
// the figure, never an SVG <title>. A line is filled down to the axis with a flat wash of its own
// colour where that reads: under a chart's only line, and in every band of a stack.
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";

/** A round maximum and evenly spaced ticks for a value axis. Exported for tests. */
export function niceScale(max: number, count = 4): { max: number; ticks: number[] } {
  if (!(max > 0)) {
    return { max: 1, ticks: [0, 0.25, 0.5, 0.75, 1] };
  }
  const raw = max / count;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * mag).find((s) => s >= raw) ?? 10 * mag;
  const top = Math.ceil(max / step) * step;
  const ticks: number[] = [];
  for (let v = 0; v <= top + step / 2; v += step) {
    ticks.push(Number(v.toPrecision(12)));
  }
  return { max: top, ticks };
}

function useWidth<T extends HTMLElement>(): [React.RefObject<T | null>, number] {
  const ref = useRef<T>(null);
  const [w, setW] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) {
      return;
    }
    setW(el.clientWidth);
    const ro = new ResizeObserver(() => setW(el.clientWidth));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return [ref, w];
}

function useFocus(keys: string[]) {
  const [focus, setFocus] = useState<string | null>(null);
  useEffect(() => {
    if (focus && !keys.includes(focus)) {
      setFocus(null);
    }
  }, [keys, focus]);
  useEffect(() => {
    if (!focus) {
      return;
    }
    const key = (e: KeyboardEvent) => e.key === "Escape" && setFocus(null);
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, [focus]);
  return [focus, (k: string) => setFocus((f) => (f === k ? null : k))] as const;
}

function Legend({ items, focus, onFocus }: { items: { key: string; label: string; color: string }[]; focus: string | null; onFocus: (k: string) => void }) {
  if (items.length < 2) {
    return null;
  }
  return (
    <div className="chart-legend">
      {items.map((s) => (
        <button key={s.key} type="button" aria-pressed={!focus || focus === s.key} onClick={() => onFocus(s.key)}>
          <i className="swatch" style={{ "--sw": s.color } as CSSProperties} />
          {s.label}
        </button>
      ))}
    </div>
  );
}

const PAD = { top: 8, right: 8, bottom: 22, left: 40 };

/**
 * The series colours in the one order every chart takes them: ink first, then the hues of
 * `tokens.css`. Take them from the front and never cycle: a chart with more series than it has
 * colours for folds the rest into one "Others" line.
 */
export const SERIES_COLORS = [1, 2, 3, 4, 5, 6, 7].map((n) => `var(--series-${n})`);

/**
 * A place in `SERIES_COLORS` for each key, kept from one draw to the next. A series already on
 * the chart keeps its place whatever its rank becomes; a new one takes the first place nobody
 * holds; one that left gives its place up. Exported for tests.
 */
export function keepSlots(held: ReadonlyMap<string, number>, keys: string[]): Map<string, number> {
  const next = new Map<string, number>();
  for (const k of keys) {
    const slot = held.get(k);
    if (slot != null) {
      next.set(k, slot);
    }
  }
  const taken = new Set(next.values());
  let free = 0;
  for (const k of keys) {
    if (next.has(k)) {
      continue;
    }
    while (taken.has(free)) {
      free += 1;
    }
    next.set(k, free);
    taken.add(free);
  }
  return next;
}

/**
 * Colour follows the series, never its rank: the place each key holds in `SERIES_COLORS` while
 * it stays on the chart. A new `scope` (another grouping) starts over, and `null` for the keys
 * (nothing to draw yet) keeps the places as they are, so a reload repaints nobody.
 */
export function useSeriesSlots(keys: string[] | null, scope: string): Map<string, number> {
  const held = useRef<{ scope: string; slots: Map<string, number> }>({ scope, slots: new Map() });
  if (held.current.scope !== scope) {
    held.current = { scope, slots: new Map() };
  }
  if (keys) {
    // The same keys give the same places, so rendering twice changes nothing.
    held.current.slots = keepSlots(held.current.slots, keys);
  }
  return held.current.slots;
}

export interface Series {
  key: string;
  label: string;
  color: string;
  /** One value per step. Null where the series has nothing: a gap in its line. */
  values: (number | null)[];
}

/**
 * A series as line segments and lone points: a gap breaks the line, and a value with a gap on both
 * sides has no line to be part of, so it is drawn as a dot. Exported for tests.
 */
export function segments(values: (number | null)[]): { runs: number[][]; dots: number[] } {
  const runs: number[][] = [];
  const dots: number[] = [];
  let run: number[] = [];
  const close = () => {
    if (run.length > 1) {
      runs.push(run);
    } else if (run.length === 1) {
      dots.push(run[0]);
    }
    run = [];
  };
  values.forEach((v, i) => {
    if (v == null) {
      close();
    } else {
      run.push(i);
    }
  });
  close();
  return { runs, dots };
}

/**
 * Series laid on top of each other, the first at the bottom: where each one's band starts and ends
 * at every step. A step a series has nothing for adds nothing. Exported for tests.
 */
export function stack(values: (number | null)[][]): { base: number[]; top: number[] }[] {
  const n = Math.max(0, ...values.map((v) => v.length));
  const floor = new Array<number>(n).fill(0);
  return values.map((v) => {
    const base = floor.slice();
    for (let i = 0; i < n; i++) {
      floor[i] += Math.max(0, v[i] ?? 0);
    }
    return { base, top: floor.slice() };
  });
}

/** How strong a line's fill is: a wash, never a block of colour. */
const WASH = 0.1;
const BAND = 0.18;

export interface TimeSeriesProps {
  /** The figure's name for screen readers, and its visible title unless `hideTitle`. */
  title: string;
  hideTitle?: boolean;
  aside?: ReactNode;
  series: Series[];
  /** Milliseconds since the epoch of the first point, and seconds between points. */
  start: number;
  step: number;
  format: (v: number) => string;
  /** How a point's time is written on the axis and in the tooltip. */
  formatTime: (ms: number) => string;
  height?: number;
  empty?: string;
  /** Draw series that are zero throughout, for measurements where zero is a reading (metrics), not an absence (usage). */
  zeroIsData?: boolean;
  /**
   * The series are parts of one total (units by person, by node): each is a filled band on top of
   * the one before it, so the top edge is the total and the tooltip adds it up.
   */
  stacked?: boolean;
}

/**
 * Lines over time, one per series, with a crosshair that reads every series at once. A chart's
 * only line is filled down to the axis; `stacked` series are bands, the first at the bottom.
 */
export function TimeSeries({ title, hideTitle, aside, series, start, step, format, formatTime, height = 200, empty = "Nothing was used in this range.", zeroIsData, stacked }: TimeSeriesProps) {
  const [plotRef, width] = useWidth<HTMLDivElement>();
  const [hover, setHover] = useState<number | null>(null);
  const keys = useMemo(() => series.map((s) => s.key), [series]);
  const [focus, toggle] = useFocus(keys);
  const n = Math.max(0, ...series.map((s) => s.values.length));
  const bands = useMemo(() => (stacked && series.length > 1 ? stack(series.map((s) => s.values)) : null), [stacked, series]);
  const peak = bands ? Math.max(0, ...bands[bands.length - 1].top) : Math.max(0, ...series.flatMap((s) => s.values.map((v) => v ?? 0)));
  const any = series.some((s) => s.values.some((v) => v != null));
  const { max, ticks } = niceScale(peak);
  const iw = Math.max(0, width - PAD.left - PAD.right);
  const ih = height - PAD.top - PAD.bottom;
  const x = (i: number) => PAD.left + (n <= 1 ? iw / 2 : (i / (n - 1)) * iw);
  const y = (v: number) => PAD.top + ih - (v / max) * ih;
  const timeAt = (i: number) => start + i * step * 1000;
  const xTicks = n > 1 ? [0, Math.round((n - 1) / 3), Math.round((2 * (n - 1)) / 3), n - 1] : [0];
  const blank = n === 0 || !any || (peak === 0 && !zeroIsData);

  const onMove = (e: React.PointerEvent<SVGSVGElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const px = e.clientX - r.left - PAD.left;
    setHover(n <= 1 ? 0 : Math.min(n - 1, Math.max(0, Math.round((px / iw) * (n - 1)))));
  };
  // Draw the focused series last so it sits on top of the faded ones.
  const order = focus ? [...series.filter((s) => s.key !== focus), ...series.filter((s) => s.key === focus)] : series;
  const at = (i: number, v: number) => `${x(i).toFixed(1)},${y(v).toFixed(1)}`;
  const faded = (key: string) => focus != null && focus !== key;

  return (
    <figure className="chart" aria-label={title}>
      {!hideTitle || aside || series.length > 1 ? (
        <div className="chart-head">
          {!hideTitle ? <span className="chart-title">{title}</span> : <span />}
          {aside}
          <Legend items={series} focus={focus} onFocus={toggle} />
        </div>
      ) : null}
      <div className="chart-plot" ref={plotRef} style={{ height }}>
        {blank ? (
          <div className="chart-empty" style={{ height }}>
            {empty}
          </div>
        ) : width > 0 ? (
          <svg width={width} height={height} onPointerMove={onMove} onPointerLeave={() => setHover(null)} aria-hidden="true">
            {ticks.map((t) => (
              <g key={t}>
                <line className="chart-grid" x1={PAD.left} x2={width - PAD.right} y1={Math.round(y(t)) + 0.5} y2={Math.round(y(t)) + 0.5} />
                <text className="chart-axis" x={PAD.left - 8} y={y(t) + 3.5} textAnchor="end">
                  {format(t)}
                </text>
              </g>
            ))}
            {xTicks.map((i, k) => (
              <text key={k} className="chart-axis" x={x(i)} y={height - 6} textAnchor={k === 0 ? "start" : k === xTicks.length - 1 ? "end" : "middle"}>
                {formatTime(timeAt(i))}
              </text>
            ))}
            {hover != null ? <line className="chart-cursor" x1={Math.round(x(hover)) + 0.5} x2={Math.round(x(hover)) + 0.5} y1={PAD.top} y2={PAD.top + ih} /> : null}
            {bands ? (
              <>
                {series.map((s, k) => {
                  if (n < 2) {
                    return null;
                  }
                  const { base, top } = bands[k];
                  const up = top.map((v, i) => `${i ? "L" : "M"}${at(i, v)}`).join("");
                  const down = base.map((v, i) => `L${at(i, v)}`).reverse().join("");
                  // A solid grey for faded bands, as for faded lines.
                  return <path key={s.key} d={`${up}${down}Z`} fill={faded(s.key) ? "var(--skeleton)" : s.color} fillOpacity={faded(s.key) ? 1 : BAND} />;
                })}
                {/* The top band's line first: where a band is nothing, the one under it keeps its colour. */}
                {series
                  .map((s, k) => ({ s, ...bands[k] }))
                  .reverse()
                  .map(({ s, base, top }) => {
                    const dim = faded(s.key);
                    const color = dim ? "var(--skeleton)" : s.color;
                    // Only where the band has some height at one end or the other: a part that is nothing draws nothing.
                    let d = "";
                    let open = false;
                    for (let i = 0; i < n - 1; i++) {
                      const here = top[i] > base[i] || top[i + 1] > base[i + 1];
                      if (here) {
                        d += `${open ? "" : `M${at(i, top[i])}`}L${at(i + 1, top[i + 1])}`;
                      }
                      open = here;
                    }
                    const lone = n === 1 && top[0] > base[0];
                    const on = hover != null && !dim && top[hover] > base[hover];
                    return (
                      <g key={s.key}>
                        {d ? <path d={d} fill="none" stroke={color} strokeWidth={dim ? 1.5 : 2} strokeLinejoin="round" strokeLinecap="round" /> : null}
                        {lone ? <circle cx={x(0)} cy={y(top[0])} r={dim ? 2 : 2.5} fill={color} /> : null}
                        {on ? <circle cx={x(hover)} cy={y(top[hover])} r={4} fill={s.color} stroke="var(--card)" strokeWidth={2} /> : null}
                      </g>
                    );
                  })}
              </>
            ) : (
              order.map((s) => {
                const dim = faded(s.key);
                const { runs, dots } = segments(s.values);
                const d = runs.map((r) => r.map((i, k) => `${k ? "L" : "M"}${at(i, s.values[i] ?? 0)}`).join("")).join("");
                // A chart's only line is filled down to the axis. Several lines would wash over each other.
                const wash = series.length === 1 ? runs.map((r) => `${r.map((i, k) => `${k ? "L" : "M"}${at(i, s.values[i] ?? 0)}`).join("")}L${at(r[r.length - 1], 0)}L${at(r[0], 0)}Z`).join("") : "";
                // A solid grey for faded series, so overlapping lines never stack into two greys.
                const color = dim ? "var(--skeleton)" : s.color;
                const v = hover != null ? s.values[hover] : null;
                return (
                  <g key={s.key}>
                    {wash ? <path d={wash} fill={s.color} fillOpacity={WASH} /> : null}
                    {d ? <path d={d} fill="none" stroke={color} strokeWidth={dim ? 1.5 : 2} strokeLinejoin="round" strokeLinecap="round" /> : null}
                    {dots.map((i) => (
                      <circle key={i} cx={x(i)} cy={y(s.values[i] ?? 0)} r={dim ? 2 : 2.5} fill={color} />
                    ))}
                    {hover != null && v != null && !dim ? <circle cx={x(hover)} cy={y(v)} r={4} fill={s.color} stroke="var(--card)" strokeWidth={2} /> : null}
                  </g>
                );
              })
            )}
          </svg>
        ) : null}
        {hover != null && !blank ? (
          <div className="chart-tip" style={tipStyle(x(hover), width)}>
            <div className="chart-tip-title">{formatTime(timeAt(hover))}</div>
            {series
              .filter((s) => !focus || s.key === focus)
              .map((s) => {
                const v = s.values[hover];
                return (
                  <div key={s.key} className="chart-tip-row">
                    <i className="swatch" style={{ "--sw": s.color } as CSSProperties} />
                    {s.label}
                    <b>{v == null ? "–" : format(v)}</b>
                  </div>
                );
              })}
            {bands && !focus ? (
              <div className="chart-tip-row is-total">
                Total
                <b>{format(bands[bands.length - 1].top[hover] ?? 0)}</b>
              </div>
            ) : null}
          </div>
        ) : null}
      </div>
    </figure>
  );
}

function tipStyle(px: number, width: number): CSSProperties {
  // Beside the crosshair, on whichever side has room.
  return px > width / 2 ? { right: width - px + 12, top: 4 } : { left: px + 12, top: 4 };
}

export interface Bar {
  key: string;
  label: string;
  value: number;
  color?: string;
}

/** Vertical bars, one per item, with the value in a tooltip on hover. */
export function BarChart({
  title,
  hideTitle,
  aside,
  bars,
  format,
  height = 180,
  empty = "Nothing to show yet.",
}: {
  title: string;
  hideTitle?: boolean;
  aside?: ReactNode;
  bars: Bar[];
  format: (v: number) => string;
  height?: number;
  empty?: string;
}) {
  const [plotRef, width] = useWidth<HTMLDivElement>();
  const [hover, setHover] = useState<number | null>(null);
  const peak = Math.max(0, ...bars.map((b) => b.value));
  const { max, ticks } = niceScale(peak);
  const iw = Math.max(0, width - PAD.left - PAD.right);
  const ih = height - PAD.top - PAD.bottom;
  const slot = bars.length ? iw / bars.length : 0;
  const bw = Math.max(2, Math.min(36, slot * 0.62));
  const y = (v: number) => PAD.top + ih - (v / max) * ih;
  const every = Math.max(1, Math.ceil((bars.length * 56) / Math.max(iw, 1)));

  return (
    <figure className="chart" aria-label={title}>
      {!hideTitle || aside ? (
        <div className="chart-head">
          {!hideTitle ? <span className="chart-title">{title}</span> : <span />}
          {aside}
        </div>
      ) : null}
      <div className="chart-plot" ref={plotRef} style={{ height }}>
        {peak === 0 ? (
          <div className="chart-empty" style={{ height }}>
            {empty}
          </div>
        ) : width > 0 ? (
          <svg width={width} height={height} onPointerLeave={() => setHover(null)} aria-hidden="true">
            {ticks.map((t) => (
              <g key={t}>
                <line className="chart-grid" x1={PAD.left} x2={width - PAD.right} y1={Math.round(y(t)) + 0.5} y2={Math.round(y(t)) + 0.5} />
                <text className="chart-axis" x={PAD.left - 8} y={y(t) + 3.5} textAnchor="end">
                  {format(t)}
                </text>
              </g>
            ))}
            {bars.map((b, i) => {
              const cx = PAD.left + slot * i + slot / 2;
              const h = Math.max(b.value > 0 ? 2 : 0, (b.value / max) * ih);
              return (
                <g key={b.key} onPointerEnter={() => setHover(i)}>
                  <rect x={PAD.left + slot * i} y={PAD.top} width={slot} height={ih} fill="transparent" />
                  <rect
                    className={`chart-bar ${hover != null && hover !== i ? "is-dim" : ""}`}
                    x={cx - bw / 2}
                    y={PAD.top + ih - h}
                    width={bw}
                    height={h}
                    rx={Math.min(4, bw / 2)}
                    fill={b.color ?? "var(--series-1)"}
                  />
                  {i % every === 0 ? (
                    <text className="chart-axis" x={cx} y={height - 6} textAnchor="middle">
                      {b.label}
                    </text>
                  ) : null}
                </g>
              );
            })}
          </svg>
        ) : null}
        {hover != null && bars[hover] && peak > 0 ? (
          <div className="chart-tip" style={tipStyle(PAD.left + slot * hover + slot / 2, width)}>
            <div className="chart-tip-title">{bars[hover].label}</div>
            <div className="chart-tip-row">
              <i className="swatch" style={{ "--sw": bars[hover].color ?? "var(--series-1)" } as CSSProperties} />
              {title}
              <b>{format(bars[hover].value)}</b>
            </div>
          </div>
        ) : null}
      </div>
    </figure>
  );
}
