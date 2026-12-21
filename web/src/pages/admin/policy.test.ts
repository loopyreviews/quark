import { describe, expect, it } from "vitest";
import type { Policy } from "../../api/types.ts";
import { POLICY_FIELDS, effective, fieldLabel, fieldText, originOf, overrideCount, parseField, resetOverride, setOverride } from "./policy.ts";

const MEMBER: Policy = {
  submit_jobs: true,
  max_priority: "high",
  preempt: false,
  native_runtime: false,
  create_services: true,
  persistent_services: false,
  public_services: false,
  push_images: true,
  manage_dashboards: true,
  own_integrations: false,
  max_cpu: "32",
  max_memory: "128Gi",
  max_gpu: 4,
  max_workers: 8,
  max_replicas: 4,
  max_runtime: 86_400,
  max_temporary_ttl: 86_400,
  max_running_jobs: 4,
  max_queued_jobs: 20,
  max_services: 5,
  pools: null,
  cu_weekly: 500,
  cu_monthly: 1500,
  registry_quota: "20Gi",
};

describe("the field list", () => {
  it("covers every field of a policy once", () => {
    const keys = POLICY_FIELDS.map((f) => f.key).sort();
    expect(keys).toEqual(Object.keys(MEMBER).sort());
  });

  it("allows null exactly where the server does", () => {
    expect(POLICY_FIELDS.filter((f) => f.nullable).map((f) => f.key).sort()).toEqual(["cu_monthly", "cu_weekly", "pools", "registry_quota"]);
  });
});

describe("parseField", () => {
  it("normalises quantities as the server writes them", () => {
    expect(parseField("cpu", "1.5")).toEqual({ ok: true, value: "1500m" });
    expect(parseField("cpu", "4")).toEqual({ ok: true, value: "4" });
    expect(parseField("memory", "2048Mi")).toEqual({ ok: true, value: "2Gi" });
    expect(parseField("duration", "1h30m")).toEqual({ ok: true, value: 5400 });
    expect(parseField("cu", "12.5")).toEqual({ ok: true, value: 12.5 });
    expect(parseField("pools", "gpu, cpu gpu")).toEqual({ ok: true, value: ["gpu", "cpu"] });
    expect(parseField("pools", "")).toEqual({ ok: true, value: [] });
  });

  it("refuses what the server refuses", () => {
    expect(parseField("cpu", "lots").ok).toBe(false);
    expect(parseField("count", "-1")).toEqual({ ok: false, error: "Use a whole number, 0 or more." });
    expect(parseField("count", "2.5").ok).toBe(false);
    expect(parseField("count", "5000000000").ok).toBe(false);
    expect(parseField("cu", "-3").ok).toBe(false);
    expect(parseField("cu", "").ok).toBe(false);
    expect(parseField("pools", "GPU").ok).toBe(false);
    expect(parseField("duration", "soon").ok).toBe(false);
  });

  it("writes values back as they are typed and read", () => {
    expect(fieldText("duration", 90_000)).toBe("1d1h");
    expect(fieldText("pools", ["a", "b"])).toBe("a, b");
    expect(fieldText("cu", null)).toBe("");
    expect(fieldLabel("cu", null)).toBe("No limit");
    expect(fieldLabel("pools", null)).toBe("Every pool");
    expect(fieldLabel("cu", 300)).toBe("300 CU");
  });
});

describe("overrides", () => {
  it("tells the role's value from the person's own", () => {
    expect(originOf(undefined, "max_gpu")).toBe("role");
    expect(originOf({ max_gpu: 2 }, "max_gpu")).toBe("own");
    // An explicit null is an override: no limit, whatever the role says.
    expect(originOf({ cu_weekly: null }, "cu_weekly")).toBe("own");
  });

  it("sets, drops when equal to the role, and resets", () => {
    let o = setOverride(undefined, "max_gpu", 2, MEMBER);
    expect(o).toEqual({ max_gpu: 2 });
    o = setOverride(o, "cu_weekly", null, MEMBER);
    expect(o).toEqual({ max_gpu: 2, cu_weekly: null });
    o = setOverride(o, "max_gpu", 4, MEMBER);
    expect(o).toEqual({ cu_weekly: null });
    expect(resetOverride(o, "cu_weekly")).toEqual({});
    expect(overrideCount({ a: 1 } as never)).toBe(1);
  });

  it("layers overrides on the role", () => {
    const p = effective(MEMBER, { max_gpu: 2, pools: ["cpu"] });
    expect(p.max_gpu).toBe(2);
    expect(p.pools).toEqual(["cpu"]);
    expect(p.max_cpu).toBe("32");
  });
});
