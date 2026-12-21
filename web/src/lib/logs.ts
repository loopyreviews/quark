// Streams a job's log. While the job can still write, the request follows (`follow=true` stays
// open until the job ends); a finished job's log is read once. Lines arriving in a burst are
// batched into one render per frame, and a very long log keeps its newest lines.
import { useCallback, useEffect, useRef, useState } from "react";
import { isAbort, streamLines } from "../api/client.ts";
import { jobLogsRequest } from "../api/endpoints.ts";

export const MAX_LINES = 50_000;
const TRIM_TO = 40_000;

export type LogStatus = "loading" | "streaming" | "ended" | "error";

export interface LogStream {
  lines: string[];
  status: LogStatus;
  error: unknown;
  /** The oldest lines were dropped to keep the page responsive. */
  trimmed: boolean;
  retry: () => void;
}

/** Appends a batch, dropping the oldest lines past the cap. Exported for tests. */
export function appendCapped(prev: string[], batch: string[], max = MAX_LINES, keep = TRIM_TO): { lines: string[]; trimmed: boolean } {
  const next = prev.concat(batch);
  if (next.length <= max) {
    return { lines: next, trimmed: false };
  }
  return { lines: next.slice(next.length - keep), trimmed: true };
}

export function useLogStream(jobId: string, opts: { follow: boolean; attempt?: number; worker?: number; timestamps?: boolean }): LogStream {
  const [lines, setLines] = useState<string[]>([]);
  const [status, setStatus] = useState<LogStatus>("loading");
  const [error, setError] = useState<unknown>(null);
  const [trimmed, setTrimmed] = useState(false);
  const [attemptKey, setAttemptKey] = useState(0);
  const buffer = useRef<string[]>([]);
  const frame = useRef<number | null>(null);

  const flush = useCallback(() => {
    frame.current = null;
    const batch = buffer.current;
    buffer.current = [];
    if (!batch.length) {
      return;
    }
    setLines((prev) => {
      const r = appendCapped(prev, batch);
      if (r.trimmed) {
        setTrimmed(true);
      }
      return r.lines;
    });
  }, []);

  useEffect(() => {
    const ctl = new AbortController();
    setLines([]);
    setTrimmed(false);
    setStatus("loading");
    setError(null);
    buffer.current = [];
    const { path, query } = jobLogsRequest(jobId, { follow: opts.follow || undefined, attempt: opts.attempt, worker: opts.worker, timestamps: opts.timestamps || undefined });
    streamLines(path, {
      query,
      signal: ctl.signal,
      onLines: (batch) => {
        setStatus((s) => (s === "loading" ? "streaming" : s));
        buffer.current.push(...batch);
        if (frame.current === null) {
          frame.current = requestAnimationFrame(flush);
        }
      },
    }).then(
      () => {
        if (frame.current !== null) {
          cancelAnimationFrame(frame.current);
        }
        flush();
        setStatus("ended");
      },
      (e) => {
        if (isAbort(e) || ctl.signal.aborted) {
          return;
        }
        flush();
        setError(e);
        setStatus("error");
      },
    );
    return () => {
      ctl.abort();
      if (frame.current !== null) {
        cancelAnimationFrame(frame.current);
        frame.current = null;
      }
    };
  }, [jobId, opts.follow, opts.attempt, opts.worker, opts.timestamps, attemptKey, flush]);

  return { lines, status, error, trimmed, retry: () => setAttemptKey((k) => k + 1) };
}
