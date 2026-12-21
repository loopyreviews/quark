// Pieces several pages share: a job's state pill, its reason chip, its priority badge, and the
// one compact job row used on the overview, the jobs list and the queue. Same object, same line.
import type { Job, ServiceState } from "../api/types.ts";
import { cu, rate, resourcesLabel } from "../lib/format.ts";
import { PRIORITY, REASON_ICON, STATE, reasonLabel } from "../lib/jobs.ts";
import { paths } from "../router.ts";
import { Avatar, Badge, Chip, StatePill, type StateTone } from "../ui/controls.tsx";
import { Row } from "../ui/page.tsx";
import { Elapsed, RelativeTime } from "../ui/RelativeTime.tsx";

export function JobState({ job }: { job: Pick<Job, "state" | "held"> }) {
  const s = STATE[job.state];
  if (job.state === "queued" && job.held) {
    return <StatePill tone="idle" label="On hold" icon="hand-stop" />;
  }
  return <StatePill tone={s.tone} label={s.label} live={s.live} />;
}

export function ReasonChip({ job }: { job: Job }) {
  const label = reasonLabel(job);
  if (!label || (job.held && job.reason === "held")) {
    return null;
  }
  return <Chip icon={job.reason ? REASON_ICON[job.reason] : undefined}>{label}</Chip>;
}

/** Only priorities other than normal are worth a badge in a row. */
export function PriorityBadge({ job, always }: { job: Job; always?: boolean }) {
  const p = job.spec.priority ?? "normal";
  if (p === "normal" && !always) {
    return null;
  }
  return <Badge tone={PRIORITY[p].tone}>{PRIORITY[p].label}</Badge>;
}

/**
 * One job on one line: its name, priority and reason; under it the id, owner and resources; at
 * the end its state and the figure that matters for that state (time running, units used, or
 * when it is expected to start).
 */
export function JobRow({ job, showOwner, mine, position }: { job: Job; showOwner?: boolean; mine?: boolean; position?: number }) {
  const figure =
    job.state === "running" || job.state === "starting" ? (
      <span className="row-figure">
        {job.started_at ? (
          <>
            <Elapsed from={job.started_at} /> ·{" "}
          </>
        ) : null}
        {rate(job.cu.rate)}
      </span>
    ) : job.state === "queued" ? (
      job.queue?.estimated_start ? (
        <span className="row-figure">
          starts <RelativeTime at={job.queue.estimated_start} kind="until" />
        </span>
      ) : null
    ) : (
      <span className="row-figure">{cu(job.cu.used)} CU</span>
    );
  return (
    <Row
      href={paths.job(job.id)}
      mine={mine}
      lead={showOwner ? <Avatar name={job.owner} seed={job.owner} src={job.owner_avatar_url} size={22} /> : undefined}
      name={
        <>
          {position !== undefined ? <span className="soft">{position}. </span> : null}
          {job.spec.name}
        </>
      }
      line={
        <>
          <PriorityBadge job={job} />
          {job.state === "queued" || job.state === "failed" || job.state === "timed_out" ? <ReasonChip job={job} /> : null}
        </>
      }
      sub={
        <>
          <span className="handle">{job.id}</span>
          {showOwner ? <> · {job.owner}</> : null} · {resourcesLabel(job.spec.resources, job.spec.workers)}
          {job.finished_at ? (
            <>
              {" "}
              · <RelativeTime at={job.finished_at} />
            </>
          ) : job.state === "queued" ? (
            <>
              {" "}
              · submitted <RelativeTime at={job.submitted_at} />
            </>
          ) : null}
        </>
      }
      end={
        <>
          {figure}
          <JobState job={job} />
        </>
      }
    />
  );
}

export const SERVICE_STATE: Record<ServiceState, { label: string; tone: StateTone; live?: boolean }> = {
  deploying: { label: "Deploying", tone: "info", live: true },
  running: { label: "Running", tone: "ok" },
  degraded: { label: "Degraded", tone: "wait" },
  stopped: { label: "Stopped", tone: "idle" },
  suspended: { label: "Suspended", tone: "idle" },
  expired: { label: "Expired", tone: "idle" },
  failed: { label: "Failed", tone: "err" },
};
