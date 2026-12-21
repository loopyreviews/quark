// A pipeline as rows for the kit's Timeline: the pipeline itself, its jobs in stage order, then its
// services. Dashboards and controls have no time to draw.
import type { Pipeline } from "../../api/resource-types.ts";
import { isTerminal } from "../../api/types.ts";
import { cu } from "../../lib/format.ts";
import { STATE } from "../../lib/jobs.ts";
import { pipelineState, stagesOf } from "../../lib/pipeline.ts";
import type { TimelineRow, TimelineTone } from "../../lib/timeline.ts";
import { paths } from "../../router.ts";
import type { StateTone } from "../../ui/controls.tsx";
import { SERVICE_STATE } from "../parts.tsx";

// The kit's state tones as bar colours. Something still going is ink, never blue.
const TONE: Record<StateTone, TimelineTone> = { ok: "ok", err: "err", wait: "wait", idle: "idle", info: "live" };

const at = (iso: string | undefined) => (iso ? Date.parse(iso) : undefined);
const units = (used: number) => `${cu(used)} CU`;

export function pipelineRows(p: Pipeline): TimelineRow[] {
  const created = Date.parse(p.created_at);
  // The pipeline ran from when it was applied until its last job ended. One with no jobs is the
  // moment it was applied.
  const ends = p.jobs.map((j) => at(j.finished_at) ?? at(j.started_at) ?? Date.parse(j.submitted_at));
  const whole = pipelineState(p.state);
  const rows: TimelineRow[] = [
    {
      key: "pipeline",
      name: "Pipeline",
      tone: TONE[whole.tone],
      start: created,
      end: p.state === "running" ? undefined : Math.max(created, ...ends),
      state: whole.label,
      amount: units(p.cu.used),
    },
  ];

  for (const j of stagesOf(p.jobs).flat()) {
    const state = STATE[j.state];
    const queued = Date.parse(j.submitted_at);
    const start = at(j.started_at);
    rows.push({
      key: j.id,
      name: j.spec.name,
      href: paths.job(j.id),
      tone: TONE[state.tone],
      queued,
      start,
      end: isTerminal(j.state) ? Math.max(at(j.finished_at) ?? start ?? queued, start ?? queued) : undefined,
      state: state.label,
      amount: start === undefined ? undefined : units(j.cu.used),
    });
  }

  for (const s of p.services) {
    const state = SERVICE_STATE[s.state];
    const start = Date.parse(s.created_at);
    const live = s.state === "running" || s.state === "deploying" || s.state === "degraded";
    // A service that is over ended when its time ran out, or when it last changed.
    const ended = (s.state === "expired" ? at(s.expires_at) : undefined) ?? Date.parse(s.updated_at);
    rows.push({
      key: s.id,
      name: s.spec.name,
      href: paths.service(s.id),
      tone: TONE[state.tone],
      start,
      end: live ? undefined : Math.max(start, ended),
      state: state.label,
      amount: units(s.cu.used),
      verb: "up",
    });
  }
  return rows;
}
