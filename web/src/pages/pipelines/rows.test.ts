import { describe, expect, it } from "vitest";
import type { Pipeline } from "../../api/resource-types.ts";
import type { Job, Service } from "../../api/types.ts";
import { pipelineRows } from "./rows.ts";

const T = Date.parse("2026-12-20T12:00:00Z");
const iso = (minutes: number) => new Date(T + minutes * 60_000).toISOString();

const job = (name: string, state: Job["state"], times: { sub: number; start?: number; end?: number }, after: string[] = []) =>
  ({
    id: `j-${name}`,
    owner: "ada",
    spec: { name, after },
    state,
    cu: { rate: 1, used: 0.5, reserved: 0 },
    submitted_at: iso(times.sub),
    started_at: times.start === undefined ? undefined : iso(times.start),
    finished_at: times.end === undefined ? undefined : iso(times.end),
  }) as unknown as Job;

const service = (name: string, state: Service["state"], created: number, updated: number, expires?: number) =>
  ({
    id: `s-${name}`,
    owner: "ada",
    spec: { name },
    state,
    cu: { rate: 0.25, used: 2, reserved: 0 },
    created_at: iso(created),
    updated_at: iso(updated),
    expires_at: expires === undefined ? undefined : iso(expires),
  }) as unknown as Service;

const pipeline = (over: Partial<Pipeline>): Pipeline => ({
  name: "moons",
  owner: "ada",
  state: "running",
  jobs: [],
  services: [],
  dashboards: [],
  controls: [],
  cu: { rate: 1, used: 12.5, reserved: 0 },
  created_at: iso(0),
  ...over,
});

describe("pipelineRows", () => {
  it("lists the pipeline, its jobs in stage order, then its services", () => {
    const rows = pipelineRows(
      pipeline({
        // Given out of order: evaluate waits on train, which waits on prepare.
        jobs: [job("evaluate", "queued", { sub: 0 }, ["j-train"]), job("train", "running", { sub: 0, start: 4 }, ["j-prepare"]), job("prepare", "succeeded", { sub: 0, start: 1, end: 3 })],
        services: [service("moons-status", "running", 2, 2)],
      }),
    );
    expect(rows.map((r) => r.name)).toEqual(["Pipeline", "prepare", "train", "evaluate", "moons-status"]);
    expect(rows.map((r) => r.href)).toEqual([undefined, "/jobs/j-prepare", "/jobs/j-train", "/jobs/j-evaluate", "/services/s-moons-status"]);
  });

  it("runs the pipeline's own bar to the present while it runs, in ink", () => {
    const [whole] = pipelineRows(pipeline({ jobs: [job("train", "running", { sub: 0, start: 4 })] }));
    expect(whole).toMatchObject({ tone: "live", start: T, end: undefined, state: "Running", amount: "12.5 CU" });
  });

  it("ends the pipeline's bar when its last job ended", () => {
    const [whole] = pipelineRows(pipeline({ state: "failed", jobs: [job("extract", "succeeded", { sub: 0, start: 1, end: 40 }), job("transform", "failed", { sub: 0, start: 41, end: 60 })] }));
    expect(whole).toMatchObject({ tone: "err", start: T, end: T + 60 * 60_000, state: "Failed" });
  });

  it("makes a pipeline of services only the moment it was applied", () => {
    const [whole, svc] = pipelineRows(pipeline({ state: "succeeded", services: [service("storefront", "running", 0, 0)] }));
    expect(whole).toMatchObject({ start: T, end: T });
    expect(svc.name).toBe("storefront");
  });

  it("gives a job its wait, its run and a colour for how it ended", () => {
    const rows = pipelineRows(
      pipeline({
        jobs: [
          job("done", "succeeded", { sub: 0, start: 1, end: 3 }),
          job("broke", "failed", { sub: 0, start: 1, end: 2 }),
          job("slow", "timed_out", { sub: 0, start: 1, end: 9 }),
          job("stopped", "cancelled", { sub: 0, start: 1, end: 2 }),
          job("going", "running", { sub: 0, start: 2 }),
          job("waiting", "queued", { sub: 0 }),
        ],
      }),
    ).slice(1);
    expect(Object.fromEntries(rows.map((r) => [r.name, r.tone]))).toEqual({ done: "ok", broke: "err", slow: "err", stopped: "idle", going: "live", waiting: "wait" });
    const done = rows.find((r) => r.name === "done")!;
    expect(done).toMatchObject({ queued: T, start: T + 60_000, end: T + 180_000, state: "Succeeded", amount: "0.5 CU" });
    const going = rows.find((r) => r.name === "going")!;
    expect(going.end).toBeUndefined();
    const waiting = rows.find((r) => r.name === "waiting")!;
    expect(waiting).toMatchObject({ queued: T, start: undefined, end: undefined, state: "Queued", amount: undefined });
  });

  it("ends a job that never started where it was cancelled, with no run", () => {
    const load = pipelineRows(pipeline({ state: "failed", jobs: [job("load", "cancelled", { sub: 0, end: 60 })] }))[1];
    expect(load).toMatchObject({ queued: T, start: undefined, end: T + 60 * 60_000, tone: "idle", state: "Cancelled" });
  });

  it("runs a service to the present while it is up, and to when it stopped or expired", () => {
    const rows = pipelineRows(
      pipeline({
        services: [
          service("up", "running", 0, 1),
          service("rolling", "deploying", 0, 1),
          service("shaky", "degraded", 0, 1),
          service("halted", "stopped", 0, 30),
          service("lapsed", "expired", 0, 50, 45),
          service("broken", "failed", 0, 10),
        ],
      }),
    ).slice(1);
    expect(Object.fromEntries(rows.map((r) => [r.name, r.tone]))).toEqual({ up: "ok", rolling: "live", shaky: "wait", halted: "idle", lapsed: "idle", broken: "err" });
    expect(Object.fromEntries(rows.map((r) => [r.name, r.end === undefined ? "now" : (r.end - T) / 60_000]))).toEqual({ up: "now", rolling: "now", shaky: "now", halted: 30, lapsed: 45, broken: 10 });
    expect(rows.every((r) => r.verb === "up" && r.queued === undefined && r.start === T)).toBe(true);
  });
});
