import * as YAML from "yaml";
import { describe, expect, it } from "vitest";
import { parseWith, readablePath, splitPath } from "./manifest.ts";

const text = `pipeline: moons
jobs:
  - name: prepare
    image: ada/moons:1
    resources: { cpu: "1", memory: 1Gi }
  - name: train
    image: ada/moons:1
    after: [prepare]
    resources:
      cpu: "64"
      memory: 2Gi
services:
  - name: status
    image: ada/status:1
    port: 8080
    resources: { cpu: 500m, memory: 256Mi }
    expose:
      public: true
      access: { mode: password, secret: nope }
`;

describe("splitPath", () => {
  it("splits fields and indexes", () => {
    expect(splitPath("jobs[1].resources.cpu")).toEqual(["jobs", 1, "resources", "cpu"]);
    expect(splitPath("")).toEqual([]);
    expect(splitPath("pipeline")).toEqual(["pipeline"]);
  });
});

describe("parseWith", () => {
  it("reads YAML and finds the line of each path", () => {
    const r = parseWith(YAML, text);
    if (!r.ok) {
      throw new Error(r.error);
    }
    expect(r.value.manifest.pipeline).toBe("moons");
    expect(r.value.manifest.jobs?.[1].after).toEqual(["prepare"]);
    expect(r.value.lineOf("jobs[1].resources.cpu")).toBe(10);
    expect(r.value.lineOf("jobs[1]")).toBe(6);
    expect(r.value.lineOf("services[0].expose.access.secret")).toBe(19);
    // A field that isn't written points at the nearest parent that is.
    expect(r.value.lineOf("services[0].replicas")).toBe(13);
    expect(r.value.lineOf("")).toBeNull();
  });
  it("reads JSON too", () => {
    const r = parseWith(YAML, '{"pipeline":"p","jobs":[]}');
    expect(r.ok && r.value.manifest.pipeline).toBe("p");
  });
  it("says where the syntax breaks", () => {
    const r = parseWith(YAML, "pipeline: p\njobs:\n  - name: a\n   image: b\n");
    expect(r.ok).toBe(false);
    expect(!r.ok && r.line).toBeGreaterThanOrEqual(3);
  });
  it("refuses what isn't a map", () => {
    expect(parseWith(YAML, "- a\n- b").ok).toBe(false);
    expect(parseWith(YAML, "  ").ok).toBe(false);
  });
});

describe("readablePath", () => {
  it("names the job a path is about", () => {
    expect(readablePath("jobs[1].resources.cpu", { jobs: [{ name: "a" }, { name: "train" }] } as never)).toBe("train · resources.cpu");
    expect(readablePath("", {})).toBe("");
  });
});
