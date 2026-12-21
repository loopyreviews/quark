import { describe, expect, it } from "vitest";
import type { Job } from "../api/types.ts";
import { stageDot, stagesOf } from "./pipeline.ts";

const job = (id: string, after: string[] = [], state: Job["state"] = "succeeded", at = "2026-01-01T00:00:00Z"): Job =>
  ({ id, spec: { name: id, resources: { cpu: "1", memory: "1Gi" }, after }, state, submitted_at: at }) as unknown as Job;

describe("stagesOf", () => {
  it("orders a chain", () => {
    const s = stagesOf([job("c", ["b"]), job("a"), job("b", ["a"])]);
    expect(s.map((x) => x.map((j) => j.id))).toEqual([["a"], ["b"], ["c"]]);
  });
  it("puts parallel jobs in one stage and waits for the slowest branch", () => {
    const s = stagesOf([job("r1"), job("r2"), job("prep"), job("r3", ["prep"]), job("sum", ["r1", "r2", "r3"])]);
    expect(s.map((x) => x.map((j) => j.id))).toEqual([["prep", "r1", "r2"], ["r3"], ["sum"]]);
  });
  it("ignores ids outside the pipeline and survives a cycle", () => {
    expect(stagesOf([job("a", ["j-elsewhere"])]).length).toBe(1);
    expect(stagesOf([job("a", ["b"]), job("b", ["a"])]).flat().length).toBe(2);
  });
});

describe("stageDot", () => {
  it("shows the worst state", () => {
    expect(stageDot([job("a"), job("b", [], "failed")])).toBe("var(--err-dot)");
    expect(stageDot([job("a"), job("b", [], "running")])).toBe("var(--info-dot)");
    expect(stageDot([job("a")])).toBe("var(--ok-dot)");
    expect(stageDot([job("a", [], "cancelled")])).toBe("var(--ink-faint)");
  });
});
