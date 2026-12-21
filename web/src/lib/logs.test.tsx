import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QUIET_AFTER_MS, useTextStream } from "./logs.ts";

describe("a log that has said nothing yet", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    // An answer that never comes: what a proxy holding the headers of a quiet stream looks like.
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>(() => undefined)),
    );
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("reads as open and quiet after a moment when it is followed", () => {
    const { result, unmount } = renderHook(() => useTextStream({ path: "/jobs/j-1/logs", query: { follow: true } }));
    expect(result.current.status).toBe("loading");
    act(() => {
      vi.advanceTimersByTime(QUIET_AFTER_MS - 1);
    });
    expect(result.current.status).toBe("loading");
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(result.current.status).toBe("streaming");
    expect(result.current.lines).toEqual([]);
    unmount();
  });

  it("stays loading when it is read once: a finished log is all there or not yet", () => {
    const { result, unmount } = renderHook(() => useTextStream({ path: "/jobs/j-1/logs", query: {} }));
    act(() => {
      vi.advanceTimersByTime(QUIET_AFTER_MS * 4);
    });
    expect(result.current.status).toBe("loading");
    unmount();
  });

  it("does not speak for a stream that was left", () => {
    const { result, unmount, rerender } = renderHook(({ id }) => useTextStream({ path: `/jobs/${id}/logs`, query: { follow: true } }), { initialProps: { id: "j-1" } });
    act(() => {
      vi.advanceTimersByTime(QUIET_AFTER_MS - 100);
    });
    // Another job's log: its own moment starts over.
    rerender({ id: "j-2" });
    act(() => {
      vi.advanceTimersByTime(200);
    });
    expect(result.current.status).toBe("loading");
    act(() => {
      vi.advanceTimersByTime(QUIET_AFTER_MS);
    });
    expect(result.current.status).toBe("streaming");
    unmount();
  });
});

describe("a followed log that fails", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("says so, and the quiet moment does not cover it up", async () => {
    vi.useFakeTimers();
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify({ error: { code: "not_found", message: "No such job.", retryable: false } }), { status: 404, headers: { "Content-Type": "application/json" } })),
    );
    const { result, unmount } = renderHook(() => useTextStream({ path: "/jobs/nope/logs", query: { follow: true } }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });
    expect(result.current.status).toBe("error");
    act(() => {
      vi.advanceTimersByTime(QUIET_AFTER_MS * 2);
    });
    expect(result.current.status).toBe("error");
    unmount();
  });
});
