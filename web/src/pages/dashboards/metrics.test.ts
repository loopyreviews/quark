import { describe, expect, it } from "vitest";
import { alignSeries, chartSpan, formatValue, lastValue, rangeWindow, seriesName } from "./metrics.ts";

describe("formatValue", () => {
  it("writes each unit", () => {
    expect(formatValue(1234, "short")).toBe("1.23K");
    expect(formatValue(12, "short")).toBe("12");
    expect(formatValue(0.256, "percentunit")).toBe("25.6%");
    expect(formatValue(42, "percent")).toBe("42%");
    expect(formatValue(3 * 1024 ** 3, "bytes")).toBe("3 GiB");
    expect(formatValue(1500, "decbytes")).toBe("1.5 kB");
    expect(formatValue(2048, "Bps")).toBe("2 KiB/s");
    expect(formatValue(0.25, "s")).toBe("250 ms");
    expect(formatValue(90, "s")).toBe("1.5 min");
    expect(formatValue(250, "ms")).toBe("250 ms");
    expect(formatValue(1, "cores")).toBe("1 core");
    expect(formatValue(2.5, "cores")).toBe("2.5 cores");
    expect(formatValue(1200, "reqps")).toBe("1.2K req/s");
    expect(formatValue(3.5, "reqps")).toBe("3.5 req/s");
    expect(formatValue(0.1234567, "none")).toBe("0.123457");
  });

  it("copes with odd values and unknown units", () => {
    expect(formatValue(NaN, "s")).toBe("–");
    expect(formatValue(Infinity)).toBe("∞");
    expect(formatValue(-2048, "bytes")).toBe("-2 KiB");
    expect(formatValue(7, "furlongs")).toBe("7");
  });
});

describe("seriesName", () => {
  it("fills a legend template", () => {
    expect(seriesName({ worker: "0", pod: "p" }, "worker {{worker}}")).toBe("worker 0");
    expect(seriesName({ worker: "0" }, "{{ worker }}/{{missing}}")).toBe("0/");
  });

  it("writes labels as a selector without a template", () => {
    expect(seriesName({ __name__: "up", job: "quark", a: "1" })).toBe('up{a="1", job="quark"}');
    expect(seriesName({ job: "quark" })).toBe('{job="quark"}');
    expect(seriesName({ __name__: "up" })).toBe("up");
    expect(seriesName({})).toBe("value");
  });
});

describe("alignSeries", () => {
  it("lays points on the grid and fills gaps with zero", () => {
    const s = [{ labels: {}, points: [[100, 1], [130, 3], [999, 9]] as [number, number][] }];
    expect(alignSeries(s, 100, 130, 10)).toEqual([[1, 0, 0, 3]]);
  });

  it("takes the last point", () => {
    expect(lastValue({ labels: {}, points: [[1, 2], [2, 5]] })).toBe(5);
    expect(Number.isNaN(lastValue({ labels: {}, points: [] }))).toBe(true);
  });
});

describe("rangeWindow", () => {
  it("rounds to the step", () => {
    const w = rangeWindow("1h", 1_000_007_000);
    expect(w.step).toBe(15);
    expect(w.end % 15).toBe(0);
    expect(w.end - w.start).toBe(3600);
    expect(rangeWindow("7d", 0).step).toBe(2520);
  });

  it("spans half the row by default", () => {
    expect(chartSpan()).toBe(12);
    expect(chartSpan(24)).toBe(24);
    expect(chartSpan(40)).toBe(12);
  });
});
