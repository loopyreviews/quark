// Turning Prometheus answers into charts: values written in a chart's unit (the Grafana unit ids
// the built-in dashboards use), series named by a legend template, a range query's points laid on
// an even grid, and the time window for a range preset. No React here, so it is tested on its own.

import type { MetricSeries } from "../../api/types.ts";

export interface UnitInfo {
  value: string;
  title: string;
  desc: string;
}

export const UNITS: UnitInfo[] = [
  { value: "short", title: "Number", desc: "1.2K, 3.4M" },
  { value: "percentunit", title: "Ratio", desc: "0.25 is shown as 25%" },
  { value: "percent", title: "Percent", desc: "25 is shown as 25%" },
  { value: "bytes", title: "Bytes", desc: "KiB, MiB, GiB" },
  { value: "decbytes", title: "Bytes (decimal)", desc: "kB, MB, GB" },
  { value: "Bps", title: "Bytes per second", desc: "MiB/s" },
  { value: "s", title: "Seconds", desc: "ms, s, m, h" },
  { value: "ms", title: "Milliseconds", desc: "ms, s, m" },
  { value: "cores", title: "Cores", desc: "CPU cores" },
  { value: "reqps", title: "Requests per second", desc: "req/s" },
  { value: "none", title: "Plain", desc: "The value as it is" },
];

function trim(n: number, digits: number): string {
  return String(Number(n.toFixed(digits)));
}

function scaled(v: number, base: number, units: string[], suffix = ""): string {
  let x = Math.abs(v);
  let i = 0;
  while (x >= base && i < units.length - 1) {
    x /= base;
    i++;
  }
  const sign = v < 0 ? "-" : "";
  return `${sign}${trim(x, x >= 100 ? 0 : x >= 10 ? 1 : 2)}${units[i] ? ` ${units[i]}` : ""}${suffix}`;
}

function seconds(v: number): string {
  const a = Math.abs(v);
  if (a === 0) {
    return "0 s";
  }
  if (a < 1e-3) {
    return `${trim(v * 1e6, 0)} µs`;
  }
  if (a < 1) {
    return `${trim(v * 1e3, a < 0.01 ? 2 : 0)} ms`;
  }
  if (a < 60) {
    return `${trim(v, 2)} s`;
  }
  if (a < 3600) {
    return `${trim(v / 60, 1)} min`;
  }
  if (a < 86_400) {
    return `${trim(v / 3600, 1)} h`;
  }
  return `${trim(v / 86_400, 1)} d`;
}

/** A value written in a chart's unit. Unknown units are written as plain numbers. */
export function formatValue(v: number, unit = "short"): string {
  if (!Number.isFinite(v)) {
    return Number.isNaN(v) ? "–" : v > 0 ? "∞" : "-∞";
  }
  switch (unit) {
    case "percentunit":
      return `${trim(v * 100, Math.abs(v) < 0.1 ? 2 : 1)}%`;
    case "percent":
      return `${trim(v, Math.abs(v) < 10 ? 2 : 1)}%`;
    case "bytes":
      return scaled(v, 1024, ["B", "KiB", "MiB", "GiB", "TiB", "PiB"]);
    case "decbytes":
      return scaled(v, 1000, ["B", "kB", "MB", "GB", "TB", "PB"]);
    case "Bps":
      return scaled(v, 1024, ["B", "KiB", "MiB", "GiB", "TiB"], "/s");
    case "s":
      return seconds(v);
    case "ms":
      return seconds(v / 1000);
    case "cores":
      return `${trim(v, Math.abs(v) < 10 ? 2 : 1)} ${Math.abs(v) === 1 ? "core" : "cores"}`;
    case "reqps":
      return `${scaled(v, 1000, ["", "K", "M", "B"]).replace(/ (?=[KMB]$)/, "")} req/s`;
    case "none":
      return String(Number(v.toPrecision(6)));
    default:
      return scaled(v, 1000, ["", "K", "M", "B", "T"]).replace(/ (?=[KMBT]$)/, "");
  }
}

/**
 * A series' name: the chart's legend template with `{{label}}` filled in, or else its labels
 * written `k="v"` (the metric name first, as Prometheus writes a selector).
 */
export function seriesName(labels: Record<string, string>, legend?: string): string {
  if (legend && legend.trim()) {
    return legend.replace(/\{\{\s*([a-zA-Z_][a-zA-Z0-9_]*)\s*\}\}/g, (_, k: string) => labels[k] ?? "");
  }
  const { __name__: name, ...rest } = labels;
  const pairs = Object.entries(rest)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([k, v]) => `${k}="${v}"`)
    .join(", ");
  if (!pairs) {
    return name ?? "value";
  }
  return name ? `${name}{${pairs}}` : `{${pairs}}`;
}

/**
 * Lays a range answer on an even grid from `start` to `end` every `step` seconds. A missing point
 * (Prometheus leaves out steps with no sample) is drawn as 0.
 */
export function alignSeries(series: MetricSeries[], start: number, end: number, step: number): number[][] {
  const n = Math.max(1, Math.floor((end - start) / step) + 1);
  return series.map((s) => {
    const out = new Array<number>(n).fill(0);
    for (const [t, v] of s.points) {
      const i = Math.round((t - start) / step);
      if (i >= 0 && i < n && Number.isFinite(v)) {
        out[i] = v;
      }
    }
    return out;
  });
}

/** A series' latest value, for stat, gauge, bar and table charts. */
export function lastValue(s: MetricSeries): number {
  return s.points.length ? s.points[s.points.length - 1][1] : NaN;
}

export type RangePreset = "1h" | "6h" | "24h" | "7d" | "30d";

export const RANGE_PRESETS: { value: RangePreset; label: string; seconds: number }[] = [
  { value: "1h", label: "1h", seconds: 3600 },
  { value: "6h", label: "6h", seconds: 6 * 3600 },
  { value: "24h", label: "24h", seconds: 86_400 },
  { value: "7d", label: "7d", seconds: 7 * 86_400 },
  { value: "30d", label: "30d", seconds: 30 * 86_400 },
];

/**
 * The window of a range query ending now: about 240 points, on a step of whole seconds no finer
 * than 15, with the ends rounded to the step so every chart of a page shares the same grid.
 */
export function rangeWindow(preset: RangePreset, now: number): { start: number; end: number; step: number } {
  const span = RANGE_PRESETS.find((r) => r.value === preset)!.seconds;
  const step = Math.max(15, Math.round(span / 240));
  const end = Math.ceil(now / 1000 / step) * step;
  return { start: end - span, end, step };
}

/** How much room a chart takes out of 24 columns: the asked width, else half. */
export function chartSpan(width?: number): number {
  return width && width >= 1 && width <= 24 ? Math.round(width) : 12;
}
