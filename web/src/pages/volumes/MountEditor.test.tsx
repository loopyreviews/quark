import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Volume } from "../../api/resource-types.ts";
import type { Resource } from "../../lib/resource.ts";
import type { WorkName } from "../secrets/usedBy.tsx";
import { MountEditor, lanesOf } from "./MountEditor.tsx";
import { freshMount, mountOf, type Mount } from "./mounts.ts";

// Names for what mounts a volume come from lists this test has no server for.
vi.mock("../../api/endpoints.ts", () => ({ listJobs: vi.fn(() => Promise.reject(new Error("no server"))) }));
vi.mock("../../api/resource-endpoints.ts", () => ({
  listServicesBy: vi.fn(() => Promise.reject(new Error("no server"))),
  listControls: vi.fn(() => Promise.reject(new Error("no server"))),
}));

afterEach(cleanup);

const vol = (name: string, size: string, node?: string, used_by?: string[]): Volume => ({ name, owner: "ada", size, node, created_at: "2026-11-02T09:00:00Z", used_by });
const DATASETS = vol("datasets", "500Gi", "gpu-a");
const CACHE = vol("tokenizer-cache", "60Gi", "gpu-a");
const SCRATCH = vol("scratch", "20Gi", "cpu-3", ["s-1"]);
const LOGS = vol("run-logs", "8Gi", "cpu-3");
const CHECKPOINTS = vol("checkpoints", "200Gi");
const VOLUMES = [SCRATCH, CHECKPOINTS, CACHE, DATASETS, LOGS];

const NAMES = new Map<string, WorkName>([["s-1", { name: "notebook", kind: "service" }]]);

describe("lanesOf", () => {
  it("makes a lane per node by name, then what is not placed, largest block first", () => {
    const lanes = lanesOf(VOLUMES, [], NAMES);
    expect(lanes.map((l) => l.label)).toEqual(["cpu-3", "gpu-a", "Not placed"]);
    expect(lanes.map((l) => l.blocks.map((b) => b.key))).toEqual([["scratch", "run-logs"], ["datasets", "tokenizer-cache"], ["checkpoints"]]);
    expect(lanes[1].blocks[0]).toMatchObject({ label: "datasets", figure: "500 GiB", weight: 500, selected: false, off: undefined, hint: undefined });
  });

  it("says what mounts each volume, with a count until the names arrive", () => {
    const hint = (names: Map<string, WorkName> | null) => lanesOf(VOLUMES, [], names)[0].blocks.map((b) => b.hint);
    expect(hint(NAMES)).toEqual(["Mounted by notebook", undefined]);
    expect(hint(null)[0]).toBe("Mounted by 1 workload");
  });

  it("holds the blocks of other nodes once a placed volume is mounted", () => {
    const lanes = lanesOf(VOLUMES, [mountOf(SCRATCH)], NAMES);
    const [cpu, gpu, unplaced] = lanes.map((l) => l.blocks);
    expect(cpu.map((b) => [b.selected, b.off])).toEqual([
      [true, undefined],
      [false, undefined],
    ]);
    expect(gpu.map((b) => b.off)).toEqual(["It lives on gpu-a. This job runs on cpu-3.", "It lives on gpu-a. This job runs on cpu-3."]);
    // A volume no node holds yet goes wherever the job runs.
    expect(unplaced[0].off).toBeUndefined();
  });

  it("puts the volumes this job would make in a lane of their own", () => {
    const named = { ...freshMount(), name: " ablation-out ", size: "50Gi" };
    const blank = freshMount();
    const made = lanesOf(VOLUMES, [named, blank], NAMES).at(-1)!;
    expect(made.label).toBe("New");
    expect(made.blocks).toEqual([
      { key: named.id, label: "ablation-out", figure: "50 GiB", weight: 50, selected: true },
      { key: blank.id, label: "Unnamed", figure: undefined, weight: 0, selected: true },
    ]);
    expect(lanesOf([], [], NAMES)).toEqual([]);
  });
});

function Editor({ volumes, error = null, reveal = false, onMounts }: { volumes: Volume[] | null; error?: unknown; reveal?: boolean; onMounts?: (m: Mount[]) => void }) {
  const [mounts, setMounts] = useState<Mount[]>([]);
  const resource: Resource<Volume[]> = { data: volumes, error, loading: !volumes && !error, reload: async () => undefined, set: () => undefined };
  return (
    <MountEditor
      mounts={mounts}
      onChange={(next) => {
        setMounts(next);
        onMounts?.(next);
      }}
      volumes={resource}
      reveal={reveal}
    />
  );
}

const block = (name: string | RegExp) => screen.getByRole("button", { name });
const field = (label: string) => screen.getByLabelText(label) as HTMLInputElement;

describe("MountEditor", () => {
  it("mounts a volume when its block is pressed, and lets it go when pressed again", () => {
    render(<Editor volumes={VOLUMES} />);
    expect(screen.queryByRole("list", { name: "Mounts" })).toBeNull();

    fireEvent.click(block("scratch, 20 GiB"));
    expect(block("scratch, 20 GiB").getAttribute("aria-pressed")).toBe("true");
    expect(field("Path for scratch").value).toBe("/mnt/scratch");
    expect(screen.getByText("It runs on cpu-3, where scratch lives.")).toBeTruthy();
    // Its data is on cpu-3, so what lives on gpu-a can't come along.
    expect(block("datasets, 500 GiB").getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(block("datasets, 500 GiB"));
    expect(screen.queryByLabelText("Path for datasets")).toBeNull();

    fireEvent.click(block("scratch, 20 GiB"));
    expect(screen.queryByLabelText("Path for scratch")).toBeNull();
    expect(block("datasets, 500 GiB").hasAttribute("aria-disabled")).toBe(false);
  });

  it("takes the row away with its remove button, and keeps the rest", () => {
    const onMounts = vi.fn();
    render(<Editor volumes={VOLUMES} onMounts={onMounts} />);
    fireEvent.click(block("scratch, 20 GiB"));
    fireEvent.click(block("run-logs, 8 GiB"));
    fireEvent.click(screen.getByRole("switch", { name: "Read only for run-logs" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove scratch" }));
    expect(onMounts.mock.lastCall![0]).toMatchObject([{ name: "run-logs", path: "/mnt/run-logs", read_only: true, fresh: false }]);
    expect(block("scratch, 20 GiB").getAttribute("aria-pressed")).toBe("false");
  });

  it("starts a new volume empty and quiet, then says what a field left empty needs", () => {
    render(<Editor volumes={VOLUMES} />);
    fireEvent.click(screen.getByRole("button", { name: "New volume" }));
    expect(document.activeElement).toBe(field("Volume name"));
    expect(block("Unnamed").getAttribute("aria-pressed")).toBe("true");
    expect(screen.queryByText("Name the volume.")).toBeNull();
    expect(screen.queryByText("Give a size, like 20Gi.")).toBeNull();

    // On to the next field of the row: only the one that was left speaks.
    fireEvent.blur(field("Volume name"), { relatedTarget: field("Size") });
    expect(screen.getByText("Name the volume.")).toBeTruthy();
    expect(screen.queryByText("Give a size, like 20Gi.")).toBeNull();

    // A wrong value speaks as it is typed, under its own field.
    fireEvent.change(field("Size"), { target: { value: "50" } });
    expect(screen.getByText("Write a size like 20Gi.")).toBeTruthy();
    fireEvent.change(field("Volume name"), { target: { value: "run-logs" } });
    expect(screen.getByText("You already have a volume called run-logs. Pick its block instead.")).toBeTruthy();

    fireEvent.change(field("Volume name"), { target: { value: "ablation-out" } });
    fireEvent.change(field("Size"), { target: { value: "50Gi" } });
    fireEvent.change(field("Path for ablation-out"), { target: { value: "/out" } });
    expect(block("ablation-out, 50 GiB")).toBeTruthy();
    expect(document.querySelector(".error-line, .field-error")).toBeNull();
  });

  it("says everything a row still needs once the row is left", () => {
    render(<Editor volumes={VOLUMES} />);
    fireEvent.click(screen.getByRole("button", { name: "New volume" }));
    fireEvent.change(field("Volume name"), { target: { value: "ablation-out" } });
    fireEvent.blur(field("Volume name"), { relatedTarget: block("scratch, 20 GiB") });
    expect(screen.queryByText("Name the volume.")).toBeNull();
    expect(screen.getByText("Give a size, like 20Gi.")).toBeTruthy();
    expect(screen.getByText("Say where it mounts, like /data.")).toBeTruthy();
  });

  it("says everything that is missing once the step was asked to be left", () => {
    render(<Editor volumes={VOLUMES} reveal />);
    fireEvent.click(screen.getByRole("button", { name: "New volume" }));
    expect(screen.getByText("Name the volume.")).toBeTruthy();
    expect(screen.getByText("Give a size, like 20Gi.")).toBeTruthy();
    expect(screen.getByText("Say where it mounts, like /data.")).toBeTruthy();
  });

  it("stands in for the map while there is nothing to draw", () => {
    const { rerender } = render(<Editor volumes={[]} />);
    expect(screen.getByText("No volumes yet")).toBeTruthy();
    // A new volume can still be made, and then the map has its block.
    fireEvent.click(screen.getByRole("button", { name: "New volume" }));
    expect(screen.queryByText("No volumes yet")).toBeNull();
    expect(block("Unnamed")).toBeTruthy();

    rerender(<Editor volumes={null} error={new Error("The list did not load.")} />);
    expect(screen.getByRole("button", { name: /again|retry/i })).toBeTruthy();
  });
});
