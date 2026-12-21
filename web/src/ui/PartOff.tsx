// "This part is off": what a page shows when the server runs without the part that serves it (the
// registry, metrics, dashboards, integrations or control pages). Every route of such a part
// answers `not_configured` (501), which is permanent API behaviour, not a failure: so this is a
// calm, empty-state-shaped message in the server's own words, with no warning mark and no retry.
import type { ReactNode } from "react";
import { ApiError } from "../api/client.ts";
import { EmptyState } from "./page.tsx";
import "./part2.css";

/** The server's hint for a part that is off (`middleware.rs`, `nothing_serves`), for when the
 * page learns it from `GET /info` rather than from a refused request. */
export const OFF_HINT = "Whoever runs the server switches its parts on in its configuration.";

/** True when an error says the server runs without the part that would answer. */
export function isOff(e: unknown): e is ApiError {
  return e instanceof ApiError && e.code === "not_configured";
}

export interface PartOffProps {
  /** A label naming the part: "Metrics are off". */
  title: string;
  /** The refusal, when the page asked and the server said no. Its message and hint are shown as written. */
  error?: unknown;
  /** What is missing, when no request was made (the page read it from `GET /info`). */
  message?: string;
  /** What switches it on, for the people who can: shown only to admins by the caller. */
  detail?: ReactNode;
  compact?: boolean;
}

export function PartOff({ title, error, message, detail, compact }: PartOffProps) {
  const said = error instanceof ApiError ? error.message : (message ?? "This server does not offer this part.");
  const hint = error instanceof ApiError ? (error.hint ?? OFF_HINT) : OFF_HINT;
  return (
    <EmptyState
      icon="plug-off"
      compact={compact}
      title={title}
      line={
        <>
          {said} {hint}
          {detail ? <span className="part-off-detail">{detail}</span> : null}
        </>
      }
    />
  );
}
