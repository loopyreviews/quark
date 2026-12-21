import { describe, expect, it } from "vitest";
import { overLimit, pickStep, rateOf, stepsFor, topLines, unitSentence, windowFor } from "./cu.ts";

const DEFAULTS = { cpu_core: 1, memory_gib: 0.5, gpu: 10, mode: "max" as const };

describe("unitSentence", () => {
  it("names each resource's hour and the mode", () => {
    expect(unitSentence(DEFAULTS)).toBe("A unit is an hour of 1 core, 2 GiB of memory or 0.1 GPUs. Work pays for whichever is largest.");
    expect(unitSentence({ ...DEFAULTS, mode: "sum" })).toBe("A unit is an hour of 1 core, 2 GiB of memory or 0.1 GPUs. Work pays for all of them added together.");
  });

  it("leaves out a free resource and handles odd weights", () => {
    expect(unitSentence({ ...DEFAULTS, gpu: 0 })).toBe("A unit is an hour of 1 core or 2 GiB of memory. Work pays for whichever is largest.");
    expect(unitSentence({ cpu_core: 3, memory_gib: 0, gpu: 0, mode: "max" })).toBe("A unit is an hour of 0.333 cores.");
    expect(unitSentence({ cpu_core: 0, memory_gib: 0, gpu: 0, mode: "max" })).toBe("Every weight is zero, so work is free.");
  });
});

describe("rateOf", () => {
  it("takes the largest share, or the sum", () => {
    const r = { cpu: "4", memory: "16Gi", gpu: 1 };
    expect(rateOf(r, DEFAULTS)).toEqual({ cpu: 4, memory: 8, gpu: 10, rate: 10 });
    expect(rateOf(r, { ...DEFAULTS, mode: "sum" }).rate).toBe(22);
    expect(rateOf({ cpu: "500m", memory: "512Mi", gpu: 0 }, DEFAULTS).rate).toBe(0.5);
  });
});

describe("chart range", () => {
  it("offers only readable steps", () => {
    expect(stepsFor("24h")).toEqual(["hour"]);
    expect(stepsFor("7d")).toEqual(["hour", "day"]);
    expect(stepsFor("30d")).toEqual(["hour", "day", "week"]);
    expect(stepsFor("90d")).toEqual(["day", "week"]);
    expect(pickStep("24h", "week")).toBe("hour");
    expect(pickStep("90d", "hour")).toBe("week");
    expect(pickStep("30d", "week")).toBe("week");
    expect(pickStep("7d", null)).toBe("day");
  });

  it("ends on the next boundary in UTC", () => {
    // Wednesday 2026-06-10 13:20 UTC.
    const now = Date.UTC(2026, 5, 10, 13, 20);
    expect(windowFor("24h", "hour", now)).toEqual({ from: "2026-06-09T14:00:00.000Z", to: "2026-06-10T14:00:00.000Z", step: 3600 });
    expect(windowFor("7d", "day", now)).toEqual({ from: "2026-06-04T00:00:00.000Z", to: "2026-06-11T00:00:00.000Z", step: 86_400 });
    // The next Monday is June 15; five weeks cover 30 days.
    expect(windowFor("30d", "week", now)).toEqual({ from: "2026-05-11T00:00:00.000Z", to: "2026-06-15T00:00:00.000Z", step: 604_800 });
    // On a Monday the window ends next Monday, so today is inside it.
    const monday = Date.UTC(2026, 5, 15, 9);
    expect(windowFor("30d", "week", monday).to).toBe("2026-06-22T00:00:00.000Z");
  });
});

describe("topLines", () => {
  const line = (key: string, total: number) => ({ key, values: [total / 2, total / 2], total });

  it("keeps small sets whole and drops empty lines", () => {
    expect(topLines([line("a", 1), line("b", 0), line("c", 3)]).map((l) => l.key)).toEqual(["c", "a"]);
  });

  it("folds the rest into Others", () => {
    const lines = ["a", "b", "c", "d", "e", "f", "g"].map((k, i) => line(k, i + 1));
    const out = topLines(lines, 5);
    expect(out.map((l) => l.key)).toEqual(["g", "f", "e", "d", "c", "others"]);
    expect(out[5]).toEqual({ key: "others", values: [1.5, 1.5], total: 3, others: true });
  });
});

describe("overLimit", () => {
  it("counts the reserved units", () => {
    expect(overLimit({ used: 80, reserved: 30, limit: 100 })).toBe(true);
    expect(overLimit({ used: 80, reserved: 20, limit: 100 })).toBe(false);
    expect(overLimit({ used: 1e6, reserved: 0, limit: null })).toBe(false);
  });
});
