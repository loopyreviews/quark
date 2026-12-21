// A pipeline's jobs in dependency order: each stage holds the jobs whose `after` all sit in earlier
// stages, so jobs that run side by side share a stage. Ids outside the pipeline don't hold a job back.
import type { Job } from "../api/types.ts";
import type { StateTone } from "../ui/controls.tsx";

export function stagesOf(jobs: Job[]): Job[][] {
  const ids = new Set(jobs.map((j) => j.id));
  const level = new Map<string, number>();
  const byId = new Map(jobs.map((j) => [j.id, j]));
  const visiting = new Set<string>();
  const depth = (j: Job): number => {
    const known = level.get(j.id);
    if (known !== undefined) {
      return known;
    }
    if (visiting.has(j.id)) {
      return 0; // A cycle can't be submitted; don't loop if one shows up anyway.
    }
    visiting.add(j.id);
    let d = 0;
    for (const a of j.spec.after ?? []) {
      const dep = ids.has(a) ? byId.get(a) : undefined;
      if (dep) {
        d = Math.max(d, depth(dep) + 1);
      }
    }
    visiting.delete(j.id);
    level.set(j.id, d);
    return d;
  };
  const stages: Job[][] = [];
  for (const j of jobs) {
    const d = depth(j);
    (stages[d] ??= []).push(j);
  }
  return stages.filter(Boolean).map((s) => s.sort((a, b) => a.submitted_at.localeCompare(b.submitted_at) || a.spec.name.localeCompare(b.spec.name)));
}

export const PIPELINE_STATE: Record<string, { label: string; tone: StateTone; live?: boolean }> = {
  running: { label: "Running", tone: "info", live: true },
  succeeded: { label: "Succeeded", tone: "ok" },
  failed: { label: "Failed", tone: "err" },
  cancelled: { label: "Cancelled", tone: "idle" },
};

export function pipelineState(state: string) {
  return PIPELINE_STATE[state] ?? { label: state.charAt(0).toUpperCase() + state.slice(1), tone: "idle" as StateTone };
}

/** The dot for a stage: the worst state among its jobs. */
export function stageDot(jobs: Job[]): string {
  const states = new Set(jobs.map((j) => j.state));
  if (states.has("failed") || states.has("timed_out")) {
    return "var(--err-dot)";
  }
  if (states.has("running") || states.has("starting")) {
    return "var(--info-dot)";
  }
  if (states.has("queued")) {
    return "var(--wait-dot)";
  }
  if ([...states].every((s) => s === "succeeded")) {
    return "var(--ok-dot)";
  }
  return "var(--ink-faint)";
}
