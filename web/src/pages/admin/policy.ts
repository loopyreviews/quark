// What the policy editor knows about each field of a `Policy`: its label, the one line of why, how
// its value is written and read back, and whether `null` (no limit, every pool) is allowed. Plus
// the override arithmetic: where a person's value comes from, and the patch that sets or resets it.
// No React here, so it is tested on its own.

import { PRIORITIES, type Policy, type PolicyPatch, type Priority } from "../../api/types.ts";
import { cu, durationSpec } from "../../lib/format.ts";
import { formatCpuMillis, formatMemoryMib, parseCpu, parseDuration, parseMemory, type Parsed } from "../../lib/quantity.ts";
import { nameError } from "../../lib/validation.ts";

export type FieldKind = "bool" | "priority" | "cpu" | "memory" | "count" | "duration" | "cu" | "pools";

export type PolicyKey = keyof Policy;

export interface FieldInfo {
  key: PolicyKey;
  kind: FieldKind;
  label: string;
  why: string;
  /** `null` is allowed and means no limit, or every pool. */
  nullable?: boolean;
}

export interface FieldGroup {
  title: string;
  fields: FieldInfo[];
}

export const POLICY_GROUPS: FieldGroup[] = [
  {
    title: "Jobs",
    fields: [
      { key: "submit_jobs", kind: "bool", label: "Submit jobs", why: "Off leaves them read-only for jobs." },
      { key: "max_priority", kind: "priority", label: "Highest priority", why: "The most their jobs may ask for." },
      { key: "preempt", kind: "bool", label: "Preempt", why: "Their urgent jobs may displace running jobs marked preemptible." },
      { key: "native_runtime", kind: "bool", label: "Native runtime", why: "Runs directly on a node as that node's user. Trusted people only." },
      { key: "max_workers", kind: "count", label: "Workers per job", why: "The most workers one job may have." },
      { key: "max_runtime", kind: "duration", label: "Longest runtime", why: "The longest a job may be allowed to run." },
      { key: "max_running_jobs", kind: "count", label: "Running jobs", why: "How many may run at once." },
      { key: "max_queued_jobs", kind: "count", label: "Queued jobs", why: "How many may wait in the queue." },
      { key: "pools", kind: "pools", label: "Pools", why: "The node pools their work may run on.", nullable: true },
    ],
  },
  {
    title: "Size",
    fields: [
      { key: "max_cpu", kind: "cpu", label: "CPU", why: "The most one worker or replica may ask for." },
      { key: "max_memory", kind: "memory", label: "Memory", why: "The most one worker or replica may ask for." },
      { key: "max_gpu", kind: "count", label: "GPUs", why: "The most one worker or replica may ask for." },
    ],
  },
  {
    title: "Services",
    fields: [
      { key: "create_services", kind: "bool", label: "Create services", why: "Off means they may not run services at all." },
      { key: "persistent_services", kind: "bool", label: "Persistent services", why: "Services that live until they are deleted." },
      { key: "public_services", kind: "bool", label: "Public services", why: "Expose a service on a public hostname." },
      { key: "max_services", kind: "count", label: "Services", why: "How many they may have." },
      { key: "max_replicas", kind: "count", label: "Replicas", why: "The most one service may have." },
      { key: "max_temporary_ttl", kind: "duration", label: "Temporary lifetime", why: "The longest a temporary service may live." },
    ],
  },
  {
    title: "Limits",
    fields: [
      { key: "cu_weekly", kind: "cu", label: "Weekly units", why: "Compute units per week, from Monday UTC.", nullable: true },
      { key: "cu_monthly", kind: "cu", label: "Monthly units", why: "Compute units per calendar month.", nullable: true },
      { key: "registry_quota", kind: "memory", label: "Image storage", why: "The total size of their images.", nullable: true },
    ],
  },
  {
    title: "Other",
    fields: [
      { key: "push_images", kind: "bool", label: "Push images", why: "To their own registry namespace." },
      { key: "manage_dashboards", kind: "bool", label: "Dashboards", why: "Create and edit their own dashboards." },
      { key: "own_integrations", kind: "bool", label: "Own integrations", why: "Connect their own Cloudflare zone." },
    ],
  },
];

export const POLICY_FIELDS: FieldInfo[] = POLICY_GROUPS.flatMap((g) => g.fields);

const U32_MAX = 4_294_967_295;

type Value = Policy[PolicyKey];

/** A field's value as it is typed in its text field. `null` is the empty string. */
export function fieldText(kind: FieldKind, v: Value): string {
  if (v == null) {
    return "";
  }
  switch (kind) {
    case "duration":
      return durationSpec(v as number);
    case "pools":
      return (v as string[]).join(", ");
    default:
      return String(v);
  }
}

/** A field's value for people, in a table or a summary: "4 cores", "No limit", "Every pool". */
export function fieldLabel(kind: FieldKind, v: Value): string {
  if (v == null) {
    return kind === "pools" ? "Every pool" : "No limit";
  }
  switch (kind) {
    case "bool":
      return v ? "On" : "Off";
    case "duration":
      return durationSpec(v as number);
    case "cu":
      return `${cu(v as number)} CU`;
    case "pools":
      return (v as string[]).length ? (v as string[]).join(", ") : "No pool";
    default:
      return String(v);
  }
}

/** Reads what was typed into a field, with the server's own rules and sentences. */
export function parseField(kind: FieldKind, raw: string): Parsed<Value> {
  const s = raw.trim();
  const ok = (value: Value): Parsed<Value> => ({ ok: true, value });
  const fail = (error: string): Parsed<Value> => ({ ok: false, error });
  switch (kind) {
    case "cpu": {
      const p = parseCpu(s);
      return p.ok ? ok(formatCpuMillis(p.value)) : p;
    }
    case "memory": {
      const p = parseMemory(s);
      return p.ok ? ok(formatMemoryMib(p.value)) : p;
    }
    case "duration": {
      const p = parseDuration(s);
      return p.ok ? ok(p.value) : p;
    }
    case "count": {
      if (!/^\d+$/.test(s)) {
        return fail("Use a whole number, 0 or more.");
      }
      const n = Number(s);
      return n > U32_MAX ? fail(`Use a number up to ${U32_MAX}.`) : ok(n);
    }
    case "cu": {
      const n = Number(s);
      if (!s || !Number.isFinite(n) || n < 0) {
        return fail("Use a number of units, 0 or more.");
      }
      return ok(n);
    }
    case "pools": {
      const names = [...new Set(s.split(/[\s,]+/).filter(Boolean))];
      for (const n of names) {
        const e = nameError("pool", n);
        if (e) {
          return fail(e);
        }
      }
      return ok(names);
    }
    case "priority":
      return (PRIORITIES as string[]).includes(s) ? ok(s as Priority) : fail("Choose low, normal, high or urgent.");
    case "bool":
      return s === "true" || s === "false" ? ok(s === "true") : fail("Choose on or off.");
  }
}

function same(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** Where a person's value of a field comes from: their role, or an override of their own. */
export function originOf(overrides: PolicyPatch | undefined, key: PolicyKey): "role" | "own" {
  return overrides && Object.prototype.hasOwnProperty.call(overrides, key) ? "own" : "role";
}

/**
 * The overrides after setting one field. A value equal to the role's drops the override, so the
 * person follows the role again when the role changes.
 */
export function setOverride(overrides: PolicyPatch | undefined, key: PolicyKey, value: Value, role: Policy): PolicyPatch {
  const next: Record<string, unknown> = { ...(overrides ?? {}) };
  if (same(role[key], value)) {
    delete next[key];
  } else {
    next[key] = value;
  }
  return next as PolicyPatch;
}

/** The overrides after resetting one field to the role's value. */
export function resetOverride(overrides: PolicyPatch | undefined, key: PolicyKey): PolicyPatch {
  const next: Record<string, unknown> = { ...(overrides ?? {}) };
  delete next[key];
  return next as PolicyPatch;
}

/** The policy a person gets: the role's, with their overrides on top. Mirrors the server. */
export function effective(role: Policy, overrides: PolicyPatch | undefined): Policy {
  return { ...role, ...(overrides ?? {}) } as Policy;
}

/** How many fields a person has of their own. */
export function overrideCount(overrides: PolicyPatch | undefined): number {
  return overrides ? Object.keys(overrides).length : 0;
}
