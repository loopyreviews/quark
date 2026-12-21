// Times that tick. One shared clock for the whole page: every relative time re-renders from it, at
// a rate that matches its precision (every 15 seconds is plenty for "5m ago"), and the clock stops
// while the tab is hidden.
import { useSyncExternalStore } from "react";
import { ago, dateTime, duration, elapsed, left, until } from "../lib/format.ts";
import { Tooltip } from "./overlay.tsx";

const TICK = 15_000;
const SECOND = 1_000;

class Clock {
  private slow = new Set<() => void>();
  private fast = new Set<() => void>();
  private slowTimer: number | undefined;
  private fastTimer: number | undefined;
  private slowNow = Date.now();
  private fastNow = Date.now();

  subscribe(fine: boolean, fn: () => void): () => void {
    const set = fine ? this.fast : this.slow;
    set.add(fn);
    this.arm();
    return () => {
      set.delete(fn);
      this.arm();
    };
  }

  now(fine: boolean): number {
    // With nobody ticking, the stored time may be old; catch it up once, so the first render of a
    // new time is right and repeated reads within the period still agree (React compares them).
    // The distance is absolute because the system clock can also be set back.
    const t = Date.now();
    if (fine) {
      if (Math.abs(t - this.fastNow) >= SECOND && !this.fast.size) {
        this.fastNow = t;
      }
      return this.fastNow;
    }
    if (Math.abs(t - this.slowNow) >= TICK && !this.slow.size) {
      this.slowNow = t;
    }
    return this.slowNow;
  }

  private arm() {
    const hidden = typeof document !== "undefined" && document.visibilityState === "hidden";
    if (this.slow.size && !hidden && this.slowTimer === undefined) {
      this.slowTimer = window.setInterval(() => this.fire(false), TICK);
    } else if ((!this.slow.size || hidden) && this.slowTimer !== undefined) {
      window.clearInterval(this.slowTimer);
      this.slowTimer = undefined;
    }
    if (this.fast.size && !hidden && this.fastTimer === undefined) {
      this.fastTimer = window.setInterval(() => this.fire(true), SECOND);
    } else if ((!this.fast.size || hidden) && this.fastTimer !== undefined) {
      window.clearInterval(this.fastTimer);
      this.fastTimer = undefined;
    }
  }

  fire(fine: boolean) {
    const t = Date.now();
    if (fine) {
      this.fastNow = t;
      this.fast.forEach((f) => f());
    } else {
      this.slowNow = t;
      this.slow.forEach((f) => f());
    }
  }

  /** Called when the tab comes back: catch every time up at once, then resume ticking. */
  wake() {
    this.arm();
    this.fire(false);
    this.fire(true);
  }
}

const clock = new Clock();
if (typeof document !== "undefined") {
  document.addEventListener("visibilitychange", () => clock.wake());
}

/** The current time, refreshed every 15 seconds, or every second with `fine`. */
export function useNow(fine = false): number {
  return useSyncExternalStore(
    (fn) => clock.subscribe(fine, fn),
    () => clock.now(fine),
  );
}

export type RelativeKind = "ago" | "until" | "left";

/** "5m ago", "in 4m" or "6 days left", with the exact time in a tooltip. */
export function RelativeTime({ at, kind = "ago", tooltip = true }: { at: string; kind?: RelativeKind; tooltip?: boolean }) {
  const now = useNow();
  const text = kind === "ago" ? ago(at, now) : kind === "until" ? until(at, now) : left(at, now);
  const el = <time dateTime={at}>{text}</time>;
  return tooltip ? <Tooltip label={dateTime(at)}>{el}</Tooltip> : el;
}

/** How long something has run, ticking every second while it runs. */
export function Elapsed({ from, to }: { from: string; to?: string | null }) {
  const now = useNow(!to);
  return <span>{duration(elapsed(from, to, now))}</span>;
}
