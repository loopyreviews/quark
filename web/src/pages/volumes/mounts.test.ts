import { describe, expect, it } from "vitest";
import type { Volume } from "../../api/resource-types.ts";
import { firstProblem, freshMount, homeNode, mountOf, mountProblems, nodeConflict, toVolumeMounts, type Mount } from "./mounts.ts";

const vol = (name: string, size: string, node?: string): Volume => ({ name, owner: "ada", size, node, created_at: "2026-11-02T09:00:00Z" });
const DATASETS = vol("datasets", "500Gi", "gpu-a");
const SCRATCH = vol("scratch", "20Gi", "cpu-3");
const LOGS = vol("run-logs", "8Gi", "cpu-3");
const CHECKPOINTS = vol("checkpoints", "200Gi");
const VOLUMES = [DATASETS, SCRATCH, LOGS, CHECKPOINTS];

const fresh = (over: Partial<Mount>): Mount => ({ ...freshMount(), ...over });

describe("mountProblems", () => {
  it("mounts a volume the person has under /mnt, with nothing wrong", () => {
    const m = mountOf(SCRATCH);
    expect(m).toMatchObject({ name: "scratch", path: "/mnt/scratch", read_only: false, fresh: false });
    expect(mountProblems([m], VOLUMES)).toEqual([{}]);
  });

  it("lets an empty new row wait, and speaks at once about a wrong value", () => {
    const [empty] = mountProblems([freshMount()], VOLUMES);
    expect(empty.name).toEqual({ error: "Name the volume.", missing: true });
    expect(empty.size).toEqual({ error: "Give a size, like 20Gi.", missing: true });
    expect(empty.path).toEqual({ error: "Say where it mounts, like /data.", missing: true });

    const [bad] = mountProblems([fresh({ name: "Bad Name", size: "50", path: "data" })], VOLUMES);
    expect(bad.name).toEqual({ error: "Name may only contain lowercase letters, digits and hyphens.", missing: false });
    expect(bad.size).toEqual({ error: "Write a size like 20Gi.", missing: false });
    expect(bad.path?.missing).toBe(false);
  });

  it("holds a path to the server's rule: absolute, not the root, no ..", () => {
    const path = (p: string) => mountProblems([{ ...mountOf(SCRATCH), path: p }], VOLUMES)[0].path?.error ?? null;
    const rule = 'A volume path must be absolute, not the root, and without "..".';
    expect(path("data")).toBe(rule);
    expect(path("/")).toBe(rule);
    expect(path("//")).toBe(rule);
    expect(path("/data/../etc")).toBe(rule);
    expect(path("/data/..hidden")).toBeNull();
    expect(path(" /data/ ")).toBeNull();
  });

  it("refuses a path or a volume twice, trailing slashes aside", () => {
    const a = mountOf(SCRATCH);
    const b = { ...mountOf(LOGS), path: "/mnt/scratch/" };
    const [first, second] = mountProblems([a, b], VOLUMES);
    expect(first).toEqual({});
    expect(second.path?.error).toBe("/mnt/scratch/ is mounted more than once.");

    const twice = mountProblems([fresh({ name: "out", size: "1Gi", path: "/a" }), fresh({ name: "out", size: "1Gi", path: "/b" })], VOLUMES);
    expect(twice[0]).toEqual({});
    expect(twice[1].name?.error).toBe("The volume out is mounted more than once.");
  });

  it("sends a new volume that is already there to its block, and needs a size above zero", () => {
    const [p] = mountProblems([fresh({ name: "run-logs", size: "0Gi", path: "/logs" })], VOLUMES);
    expect(p.name?.error).toBe("You already have a volume called run-logs. Pick its block instead.");
    expect(p.size).toEqual({ error: "Give a size above zero.", missing: false });
  });

  it("says when a mounted volume has gone, and nothing about names while the list is unknown", () => {
    const gone = mountOf(vol("old-data", "10Gi", "cpu-1"));
    expect(mountProblems([gone], VOLUMES)[0].name?.error).toBe("The volume old-data no longer exists.");
    expect(mountProblems([gone, fresh({ name: "scratch", size: "1Gi", path: "/s" })], null)).toEqual([{}, {}]);
  });

  it("names the first problem among the rows", () => {
    expect(firstProblem(mountProblems([mountOf(SCRATCH)], VOLUMES))).toBeNull();
    expect(firstProblem(mountProblems([mountOf(SCRATCH), fresh({ name: "out", size: "", path: "/" })], VOLUMES))).toBe("Give a size, like 20Gi.");
  });
});

describe("the node a job's volumes hold it to", () => {
  it("is the node of the first placed volume mounted", () => {
    expect(homeNode([], VOLUMES)).toBeNull();
    expect(homeNode([mountOf(CHECKPOINTS), fresh({ name: "out" })], VOLUMES)).toBeNull();
    expect(homeNode([mountOf(CHECKPOINTS), mountOf(LOGS), mountOf(SCRATCH)], VOLUMES)).toEqual({ node: "cpu-3", volume: "run-logs" });
    expect(homeNode([mountOf(SCRATCH)], null)).toBeNull();
  });

  it("refuses volumes that live on two nodes", () => {
    expect(nodeConflict([], VOLUMES)).toBeNull();
    expect(nodeConflict([mountOf(SCRATCH), mountOf(LOGS), mountOf(CHECKPOINTS)], VOLUMES)).toBeNull();
    expect(nodeConflict([mountOf(SCRATCH), mountOf(DATASETS)], VOLUMES)).toBe("scratch lives on cpu-3 and datasets on gpu-a. A job runs on one node, so it can't mount both.");
  });
});

describe("toVolumeMounts", () => {
  it("sends a size only with a volume to be made, and read_only only when set", () => {
    const made = fresh({ name: " ablation-out ", size: " 50Gi ", path: " /out " });
    const read = { ...mountOf(DATASETS), path: "/data", read_only: true };
    expect(toVolumeMounts([read, made])).toEqual([
      { name: "datasets", path: "/data", read_only: true },
      { name: "ablation-out", path: "/out", size: "50Gi" },
    ]);
  });
});
