// Live updates. The server's `GET /events` is a stream of `Change` records that say what to fetch
// again (docs/api.md, Platform). One EventSource serves the whole tab; pages subscribe with a
// predicate and refetch what changed. There are no polling loops where this stream can do it.
import { useEffect, useRef, useSyncExternalStore } from "react";
import { API_PREFIX } from "./client.ts";
import type { Change } from "./types.ts";

export type LiveStatus = "idle" | "connecting" | "open" | "down";

type Listener = (c: Change) => void;

/** A `Change` the client makes up after a reconnect: everything may have changed while away. */
export const RESYNC: Change = { topic: "*" };

class LiveHub {
  private source: EventSource | null = null;
  private listeners = new Set<Listener>();
  private statusListeners = new Set<() => void>();
  private wasDown = false;
  private closeTimer: number | undefined;
  status: LiveStatus = "idle";

  constructor() {
    if (typeof window === "undefined") {
      return;
    }
    // A page leaving for the back/forward cache keeps its open requests: with the stream left open,
    // a few full page loads hold every connection the browser allows to this host, and the next
    // load waits. Close the stream on the way out; on the way back everything may have changed.
    window.addEventListener("pagehide", () => {
      this.source?.close();
      this.source = null;
    });
    window.addEventListener("pageshow", (e) => {
      if (e.persisted && this.listeners.size) {
        this.wasDown = true;
        this.open();
      }
    });
  }

  subscribe(fn: Listener): () => void {
    this.listeners.add(fn);
    window.clearTimeout(this.closeTimer);
    this.open();
    return () => {
      this.listeners.delete(fn);
      if (!this.listeners.size) {
        // A page swap unsubscribes and resubscribes in the same tick; keep the stream across it.
        this.closeTimer = window.setTimeout(() => this.close(), 2000);
      }
    };
  }

  onStatus(fn: () => void): () => void {
    this.statusListeners.add(fn);
    return () => this.statusListeners.delete(fn);
  }

  /** Delivers a change as if the server had sent it. The mock and the tests use this. */
  emit(c: Change) {
    for (const l of [...this.listeners]) {
      l(c);
    }
  }

  private setStatus(s: LiveStatus) {
    this.status = s;
    for (const l of [...this.statusListeners]) {
      l();
    }
  }

  private open() {
    if (this.source || typeof EventSource === "undefined") {
      return;
    }
    this.setStatus("connecting");
    const es = new EventSource(`${API_PREFIX}/events`, { withCredentials: true });
    this.source = es;
    es.onopen = () => {
      this.setStatus("open");
      if (this.wasDown) {
        // Changes sent while we were away are lost: have every page fetch again.
        this.wasDown = false;
        this.emit(RESYNC);
      }
    };
    es.onmessage = (e) => {
      try {
        const c = JSON.parse(e.data as string) as Change;
        if (c && typeof c.topic === "string") {
          this.emit(c);
        }
      } catch {
        // A line that is not a Change: ignore it rather than break the stream.
      }
    };
    es.onerror = () => {
      // EventSource reconnects by itself; remember to resync once it is back.
      this.wasDown = true;
      this.setStatus(es.readyState === EventSource.CLOSED ? "down" : "connecting");
      if (es.readyState === EventSource.CLOSED) {
        this.source = null;
        window.setTimeout(() => this.listeners.size && this.open(), 5000);
      }
    };
  }

  /** Closes the stream now, as when the session ends; the next subscriber opens it again. */
  close() {
    window.clearTimeout(this.closeTimer);
    if (!this.source && this.status === "idle") {
      return;
    }
    this.source?.close();
    this.source = null;
    this.setStatus("idle");
  }
}

export const live = new LiveHub();

/** Whether the live stream is connected. */
export function useLiveStatus(): LiveStatus {
  return useSyncExternalStore(
    (fn) => live.onStatus(fn),
    () => live.status,
  );
}

/** What a page listens for: topics, optionally narrowed to one id or one owner. */
export interface LiveMatch {
  topics: string[];
  id?: string | null;
  owner?: string | null;
}

/**
 * The server names its topics in the plural (`services`, docs/api.md `GET /events`); pages here
 * name what they listen for in the singular (`service`). A change matches under either name.
 */
const PLURAL_TOPIC: Record<string, string> = {
  jobs: "job",
  services: "service",
  nodes: "node",
  pipelines: "pipeline",
  secrets: "secret",
  volumes: "volume",
  images: "image",
  dashboards: "dashboard",
  integrations: "integration",
  controls: "control",
  users: "user",
};

export function matches(m: LiveMatch, c: Change): boolean {
  // `resync` is the server's own "fetch everything again" (docs/api.md, `GET /events`).
  if (c.topic === "*" || c.topic === "resync") {
    return true;
  }
  if (!m.topics.includes(c.topic) && !m.topics.includes(PLURAL_TOPIC[c.topic] ?? "")) {
    return false;
  }
  if (m.id && c.id && c.id !== m.id) {
    return false;
  }
  if (m.owner && c.owner && c.owner !== m.owner) {
    return false;
  }
  return true;
}

/**
 * Calls `onChange` when a matching change arrives. Bursts (a queue reshuffle touches many jobs)
 * collapse into one call after `debounceMs`.
 */
export function useLive(match: LiveMatch | null, onChange: () => void, debounceMs = 250) {
  const cb = useRef(onChange);
  cb.current = onChange;
  const key = match ? `${match.topics.join(",")}|${match.id ?? ""}|${match.owner ?? ""}` : "";
  useEffect(() => {
    if (!match) {
      return;
    }
    let timer: number | undefined;
    const off = live.subscribe((c) => {
      if (!matches(match, c)) {
        return;
      }
      window.clearTimeout(timer);
      timer = window.setTimeout(() => cb.current(), debounceMs);
    });
    return () => {
      window.clearTimeout(timer);
      off();
    };
    // The key captures the match's content; the object itself is new every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, debounceMs]);
}
