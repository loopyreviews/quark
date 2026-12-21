// How a node's room divides, per resource: what Quark's work holds, what Quark keeps back (the
// reserve), what other tenants of the cluster hold, and what is free. The four always add up to
// what the cluster lets pods use (`allocatable`), so one bar can show them side by side.
import type { Node, Resources } from "../../api/types.ts";
import { plural } from "../../lib/format.ts";
import { cores, gib } from "../../lib/quantity.ts";

export type ResourceKey = "cpu" | "memory" | "gpu";

export interface Split {
  key: ResourceKey;
  label: string;
  total: number;
  allocated: number;
  reserve: number;
  other: number;
  free: number;
  /** Live use from the cluster, for display only; null when it is not reported. */
  live: number | null;
  format: (n: number) => string;
}

const READ: Record<ResourceKey, (r: Resources) => number> = {
  cpu: (r) => cores(r.cpu),
  memory: (r) => gib(r.memory),
  gpu: (r) => r.gpu,
};

function trim(n: number, places: number): string {
  return String(Number(n.toFixed(places)));
}

export const FORMAT: Record<ResourceKey, (n: number) => string> = {
  cpu: (n) => (n === 1 ? "1 core" : `${trim(n, 1)} cores`),
  memory: (n) => (n >= 1024 ? `${trim(n / 1024, 1)} TiB` : n > 0 && n < 1 ? `${Math.round(n * 1024)} MiB` : `${trim(n, n >= 100 ? 0 : 1)} GiB`),
  gpu: (n) => plural(Math.round(n), "GPU"),
};

const LABEL: Record<ResourceKey, string> = { cpu: "CPU", memory: "Memory", gpu: "GPUs" };

/** One resource of the given resource sets. Free is what is left, never below zero. */
export function splitOf(key: ResourceKey, r: { allocatable: Resources; allocated: Resources; reserve: Resources; other: Resources; free?: Resources }, live: number | null = null): Split {
  const read = READ[key];
  const total = read(r.allocatable);
  const allocated = read(r.allocated);
  const reserve = read(r.reserve);
  const other = read(r.other);
  const free = r.free ? read(r.free) : Math.max(0, total - allocated - reserve - other);
  return { key, label: LABEL[key], total, allocated, reserve, other, free, live, format: FORMAT[key] };
}

/** The bars a node shows: CPU and memory always, GPUs only where it has some. */
export function nodeSplits(n: Node): Split[] {
  const out = [splitOf("cpu", n, n.usage ? cores(n.usage.cpu) : null), splitOf("memory", n, n.usage ? gib(n.usage.memory) : null)];
  if (n.allocatable.gpu > 0) {
    out.push(splitOf("gpu", n));
  }
  return out;
}

/** The same split summed over nodes, for the cluster's summary. Nodes that are not ready add nothing. */
export function clusterSplits(nodes: Node[]): Split[] {
  const ready = nodes.filter((n) => n.ready);
  const keys: ResourceKey[] = ready.some((n) => n.allocatable.gpu > 0) ? ["cpu", "memory", "gpu"] : ["cpu", "memory"];
  return keys.map((key) => {
    const parts = ready.map((n) => splitOf(key, n));
    const sum = (f: (s: Split) => number) => parts.reduce((a, s) => a + f(s), 0);
    const live = ready.every((n) => n.usage) && key !== "gpu" ? ready.reduce((a, n) => a + (key === "cpu" ? cores(n.usage!.cpu) : gib(n.usage!.memory)), 0) : null;
    return { key, label: LABEL[key], total: sum((s) => s.total), allocated: sum((s) => s.allocated), reserve: sum((s) => s.reserve), other: sum((s) => s.other), free: sum((s) => s.free), live, format: FORMAT[key] };
  });
}
