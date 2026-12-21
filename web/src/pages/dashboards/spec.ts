// The dashboard editor's draft and its checks, mirroring `DashboardSpec::validate` on the server
// so a wrong spec is never sent. No React here, so it is tested on its own.

import type { Chart, ChartKind, Dashboard, DashboardSpec, DashboardTarget } from "../../api/types.ts";
import { nameError } from "../../lib/validation.ts";

export type TargetKind = "none" | "job" | "service" | "pipeline";

export interface Draft {
  name: string;
  title: string;
  targetKind: TargetKind;
  target: string;
  charts: Chart[];
}

export const MAX_CHARTS = 48;

export function blankChart(query = ""): Chart {
  return { title: "", query, kind: "timeseries", unit: "short", width: 12 };
}

export function emptyDraft(query?: string): Draft {
  return { name: "", title: "", targetKind: "none", target: "", charts: [blankChart(query)] };
}

function targetOf(t?: DashboardTarget): { targetKind: TargetKind; target: string } {
  if (t?.job) {
    return { targetKind: "job", target: t.job };
  }
  if (t?.service) {
    return { targetKind: "service", target: t.service };
  }
  if (t?.pipeline) {
    return { targetKind: "pipeline", target: t.pipeline };
  }
  return { targetKind: "none", target: "" };
}

/** A name the server accepts made from any text: "Job j-7f3k2a" becomes "job-j-7f3k2a". */
export function slug(s: string): string {
  return (
    s
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 40)
      .replace(/-+$/, "") || "dashboard"
  );
}

/** A draft to edit a dashboard, or to copy one (a built-in, say) under a new name. */
export function draftOf(d: Dashboard, copy = false): Draft {
  return {
    name: copy ? slug(`${d.spec.name}-copy`) : d.spec.name,
    title: copy ? `${d.spec.title?.trim() || d.spec.name} (copy)` : (d.spec.title ?? ""),
    ...targetOf(d.spec.target),
    charts: d.spec.charts.map((c) => ({ ...c })),
  };
}

export function targetFrom(d: Pick<Draft, "targetKind" | "target">): DashboardTarget | undefined {
  const v = d.target.trim();
  if (d.targetKind === "none" || !v) {
    return undefined;
  }
  return { [d.targetKind]: v };
}

/** The spec the draft sends. Empty optional fields are left out. */
export function specOf(d: Draft): DashboardSpec {
  return {
    name: d.name.trim(),
    title: d.title.trim() || undefined,
    target: targetFrom(d),
    charts: d.charts.map((c) => ({
      title: c.title.trim(),
      query: c.query.trim(),
      kind: c.kind,
      unit: c.unit || undefined,
      legend: c.legend?.trim() || undefined,
      width: c.width,
    })),
  };
}

/** Every problem with the draft, keyed by the server's field path (`charts[2].query`). */
export function draftProblems(d: Draft): Record<string, string> {
  const out: Record<string, string> = {};
  const n = d.name.trim();
  const e = n ? nameError("dashboard name", n) : "Name the dashboard.";
  if (e) {
    out.name = e;
  }
  if (d.targetKind !== "none" && !d.target.trim()) {
    out.target = `Enter the ${d.targetKind}, or choose no target.`;
  }
  if (!d.charts.length) {
    out.charts = "A dashboard needs at least one chart.";
  }
  if (d.charts.length > MAX_CHARTS) {
    out.charts = `A dashboard holds at most ${MAX_CHARTS} charts.`;
  }
  d.charts.forEach((c, i) => {
    if (!c.title.trim()) {
      out[`charts[${i}].title`] = "Every chart needs a title.";
    }
    if (!c.query.trim()) {
      out[`charts[${i}].query`] = "Every chart needs a PromQL query.";
    }
    if (c.width != null && !(Number.isInteger(c.width) && c.width >= 1 && c.width <= 24)) {
      out[`charts[${i}].width`] = "width is a number of columns from 1 to 24.";
    }
  });
  // A query naming a target variable needs that target.
  const t = targetFrom(d);
  d.charts.forEach((c, i) => {
    for (const v of ["job", "service", "pipeline"] as const) {
      if (c.query.includes(`$${v}`) && !t?.[v] && !out[`charts[${i}].query`]) {
        out[`charts[${i}].query`] = `This query uses $${v}, so the dashboard needs a ${v} as its target.`;
      }
    }
  });
  return out;
}

export const KIND_OPTIONS: { value: ChartKind; title: string; desc: string; icon: "chart-line" | "number" | "gauge" | "chart-bar" | "table" }[] = [
  { value: "timeseries", title: "Line", desc: "Values over the page's range", icon: "chart-line" },
  { value: "stat", title: "Figure", desc: "The latest value, large", icon: "number" },
  { value: "gauge", title: "Gauge", desc: "The latest value against its full scale", icon: "gauge" },
  { value: "bar", title: "Bars", desc: "The latest value of each series", icon: "chart-bar" },
  { value: "table", title: "Table", desc: "The latest value of each series, by label", icon: "table" },
];
