// Streams a job's log. While the job can still write, the request follows (`follow=true` stays
// open until the job ends); a finished job's log is read once. Lines arriving in a burst are
// batched into one render per frame, and a very long log keeps its newest lines.
import { useCallback, useEffect, useRef, useState } from "react";
import { isAbort, streamLines, type RequestOptions } from "../api/client.ts";
import { jobLogsRequest } from "../api/endpoints.ts";

export const MAX_LINES = 50_000;
const TRIM_TO = 40_000;
/**
 * How long a followed log may say nothing before it is taken as open and quiet. Its answer's
 * headers can't tell: a proxy may hold them back until the first bytes (a Cloudflare tunnel does),
 * so work that has written nothing yet would read as still loading for as long as it stays quiet.
 */
export const QUIET_AFTER_MS = 2500;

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
  return useTextStream(jobLogsRequest(jobId, { follow: opts.follow || undefined, attempt: opts.attempt, worker: opts.worker, timestamps: opts.timestamps || undefined }));
}

/**
 * Streams any plain-text log route (a job's or a service's), the request given as its path and
 * query. A new request (a different path or query) starts the stream again from the top.
 */
export function useTextStream(request: { path: string; query: RequestOptions["query"] }): LogStream {
  const [lines, setLines] = useState<string[]>([]);
  const [status, setStatus] = useState<LogStatus>("loading");
  const [error, setError] = useState<unknown>(null);
  const [trimmed, setTrimmed] = useState(false);
  const [attemptKey, setAttemptKey] = useState(0);
  const buffer = useRef<string[]>([]);
  const frame = useRef<number | null>(null);
  const key = JSON.stringify(request);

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
    const { path, query } = JSON.parse(key) as { path: string; query: RequestOptions["query"] };
    const quiet = query?.follow ? window.setTimeout(() => setStatus((s) => (s === "loading" ? "streaming" : s)), QUIET_AFTER_MS) : undefined;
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
      window.clearTimeout(quiet);
      if (frame.current !== null) {
        cancelAnimationFrame(frame.current);
        frame.current = null;
      }
    };
  }, [key, attemptKey, flush]);

  return { lines, status, error, trimmed, retry: () => setAttemptKey((k) => k + 1) };
}
