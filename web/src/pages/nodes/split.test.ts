import { describe, expect, it } from "vitest";
import type { Node, Resources } from "../../api/types.ts";
import { FORMAT, clusterSplits, nodeSplits, splitOf } from "./split.ts";

const res = (cpu: string, memory: string, gpu = 0): Resources => ({ cpu, memory, gpu });

function node(over: Partial<Node> = {}): Node {
  return {
    name: "cpu-1",
    ready: true,
    schedulable: true,
    pool: "default",
    runtimes: [],
    capacity: res("32", "128Gi"),
    allocatable: res("30", "120Gi"),
    reserve: res("2", "8Gi"),
    other: res("4", "8Gi"),
    allocated: res("8", "32Gi"),
    free: res("16", "72Gi"),
    capacity_rate: 50,
    rate: 8,
    workloads: 1,
    first_seen_at: "2026-12-01T00:00:00Z",
    last_seen_at: "2026-12-21T00:00:00Z",
    ...over,
  } as Node;
}

describe("splitOf", () => {
  it("reads the four parts of one resource", () => {
    const s = splitOf("cpu", node());
    expect([s.total, s.allocated, s.reserve, s.other, s.free]).toEqual([30, 8, 2, 4, 16]);
  });

  it("works out what is free when the server leaves it out, never below zero", () => {
    const over = { allocatable: res("4", "8Gi"), allocated: res("3", "8Gi"), reserve: res("1", "1Gi"), other: res("1", "1Gi") };
    expect(splitOf("cpu", over).free).toBe(0);
    expect(splitOf("memory", { ...over, allocated: res("1", "2Gi") }).free).toBe(4);
  });

  it("reads millicores and memory units", () => {
    const s = splitOf("cpu", { ...node(), allocated: res("1500m", "512Mi") });
    expect(s.allocated).toBe(1.5);
    expect(splitOf("memory", { ...node(), allocated: res("1", "512Mi") }).allocated).toBe(0.5);
  });
});

describe("nodeSplits", () => {
  it("shows GPUs only on a node that has some", () => {
    expect(nodeSplits(node()).map((s) => s.key)).toEqual(["cpu", "memory"]);
    expect(nodeSplits(node({ allocatable: res("30", "120Gi", 8) })).map((s) => s.key)).toEqual(["cpu", "memory", "gpu"]);
  });

  it("carries live use when the cluster reports it", () => {
    const [cpu, memory] = nodeSplits(node({ usage: { cpu: "2500m", memory: "4Gi" } as Node["usage"] }));
    expect(cpu.live).toBe(2.5);
    expect(memory.live).toBe(4);
    expect(nodeSplits(node())[0].live).toBeNull();
  });
});

describe("clusterSplits", () => {
  it("sums ready nodes and leaves out the rest", () => {
    const [cpu] = clusterSplits([node(), node({ name: "cpu-2" }), node({ name: "cpu-3", ready: false })]);
    expect(cpu.total).toBe(60);
    expect(cpu.free).toBe(32);
  });

  it("has live use only when every ready node reports it", () => {
    const u = { cpu: "1", memory: "1Gi" } as Node["usage"];
    expect(clusterSplits([node({ usage: u }), node({ usage: u })])[0].live).toBe(2);
    expect(clusterSplits([node({ usage: u }), node()])[0].live).toBeNull();
  });
});

describe("FORMAT", () => {
  it("names amounts the way the page reads them", () => {
    expect(FORMAT.cpu(1)).toBe("1 core");
    expect(FORMAT.cpu(1.25)).toBe("1.3 cores");
    expect(FORMAT.memory(0.5)).toBe("512 MiB");
    expect(FORMAT.memory(1536)).toBe("1.5 TiB");
    expect(FORMAT.memory(376)).toBe("376 GiB");
    expect(FORMAT.gpu(1)).toBe("1 GPU");
  });
});
