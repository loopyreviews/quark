// Compute units for people: the one-line definition from the settings, a workload's rate, and the
// range and step arithmetic of the usage chart. No React here, so it is tested on its own.

import type { CuWeights, Resources, UsageLine } from "../../api/types.ts";
import { cores, gib } from "../../lib/quantity.ts";

function num(n: number): string {
  return String(Number(n.toPrecision(3)));
}

/**
 * The one line under the usage chart: "A unit is an hour of 1 core, 2 GiB of memory or 0.1 GPUs.
 * Work pays for whichever is largest." A weight of zero leaves its resource out.
 */
export function unitSentence(w: CuWeights): string {
  const parts: string[] = [];
  if (w.cpu_core > 0) {
    const c = 1 / w.cpu_core;
    parts.push(`${num(c)} ${c === 1 ? "core" : "cores"}`);
  }
  if (w.memory_gib > 0) {
    parts.push(`${num(1 / w.memory_gib)} GiB of memory`);
  }
  if (w.gpu > 0) {
    const g = 1 / w.gpu;
    parts.push(`${num(g)} ${g === 1 ? "GPU" : "GPUs"}`);
  }
  if (!parts.length) {
    return "Every weight is zero, so work is free.";
  }
  const list = parts.length === 1 ? parts[0] : `${parts.slice(0, -1).join(", ")} or ${parts[parts.length - 1]}`;
  if (parts.length === 1) {
    return `A unit is an hour of ${list}.`;
  }
  return `A unit is an hour of ${list}. Work pays for ${w.mode === "sum" ? "all of them added together" : "whichever is largest"}.`;
}

/** Each resource's share of a rate, in units per hour, and the rate itself, as the server computes it. */
export function rateOf(r: Resources, w: CuWeights): { cpu: number; memory: number; gpu: number; rate: number } {
  const cpu = cores(r.cpu) * w.cpu_core;
  const memory = gib(r.memory) * w.memory_gib;
  const gpu = r.gpu * w.gpu;
  const rate = w.mode === "sum" ? cpu + memory + gpu : Math.max(cpu, memory, gpu);
  return { cpu, memory, gpu, rate };
}

// ---------------------------------------------------------------------------------- Chart range

export type RangeKey = "24h" | "7d" | "30d" | "90d";
export type StepKey = "hour" | "day" | "week";

export const RANGES: { value: RangeKey; label: string; hours: number }[] = [
  { value: "24h", label: "24h", hours: 24 },
  { value: "7d", label: "7d", hours: 24 * 7 },
  { value: "30d", label: "30d", hours: 24 * 30 },
  { value: "90d", label: "90d", hours: 24 * 90 },
];

export const STEPS: { value: StepKey; label: string; seconds: number }[] = [
  { value: "hour", label: "Hourly", seconds: 3600 },
  { value: "day", label: "Daily", seconds: 86_400 },
  { value: "week", label: "Weekly", seconds: 7 * 86_400 },
];

const DEFAULT_STEP: Record<RangeKey, StepKey> = { "24h": "hour", "7d": "day", "30d": "day", "90d": "week" };

/** The steps that make a readable chart for a range: at least two points and at most 1,000. */
export function stepsFor(range: RangeKey): StepKey[] {
  const hours = RANGES.find((r) => r.value === range)!.hours;
  return STEPS.filter((s) => {
    const n = Math.ceil((hours * 3600) / s.seconds);
    return n >= 2 && n <= 1000;
  }).map((s) => s.value);
}

/** The step to use: the asked one when it suits the range, otherwise the range's default. */
export function pickStep(range: RangeKey, step: string | null | undefined): StepKey {
  return stepsFor(range).includes(step as StepKey) ? (step as StepKey) : DEFAULT_STEP[range];
}

/**
 * The window to ask for: ends at the next step boundary after `now` (hours, UTC midnights, UTC
 * Mondays, as usage windows are counted), starts a whole number of steps before.
 */
export function windowFor(range: RangeKey, step: StepKey, now: number): { from: string; to: string; step: number } {
  const seconds = STEPS.find((s) => s.value === step)!.seconds;
  const hours = RANGES.find((r) => r.value === range)!.hours;
  const end = new Date(now);
  if (step === "hour") {
    end.setUTCMinutes(0, 0, 0);
    end.setUTCHours(end.getUTCHours() + 1);
  } else {
    end.setUTCHours(0, 0, 0, 0);
    end.setUTCDate(end.getUTCDate() + 1);
    if (step === "week") {
      // Days until the next Monday, counting today's midnight as passed.
      const toMonday = (8 - end.getUTCDay()) % 7;
      end.setUTCDate(end.getUTCDate() + toMonday);
    }
  }
  const n = Math.max(1, Math.ceil((hours * 3600) / seconds));
  const from = new Date(end.getTime() - n * seconds * 1000);
  return { from: from.toISOString(), to: end.toISOString(), step: seconds };
}

/**
 * The largest `top` lines by total, then one "Others" line summing the rest, so a chart of fifty
 * people stays readable. Lines with nothing in them are left out.
 */
export function topLines(lines: UsageLine[], top = 5): { key: string; values: number[]; total: number; others?: boolean }[] {
  const live = lines.filter((l) => l.total > 0).sort((a, b) => b.total - a.total || a.key.localeCompare(b.key));
  if (live.length <= top + 1) {
    return live;
  }
  const head = live.slice(0, top);
  const rest = live.slice(top);
  const n = Math.max(...rest.map((l) => l.values.length));
  const values = Array.from({ length: n }, (_, i) => rest.reduce((s, l) => s + (l.values[i] ?? 0), 0));
  return [...head, { key: "others", values, total: rest.reduce((s, l) => s + l.total, 0), others: true }];
}

/** Whether a window's use plus what is reserved runs past its limit. */
export function overLimit(w: { used: number; reserved: number; limit: number | null }): boolean {
  return w.limit != null && w.used + w.reserved > w.limit;
}
