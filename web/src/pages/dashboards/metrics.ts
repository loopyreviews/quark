// Turning Prometheus answers into charts: values written in a chart's unit (the Grafana unit ids
// the built-in dashboards use), series named by a legend template, a range query's points laid on
// an even grid, and the time window for a range preset. No React here, so it is tested on its own.

import { isTerminal, type Job, type MetricSeries } from "../../api/types.ts";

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
 * Lays a range answer on an even grid from `start` to `end` every `step` seconds. A step with no
 * point (Prometheus leaves them out) stays empty, so a series that began late or ended early is
 * drawn where it was and nowhere else.
 */
export function alignSeries(series: MetricSeries[], start: number, end: number, step: number): (number | null)[][] {
  const n = Math.max(1, Math.floor((end - start) / step) + 1);
  return series.map((s) => {
    const out = new Array<number | null>(n).fill(null);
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

/** One bare selector, with no modifier: what it last was can be read straight from its samples. */
const SELECTOR = /^(?:[a-zA-Z_:][a-zA-Z0-9_:]*(?:\{[^{}]*\})?|\{[^{}]*\})$/;

/**
 * PromQL for the last value each series of `query` had in the `span` seconds before the time it is
 * asked at. A workload's series end with it, so "the latest" of work that is over is this, not an
 * instant query. A bare selector is read straight from its samples; anything else is evaluated
 * along the span, closely enough to catch a job that reported only as it ended.
 */
export function lastKnownQuery(query: string, span: number): string {
  const q = query.trim();
  const s = Math.max(15, Math.ceil(span));
  if (SELECTOR.test(q)) {
    return `last_over_time(${q}[${s}s])`;
  }
  return `last_over_time((${q})[${s}s:${Math.max(15, Math.ceil(s / 2880))}s])`;
}

/**
 * PromQL for every series' last value in the `span` seconds before it is asked: what `query` is
 * then, joined by the last value of each series that stopped before. A bare selector's samples
 * say both at once. Generated Grafana dashboards ask their panels the same way.
 */
export function wholeQuery(query: string, span: number): string {
  const q = query.trim();
  const known = lastKnownQuery(q, span);
  return SELECTOR.test(q) ? known : `(${q}) or ${known}`;
}

/**
 * The latest value of each series of `query` in a window `span` seconds long. `ask` puts a query
 * to the server at the window's end. A run is read as a `whole`: every series' last value in it,
 * so a stage that is over keeps its numbers beside the ones still running. Any other window is
 * about its end: what reports then, and only when nothing does, what last reported in it.
 * `unreadable` tells the error of a query that is not a set of series (a bare number), which has
 * no history to read back.
 */
export async function latestIn<T extends { series: unknown[] }>(
  ask: (query: string) => Promise<T>,
  query: string,
  span: number,
  whole: boolean,
  unreadable: (e: unknown) => boolean,
): Promise<T> {
  if (whole) {
    try {
      return await ask(wholeQuery(query, span));
    } catch (e) {
      if (!unreadable(e)) {
        throw e;
      }
      return ask(query);
    }
  }
  const now = await ask(query);
  if (now.series.length) {
    return now;
  }
  try {
    return await ask(lastKnownQuery(query, span));
  } catch (e) {
    if (!unreadable(e)) {
      throw e;
    }
    return now;
  }
}

export type RangePreset = "1h" | "6h" | "24h" | "7d" | "30d";

/** A range a page can show: a preset ending now, or the run of the dashboard's target. */
export type RangeChoice = RangePreset | "run";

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

/** When a target ran, in seconds since the epoch. `end` is null while it still runs. */
export interface Run {
  start: number;
  end: number | null;
}

type Lifecycle = Pick<Job, "state" | "started_at" | "finished_at">;

/**
 * The run of some jobs taken together (one job, or the stages of a pipeline): from the first start
 * to the last end. Null until one has started; open-ended until every one is over.
 */
export function runOf(jobs: Lifecycle[]): Run | null {
  const starts = jobs.flatMap((j) => (j.started_at ? [Date.parse(j.started_at) / 1000] : []));
  if (!starts.length) {
    return null;
  }
  const start = Math.min(...starts);
  if (jobs.some((j) => !isTerminal(j.state))) {
    return { start, end: null };
  }
  const ends = jobs.flatMap((j) => (j.finished_at ? [Date.parse(j.finished_at) / 1000] : []));
  return { start, end: Math.max(start, ...ends) };
}

/**
 * The window that holds a run: about 200 points across it on the same kind of grid as a preset,
 * with a step to spare before it and, once it is over, two after: a workload's last readings are
 * taken as it ends.
 */
export function runWindow(run: Run, now: number): { start: number; end: number; step: number } {
  const until = run.end ?? Math.max(run.start, now / 1000);
  const step = Math.max(15, Math.round((until - run.start) / 200));
  const start = Math.floor(run.start / step) * step - step;
  const end = Math.ceil(until / step) * step + (run.end == null ? 0 : 2 * step);
  return { start, end, step };
}

/**
 * What follows a dashboard's embed path so that Grafana shows what the page does, and leaves the
 * choosing to the page: its own range and refresh pickers are hidden. A range that ends now is
 * asked for as one ("now-6h" to "now"), so Grafana keeps it current when it refreshes; a run that
 * is over has fixed ends. A dashboard has no refresh of its own, so without one the frame looks
 * again only when its address changes, which `tick` makes it do.
 */
export function grafanaQuery(o: { range: RangeChoice; run: Run | null; win: { start: number; end: number }; refresh: string | null; tick: number; theme: "light" | "dark" }): string {
  const ran = o.range === "run" && o.run != null;
  const over = ran && o.run?.end != null;
  const from = ran ? Math.round(o.win.start * 1000) : `now-${o.range === "run" ? "6h" : o.range}`;
  const to = over ? Math.round(o.win.end * 1000) : "now";
  return `&_dash.hideTimePicker=true&theme=${o.theme}&from=${from}&to=${to}${o.refresh ? `&refresh=${o.refresh}` : `&_=${o.tick}`}`;
}

/** How much room a chart takes out of 24 columns: the asked width, else half. */
export function chartSpan(width?: number): number {
  return width && width >= 1 && width <= 24 ? Math.round(width) : 12;
}
