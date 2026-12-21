// Short English for times, durations, compute units and sizes. One phrase per value, the
// shortest that still reads as English ("6 days left", not "Expires in 6 days").
import { cores, gib } from "./quantity.ts";
import type { Resources } from "../api/types.ts";

const MIN = 60;
const HOUR = 3600;
const DAY = 86_400;

/** "now", "5m ago", "3h ago", "2d ago", then a short date. */
export function ago(iso: string, now = Date.now()): string {
  const s = Math.max(0, Math.floor((now - Date.parse(iso)) / 1000));
  if (s < 45) {
    return "now";
  }
  if (s < HOUR) {
    return `${Math.max(1, Math.round(s / MIN))}m ago`;
  }
  if (s < DAY) {
    return `${Math.floor(s / HOUR)}h ago`;
  }
  if (s < 30 * DAY) {
    return `${Math.floor(s / DAY)}d ago`;
  }
  return shortDate(iso, now);
}

/** A time ahead: "now", "in 4m", "in 3h", "in 2d". Past times read "now". */
export function until(iso: string, now = Date.now()): string {
  const s = Math.floor((Date.parse(iso) - now) / 1000);
  if (s < 45) {
    return "now";
  }
  if (s < HOUR) {
    return `in ${Math.max(1, Math.round(s / MIN))}m`;
  }
  if (s < DAY) {
    // Round to whole minutes first, so 4h 59m 40s reads "in 5h", never "in 4h 60m".
    const mins = Math.round(s / MIN);
    const h = Math.floor(mins / 60);
    const m = mins % 60;
    return m && h < 6 ? `in ${h}h ${m}m` : `in ${h}h`;
  }
  return `in ${Math.round(s / DAY)}d`;
}

/** "6 days left", "3 hours left", "12m left", "Expired". */
export function left(iso: string, now = Date.now()): string {
  const s = Math.floor((Date.parse(iso) - now) / 1000);
  if (s <= 0) {
    return "Expired";
  }
  if (s < HOUR) {
    return `${Math.max(1, Math.floor(s / MIN))}m left`;
  }
  if (s < DAY) {
    return plural(Math.floor(s / HOUR), "hour") + " left";
  }
  return plural(Math.floor(s / DAY), "day") + " left";
}

/** "Dec 20" this year, "Dec 20, 2025" otherwise. */
export function shortDate(iso: string, now = Date.now()): string {
  const d = new Date(iso);
  const sameYear = d.getFullYear() === new Date(now).getFullYear();
  return d.toLocaleDateString("en-US", { month: "short", day: "numeric", ...(sameYear ? {} : { year: "numeric" }) });
}

/** "Dec 20, 14:05" in the viewer's zone, for tooltips and timelines. */
export function dateTime(iso: string): string {
  const d = new Date(iso);
  return `${d.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" })}, ${clock(iso)}`;
}

/** "14:05" in the viewer's zone. */
export function clock(iso: string): string {
  return new Date(iso).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
}

/** "14:05:09" in the viewer's zone. */
export function clockSeconds(iso: string): string {
  return new Date(iso).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}

/** A span of seconds: "45s", "12m", "2h 5m", "3d 4h". */
export function duration(secs: number): string {
  const s = Math.max(0, Math.round(secs));
  if (s < MIN) {
    return `${s}s`;
  }
  if (s < HOUR) {
    const m = Math.floor(s / MIN);
    const r = s % MIN;
    return r && m < 10 ? `${m}m ${r}s` : `${m}m`;
  }
  if (s < DAY) {
    const h = Math.floor(s / HOUR);
    const m = Math.floor((s % HOUR) / MIN);
    return m ? `${h}h ${m}m` : `${h}h`;
  }
  const d = Math.floor(s / DAY);
  const h = Math.floor((s % DAY) / HOUR);
  return h ? `${d}d ${h}h` : `${d}d`;
}

/** A duration as people write it in a spec: "6h", "1h30m", "45m". */
export function durationSpec(secs: number): string {
  let rest = Math.max(0, Math.round(secs));
  let out = "";
  for (const [unit, size] of [
    ["d", DAY],
    ["h", HOUR],
    ["m", MIN],
    ["s", 1],
  ] as const) {
    const n = Math.floor(rest / size);
    rest %= size;
    if (n) {
      out += `${n}${unit}`;
    }
  }
  return out || "0s";
}

/** Seconds between two times, or from a time until now. */
export function elapsed(fromIso: string, toIso?: string | null, now = Date.now()): number {
  return Math.max(0, ((toIso ? Date.parse(toIso) : now) - Date.parse(fromIso)) / 1000);
}

/** Compute units: "1,284", "12.5", "0.25". Never "0.00" for a real amount. */
export function cu(v: number): string {
  if (v === 0) {
    return "0";
  }
  if (Math.abs(v) >= 100) {
    return Math.round(v).toLocaleString("en-US");
  }
  if (Math.abs(v) >= 10) {
    return trim(v.toFixed(1));
  }
  if (Math.abs(v) >= 0.01) {
    return trim(v.toFixed(2));
  }
  return trim(v.toFixed(4));
}

/** A rate: "4 CU/h". */
export function rate(v: number): string {
  return `${cu(v)} CU/h`;
}

function trim(s: string): string {
  return s.includes(".") ? s.replace(/0+$/, "").replace(/\.$/, "") : s;
}

/** Cores for people: "4 cores", "1 core", "500m". */
export function cpuLabel(q: string): string {
  const c = cores(q);
  if (c > 0 && c < 1) {
    return `${Math.round(c * 1000)}m cpu`;
  }
  return c === 1 ? "1 core" : `${trim(c.toFixed(2))} cores`;
}

/** Memory for people: "16 GiB", "512 MiB". */
export function memLabel(q: string): string {
  const g = gib(q);
  if (g > 0 && g < 1) {
    return `${Math.round(g * 1024)} MiB`;
  }
  return `${trim(g.toFixed(1))} GiB`;
}

/** One line of resources: "4 cores · 16 GiB · 1 GPU". */
export function resourcesLabel(r: Resources, workers = 1): string {
  const parts = [cpuLabel(r.cpu), memLabel(r.memory)];
  if (r.gpu > 0) {
    parts.push(plural(r.gpu, "GPU"));
  }
  const line = parts.join(" · ");
  return workers > 1 ? `${workers} × ${line}` : line;
}

/** Bytes: "1.2 GB", "640 MB", "12 KB". */
export function bytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n;
  let i = 0;
  while (v >= 1000 && i < units.length - 1) {
    v /= 1000;
    i++;
  }
  return `${i === 0 ? v : trim(v.toFixed(v >= 100 ? 0 : 1))} ${units[i]}`;
}

export function plural(n: number, word: string, many = `${word}s`): string {
  return `${n.toLocaleString("en-US")} ${n === 1 ? word : many}`;
}

/** A percentage of a whole, clamped to 0–100. */
export function percent(part: number, whole: number): number {
  if (!whole || whole <= 0) {
    return 0;
  }
  return Math.min(100, Math.max(0, (part / whole) * 100));
}
