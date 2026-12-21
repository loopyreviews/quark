// How a job's state, reason and priority read on screen. One table, so a state never changes
// colour or word between the list, the queue and the job page.
import type { BadgeTone, StateTone } from "../ui/controls.tsx";
import type { IconName } from "../ui/icons/Icon.tsx";
import type { Job, JobState, Priority } from "../api/types.ts";

export const STATE: Record<JobState, { label: string; tone: StateTone; live?: boolean }> = {
  queued: { label: "Queued", tone: "wait" },
  starting: { label: "Starting", tone: "info", live: true },
  running: { label: "Running", tone: "info", live: true },
  succeeded: { label: "Succeeded", tone: "ok" },
  failed: { label: "Failed", tone: "err" },
  cancelled: { label: "Cancelled", tone: "idle" },
  timed_out: { label: "Timed out", tone: "err" },
};

/** The short reason a job waits or ended, for chips. The sentence is `job.message`. */
export const REASON: Record<string, string> = {
  pending: "Not looked at yet",
  capacity: "Waiting for room",
  quota: "Over limit",
  dependency: "Waiting on jobs",
  concurrency: "At running limit",
  held: "On hold",
  behind: "Behind others",
  preempted: "Preempted",
  node_lost: "Node lost",
  unschedulable: "Can't fit",
  exit_code: "Exit code",
  out_of_memory: "Out of memory",
  image_pull: "Image pull failed",
  dependency_failed: "Dependency failed",
  cancelled: "Cancelled",
  deadline: "Ran too long",
  cluster_error: "Cluster error",
};

export const REASON_ICON: Record<string, IconName> = {
  pending: "circle-dashed",
  capacity: "server",
  quota: "alert-triangle",
  dependency: "git-merge",
  concurrency: "stack-2",
  held: "hand-stop",
  behind: "list",
  preempted: "bolt",
  node_lost: "server",
};

/** The chip for a job's reason, or null when the state says it all. */
export function reasonLabel(job: Pick<Job, "reason" | "exit_code" | "state">): string | null {
  if (!job.reason || job.reason === "cancelled") {
    return null;
  }
  if (job.reason === "exit_code" && job.exit_code !== undefined) {
    return `Exit code ${job.exit_code}`;
  }
  return REASON[job.reason] ?? job.reason.replace(/_/g, " ");
}

export const PRIORITY: Record<Priority, { label: string; tone: BadgeTone; desc: string; icon: IconName }> = {
  low: { label: "LOW", tone: "grey", desc: "Starts after everything else that waits.", icon: "arrow-down" },
  normal: { label: "NORMAL", tone: "blue", desc: "The default. First come, first served.", icon: "list" },
  high: { label: "HIGH", tone: "orange", desc: "Goes ahead of normal and low work.", icon: "arrow-up" },
  urgent: { label: "URGENT", tone: "red", desc: "Goes first, and may stop preemptible work to start.", icon: "alarm" },
};

/** Sentence-case priority names, for pickers and prose. */
export const PRIORITY_NAME: Record<Priority, string> = { low: "Low", normal: "Normal", high: "High", urgent: "Urgent" };

export function canCancel(j: Job): boolean {
  return j.state === "queued" || j.state === "starting" || j.state === "running";
}

export function canRetry(j: Job): boolean {
  return j.state === "failed" || j.state === "cancelled" || j.state === "timed_out";
}

export function canHold(j: Job): boolean {
  return j.state === "queued";
}
