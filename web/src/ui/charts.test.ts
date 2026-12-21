import { describe, expect, it } from "vitest";
import { SERIES_COLORS, keepSlots, segments, stack } from "./charts.tsx";

describe("segments", () => {
  it("breaks the line at a gap and draws a lone value as a dot", () => {
    expect(segments([1, 2, null, 3, null, null, 4, 5, 6])).toEqual({ runs: [[0, 1], [6, 7, 8]], dots: [3] });
  });

  it("draws a series of one reading, and nothing for none", () => {
    expect(segments([null, null, 0.95, null])).toEqual({ runs: [], dots: [2] });
    expect(segments([7])).toEqual({ runs: [], dots: [0] });
    expect(segments([null, null])).toEqual({ runs: [], dots: [] });
    expect(segments([])).toEqual({ runs: [], dots: [] });
  });

  it("keeps an unbroken series whole", () => {
    expect(segments([0, 0, 3])).toEqual({ runs: [[0, 1, 2]], dots: [] });
  });
});

describe("stack", () => {
  it("lays each series on the one before it, the first at the bottom", () => {
    expect(stack([[1, 2, 0], [3, 0, 4]])).toEqual([
      { base: [0, 0, 0], top: [1, 2, 0] },
      { base: [1, 2, 0], top: [4, 2, 4] },
    ]);
  });

  it("counts a missing or negative value as nothing, and pads a short series", () => {
    expect(stack([[1, null, -2], [5]])).toEqual([
      { base: [0, 0, 0], top: [1, 0, 0] },
      { base: [1, 0, 0], top: [6, 0, 0] },
    ]);
    expect(stack([])).toEqual([]);
  });
});

describe("SERIES_COLORS", () => {
  it("starts with ink and never repeats a colour", () => {
    expect(SERIES_COLORS[0]).toBe("var(--series-1)");
    expect(new Set(SERIES_COLORS).size).toBe(SERIES_COLORS.length);
  });
});

describe("keepSlots", () => {
  it("hands out places from the front", () => {
    expect([...keepSlots(new Map(), ["ada", "grace", "linus"])]).toEqual([["ada", 0], ["grace", 1], ["linus", 2]]);
  });

  it("keeps a series' place when the ranking changes", () => {
    const first = keepSlots(new Map(), ["ada", "grace", "linus"]);
    expect(Object.fromEntries(keepSlots(first, ["linus", "ada", "grace"]))).toEqual({ ada: 0, grace: 1, linus: 2 });
  });

  it("gives a newcomer the first place nobody holds", () => {
    const first = keepSlots(new Map(), ["ada", "grace", "linus"]);
    const next = keepSlots(first, ["linus", "noor", "ada", "hedy"]);
    expect(Object.fromEntries(next)).toEqual({ ada: 0, noor: 1, linus: 2, hedy: 3 });
    expect(new Set(next.values()).size).toBe(next.size);
  });

  it("never hands out a place past the most series drawn at once", () => {
    let held = new Map<string, number>();
    for (const keys of [["a", "b", "c"], ["c"], ["c", "d", "e"], ["e", "f", "a"], ["b"], ["x", "y", "z"]]) {
      held = keepSlots(held, keys);
      expect(Math.max(...held.values())).toBeLessThan(3);
    }
  });
});
