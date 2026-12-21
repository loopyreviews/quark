// The retention form: a repository's rule as four short fields, and back. Empty count and window
// fields switch that rule off; the tag patterns are a comma-separated list.
import type { Retention } from "../api/resource-types.ts";
import { DEFAULT_RETENTION } from "../api/resource-types.ts";
import { durationSpec } from "./format.ts";
import { parseDuration } from "./quantity.ts";

export interface RetentionValues {
  keep_last: string;
  keep_within: string;
  keep_tags: string;
  untagged_after: string;
}

function secs(v: number | string | null | undefined): number | null {
  if (v === null || v === undefined) {
    return null;
  }
  if (typeof v === "number") {
    return v;
  }
  const r = parseDuration(v);
  return r.ok ? r.value : null;
}

/** The rule in force: the repository's own, or the platform default. */
export function effectiveRetention(r: Retention | undefined): Retention {
  return r ?? DEFAULT_RETENTION;
}

export function toValues(r: Retention | undefined): RetentionValues {
  const e = effectiveRetention(r);
  const within = secs(e.keep_within);
  const untagged = secs(e.untagged_after);
  return {
    keep_last: e.keep_last == null ? "" : String(e.keep_last),
    keep_within: within == null ? "" : durationSpec(within),
    keep_tags: (e.keep_tags ?? []).join(", "),
    untagged_after: untagged == null ? durationSpec(DEFAULT_RETENTION.untagged_after) : durationSpec(untagged),
  };
}

export type RetentionErrors = Partial<Record<keyof RetentionValues, string>>;

export function toRetention(v: RetentionValues): { ok: true; value: Retention } | { ok: false; errors: RetentionErrors } {
  const errors: RetentionErrors = {};
  let keepLast: number | null = null;
  if (v.keep_last.trim()) {
    const n = Number(v.keep_last.trim());
    if (!/^\d+$/.test(v.keep_last.trim()) || n > 10_000) {
      errors.keep_last = "A whole number of tags, or empty to keep no count.";
    } else {
      keepLast = n;
    }
  }
  let within: number | null = null;
  if (v.keep_within.trim()) {
    const r = parseDuration(v.keep_within);
    if (!r.ok) {
      errors.keep_within = r.error;
    } else {
      within = r.value;
    }
  }
  const tags = v.keep_tags
    .split(",")
    .map((t) => t.trim())
    .filter(Boolean);
  const badTag = tags.find((t) => !/^[A-Za-z0-9_.*-]{1,128}$/.test(t));
  if (badTag) {
    errors.keep_tags = `“${badTag}” isn't a tag pattern: letters, digits, . _ - and * only.`;
  }
  let untagged = DEFAULT_RETENTION.untagged_after;
  if (v.untagged_after.trim()) {
    const r = parseDuration(v.untagged_after);
    if (!r.ok) {
      errors.untagged_after = r.error;
    } else if (r.value < 3600) {
      errors.untagged_after = "At least 1h: pushes in progress need the time.";
    } else {
      untagged = r.value;
    }
  }
  if (Object.keys(errors).length) {
    return { ok: false, errors };
  }
  const value: Retention = { untagged_after: untagged };
  if (keepLast !== null) {
    value.keep_last = keepLast;
  }
  if (within !== null) {
    value.keep_within = within;
  }
  if (tags.length) {
    value.keep_tags = tags;
  }
  return { ok: true, value };
}

/** The rule in one sentence, for people who can't change it. */
export function retentionLine(r: Retention | undefined): string {
  const e = effectiveRetention(r);
  const parts: string[] = [];
  if (e.keep_last != null) {
    parts.push(`the newest ${e.keep_last}`);
  }
  const within = secs(e.keep_within);
  if (within != null) {
    parts.push(`those pushed or pulled in the last ${durationSpec(within)}`);
  }
  if (e.keep_tags?.length) {
    parts.push(e.keep_tags.join(", "));
  }
  const kept = parts.length ? `Keeps ${parts.join(", ")}, and any tag in use.` : "Keeps only tags in use.";
  return `${kept} Untagged images go after ${durationSpec(secs(e.untagged_after) ?? DEFAULT_RETENTION.untagged_after)}.`;
}
