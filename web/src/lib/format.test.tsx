import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RelativeTime } from "../ui/RelativeTime.tsx";
import { ago, cu, duration, durationSpec, left, plural, resourcesLabel, until } from "./format.ts";

const NOW = Date.parse("2026-12-20T12:00:00Z");
const at = (secs: number) => new Date(NOW + secs * 1000).toISOString();

describe("relative times", () => {
  it("reads the past shortly", () => {
    expect(ago(at(-10), NOW)).toBe("now");
    expect(ago(at(-5 * 60), NOW)).toBe("5m ago");
    expect(ago(at(-3 * 3600), NOW)).toBe("3h ago");
    expect(ago(at(-2 * 86_400), NOW)).toBe("2d ago");
    expect(ago(at(-60 * 86_400), NOW)).toBe("Oct 21");
  });

  it("reads the future and what is left", () => {
    expect(until(at(4 * 60), NOW)).toBe("in 4m");
    expect(until(at(2 * 3600 + 15 * 60), NOW)).toBe("in 2h 15m");
    expect(until(at(-60), NOW)).toBe("now");
    expect(left(at(6 * 86_400 + 60), NOW)).toBe("6 days left");
    expect(left(at(3600 + 5), NOW)).toBe("1 hour left");
    expect(left(at(-1), NOW)).toBe("Expired");
  });

  it("writes durations people read and type", () => {
    expect(duration(45)).toBe("45s");
    expect(duration(9 * 60 + 15)).toBe("9m 15s");
    expect(duration(2 * 3600 + 5 * 60)).toBe("2h 5m");
    expect(duration(3 * 86_400 + 4 * 3600)).toBe("3d 4h");
    expect(durationSpec(5400)).toBe("1h30m");
    expect(durationSpec(0)).toBe("0s");
  });
});

describe("figures", () => {
  it("never rounds a real amount of units to zero", () => {
    expect(cu(0)).toBe("0");
    expect(cu(0.0012)).toBe("0.0012");
    expect(cu(12.5)).toBe("12.5");
    expect(cu(1284.4)).toBe("1,284");
  });

  it("names resources and counts", () => {
    expect(resourcesLabel({ cpu: "500m", memory: "512Mi", gpu: 0 })).toBe("500m cpu · 512 MiB");
    expect(resourcesLabel({ cpu: "16", memory: "128Gi", gpu: 4 }, 2)).toBe("2 × 16 cores · 128 GiB · 4 GPUs");
    expect(plural(1, "job")).toBe("1 job");
    expect(plural(1200, "job")).toBe("1,200 jobs");
  });
});

describe("RelativeTime", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
  });
  afterEach(() => vi.useRealTimers());

  it("ticks on the shared clock", async () => {
    render(<RelativeTime at={at(-30)} tooltip={false} />);
    expect(screen.getByText("now")).toBeTruthy();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(4.5 * 60_000);
    });
    expect(screen.getByText("5m ago")).toBeTruthy();
  });
});
