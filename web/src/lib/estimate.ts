// The live estimate behind the submit form: `POST /estimate` as the fields change. Typing settles
// for a moment before a request goes out, and each new request cancels the one before it, so the
// panel never shows an answer for a spec that is no longer on screen.
import { useEffect, useRef, useState } from "react";
import { isAbort } from "../api/client.ts";
import type { Estimate, JobSpec } from "../api/types.ts";

export const ESTIMATE_DELAY = 300;

export type EstimateState =
  | { status: "idle" }
  | { status: "loading"; last: Estimate | null }
  | { status: "ready"; estimate: Estimate }
  | { status: "error"; error: unknown; last: Estimate | null };

/**
 * Estimates `spec` after it has stayed the same for `delay` ms. A null spec (the form has an
 * error) clears nothing: the last answer stays, marked stale by the caller.
 */
export function useEstimate(spec: JobSpec | null, fetcher: (spec: JobSpec, signal: AbortSignal) => Promise<Estimate>, delay = ESTIMATE_DELAY): EstimateState {
  const [state, setState] = useState<EstimateState>({ status: "idle" });
  const last = useRef<Estimate | null>(null);
  const key = spec ? JSON.stringify(spec) : null;
  const fetch = useRef(fetcher);
  fetch.current = fetcher;

  useEffect(() => {
    if (!key) {
      return;
    }
    const ctl = new AbortController();
    const timer = window.setTimeout(() => {
      setState({ status: "loading", last: last.current });
      fetch.current(JSON.parse(key) as JobSpec, ctl.signal).then(
        (estimate) => {
          if (!ctl.signal.aborted) {
            last.current = estimate;
            setState({ status: "ready", estimate });
          }
        },
        (error) => {
          if (!ctl.signal.aborted && !isAbort(error)) {
            setState({ status: "error", error, last: last.current });
          }
        },
      );
    }, delay);
    return () => {
      window.clearTimeout(timer);
      ctl.abort();
    };
  }, [key, delay]);

  return state;
}

export function currentEstimate(s: EstimateState): Estimate | null {
  return s.status === "ready" ? s.estimate : s.status === "idle" ? null : s.last;
}
