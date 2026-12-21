import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client.ts";
import type { Estimate, JobSpec } from "../api/types.ts";
import { currentEstimate, useEstimate } from "./estimate.ts";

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
