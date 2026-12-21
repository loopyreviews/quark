import { describe, expect, it } from "vitest";
import { segments } from "./charts.tsx";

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
