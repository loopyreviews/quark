// The data-fetching pattern every page uses: load on mount and when `deps` change, cancel what is
// in flight when they change again or the page goes away, drop stale answers, and refetch
// quietly when the live stream says the thing changed. Ported from Qubit's `useResource`, with
// cancellation and live updates added.
import { useCallback, useEffect, useRef, useState } from "react";
import { isAbort } from "../api/client.ts";
import { useLive, type LiveMatch } from "../api/live.ts";

export interface Resource<T> {
  data: T | null;
  error: unknown;
  /** True only until the first answer; refetches keep showing the data they replace. */
  loading: boolean;
  reload: () => Promise<void>;
  /** For optimistic updates: change the data now, roll back by setting it again on failure. */
  set: (fn: (prev: T | null) => T | null) => void;
}

export function useResource<T>(
  load: ((signal: AbortSignal) => Promise<T>) | null,
  deps: unknown[],
  opts: { live?: LiveMatch | null } = {},
): Resource<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [loading, setLoading] = useState(!!load);
  const loader = useRef(load);
  loader.current = load;
  const inflight = useRef<AbortController | null>(null);

  const reload = useCallback(async () => {
    const fn = loader.current;
    if (!fn) {
      setLoading(false);
      return;
    }
    inflight.current?.abort();
    const ctl = new AbortController();
    inflight.current = ctl;
    try {
      const v = await fn(ctl.signal);
      if (!ctl.signal.aborted) {
        setData(v);
        setError(null);
      }
    } catch (e) {
      if (!ctl.signal.aborted && !isAbort(e)) {
        setError(e);
      }
    } finally {
      if (inflight.current === ctl) {
        inflight.current = null;
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    setData(null);
    setError(null);
    setLoading(!!loader.current);
    void reload();
    return () => {
      inflight.current?.abort();
      inflight.current = null;
    };
    // The caller's deps decide when to load again, as with useEffect.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  useLive(opts.live ?? null, () => void reload());

  const set = useCallback((fn: (prev: T | null) => T | null) => setData((p) => fn(p)), []);
  return { data, error, loading, reload, set };
}
