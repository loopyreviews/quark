import { describe, expect, it } from "vitest";
import type { Dashboard } from "../../api/types.ts";
import { blankChart, draftOf, draftProblems, emptyDraft, slug, specOf } from "./spec.ts";

const BUILTIN: Dashboard = {
  id: "j-7f3k2a",
  owner: "platform",
  builtin: true,
  url: "",
  embed_path: "",
  created_at: "",
  updated_at: "",
  spec: { name: "job-j-7f3k2a", title: "Job j-7f3k2a", target: { job: "j-7f3k2a" }, charts: [{ title: "CPU", query: 'cpu{quark_id="$job"}', unit: "cores" }] },
};

describe("draft", () => {
  it("copies a built-in under a new name", () => {
    const d = draftOf(BUILTIN, true);
    expect(d.name).toBe("job-j-7f3k2a-copy");
    expect(d.title).toBe("Job j-7f3k2a (copy)");
    expect(d.targetKind).toBe("job");
    expect(d.target).toBe("j-7f3k2a");
    expect(draftProblems(d)).toEqual({});
  });

  it("makes names the server takes", () => {
    expect(slug("My GPU board!")).toBe("my-gpu-board");
    expect(slug("---")).toBe("dashboard");
    expect(slug("x".repeat(60))).toHaveLength(40);
  });

  it("sends a clean spec", () => {
    const d = { ...emptyDraft(), name: " evals ", title: " ", targetKind: "pipeline" as const, target: "nightly", charts: [{ ...blankChart("up"), title: " Up ", legend: " " }] };
    expect(specOf(d)).toEqual({
      name: "evals",
      title: undefined,
      target: { pipeline: "nightly" },
      charts: [{ title: "Up", query: "up", kind: "timeseries", unit: "short", legend: undefined, width: 12 }],
    });
  });
});

describe("draftProblems", () => {
  it("names each wrong field by the server's path", () => {
    const d = { ...emptyDraft(), name: "Bad Name", charts: [blankChart(), { ...blankChart("up"), title: "ok", width: 30 }] };
    const p = draftProblems(d);
    expect(Object.keys(p).sort()).toEqual(["charts[0].query", "charts[0].title", "charts[1].width", "name"]);
  });

  it("asks for a target a query needs", () => {
    const d = { ...emptyDraft('loss{quark_id="$job"}'), name: "train", charts: [{ ...blankChart('loss{quark_id="$job"}'), title: "Loss" }] };
    expect(draftProblems(d)["charts[0].query"]).toMatch(/needs a job/);
    expect(draftProblems({ ...d, targetKind: "job", target: "" }).target).toBe("Enter the job, or choose no target.");
    expect(draftProblems({ ...d, targetKind: "job", target: "train" })).toEqual({});
  });

  it("wants at least one chart and a name", () => {
    expect(draftProblems({ ...emptyDraft(), charts: [] })).toMatchObject({ name: "Name the dashboard.", charts: "A dashboard needs at least one chart." });
  });
});
