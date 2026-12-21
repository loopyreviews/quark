import { describe, expect, it } from "vitest";
import { retentionLine, toRetention, toValues } from "./retention.ts";

describe("retention form", () => {
  it("starts from the platform default", () => {
    expect(toValues(undefined)).toEqual({ keep_last: "10", keep_within: "14d", keep_tags: "latest", untagged_after: "1d" });
  });
  it("round-trips a rule", () => {
    const r = toRetention({ keep_last: "5", keep_within: "7d", keep_tags: "latest, v*", untagged_after: "2h" });
    expect(r).toEqual({ ok: true, value: { keep_last: 5, keep_within: 7 * 86400, keep_tags: ["latest", "v*"], untagged_after: 7200 } });
    expect(toValues(r.ok ? r.value : undefined)).toEqual({ keep_last: "5", keep_within: "7d", keep_tags: "latest, v*", untagged_after: "2h" });
  });
  it("switches a rule off when its field is empty", () => {
    expect(toRetention({ keep_last: "", keep_within: "", keep_tags: "", untagged_after: "" })).toEqual({ ok: true, value: { untagged_after: 86400 } });
  });
  it("says what is wrong with each field", () => {
    const r = toRetention({ keep_last: "-1", keep_within: "soon", keep_tags: "a b", untagged_after: "5m" });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(Object.keys(r.errors).sort()).toEqual(["keep_last", "keep_tags", "keep_within", "untagged_after"]);
    }
  });
  it("reads as a sentence", () => {
    expect(retentionLine(undefined)).toBe("Keeps the newest 10, those pushed or pulled in the last 14d, latest, and any tag in use. Untagged images go after 1d.");
    expect(retentionLine({ untagged_after: 3600 })).toBe("Keeps only tags in use. Untagged images go after 1h.");
  });
});
