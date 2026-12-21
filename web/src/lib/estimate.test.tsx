import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client.ts";
import type { Estimate, JobSpec, WindowUsage } from "../api/types.ts";
import { currentEstimate, projection, useEstimate } from "./estimate.ts";

const spec = (cpu: string): JobSpec => ({ name: "train", image: "ada/train:1", resources: { cpu, memory: "4Gi", gpu: 0 } });
const answer = (rate: number) => ({ rate }) as Estimate;

describe("useEstimate", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("waits for typing to settle, then asks once", async () => {
    const fetcher = vi.fn(async (s: JobSpec) => answer(Number(s.resources.cpu)));
    const { result, rerender } = renderHook(({ s }) => useEstimate(s, fetcher, 300), { initialProps: { s: spec("1") } });
    rerender({ s: spec("2") });
    rerender({ s: spec("4") });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(299);
    });
    expect(fetcher).not.toHaveBeenCalled();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(fetcher.mock.calls[0][0].resources.cpu).toBe("4");
    expect(result.current).toEqual({ status: "ready", estimate: answer(4) });
  });

  it("cancels the request in flight when the spec changes, and never shows its answer", async () => {
    const signals: AbortSignal[] = [];
    const resolvers: ((e: Estimate) => void)[] = [];
    const fetcher = vi.fn(
      (_s: JobSpec, signal: AbortSignal) =>
        new Promise<Estimate>((resolve) => {
          signals.push(signal);
          resolvers.push(resolve);
        }),
    );
    const { result, rerender } = renderHook(({ s }) => useEstimate(s, fetcher, 300), { initialProps: { s: spec("1") } });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(result.current.status).toBe("loading");
    rerender({ s: spec("2") });
    expect(signals[0].aborted).toBe(true);
    await act(async () => {
      resolvers[0](answer(1));
      await vi.advanceTimersByTimeAsync(300);
    });
    // The stale answer arrived after the abort and was dropped.
    expect(result.current.status).toBe("loading");
    await act(async () => {
      resolvers[1](answer(2));
    });
    expect(result.current).toEqual({ status: "ready", estimate: answer(2) });
  });

  it("keeps the last answer while a field is wrong and on failure", async () => {
    let fail = false;
    const fetcher = vi.fn(async () => {
      if (fail) {
        throw new ApiError(503, { code: "unavailable", message: "Down.", retryable: true });
      }
      return answer(1);
    });
    const { result, rerender } = renderHook(({ s }: { s: JobSpec | null }) => useEstimate(s, fetcher, 300), { initialProps: { s: spec("1") as JobSpec | null } });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    rerender({ s: null });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(currentEstimate(result.current)).toEqual(answer(1));
    fail = true;
    rerender({ s: spec("3") });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(result.current.status).toBe("error");
    expect(currentEstimate(result.current)).toEqual(answer(1));
  });
});

describe("projection", () => {
  const usage = (used: number, reserved: number, limit: number | null): WindowUsage => ({ kind: "week", start: "2026-11-02T00:00:00Z", end: "2026-11-09T00:00:00Z", used, reserved, limit, remaining: limit == null ? null : Math.max(0, limit - used - reserved) });

  it("takes the workload's cost out of what the window already reserves", () => {
    // The window is the one after reserving: 6 reserved holds the job's 4 and 2 of other work.
    expect(projection(usage(10, 6, 20), 4)).toEqual({ used: 10, others: 2, own: 4, total: 16, over: false });
  });

  it("is over only when the window itself is, not when the cost is counted twice", () => {
    // 10 used and 8 reserved of 20 fits. Adding the job's 4 again would have said 22 of 20.
    expect(projection(usage(10, 8, 20), 4).over).toBe(false);
    expect(projection(usage(10, 12, 20), 4)).toMatchObject({ total: 22, over: true });
    expect(projection(usage(10, 12, null), 4).over).toBe(false);
  });

  it("gives the workload no more of a window than the window reserves", () => {
    // The window ends before the job would: only 1.5 of its 4 falls inside.
    expect(projection(usage(3, 1.5, null), 4)).toEqual({ used: 3, others: 0, own: 1.5, total: 4.5, over: false });
  });
});
