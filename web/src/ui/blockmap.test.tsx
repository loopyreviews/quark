import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BLOCK_GAP, BLOCK_MIN, BlockMap, blockScale, blockWidth, type MapLane } from "./blockmap.tsx";

afterEach(cleanup);

describe("blockScale", () => {
  it("lets the largest block fill its lane when it stands alone", () => {
    expect(blockScale([[500]], 1000)).toBe(2);
    expect(blockScale([[500], [20], [8]], 1000)).toBe(2);
  });

  it("is one scale for every lane, set by the lane that fills first", () => {
    // 500 and 60 both scale: 560 units and one gap fill the lane.
    const both = blockScale([[1], [500, 60], [20, 8]], 1000);
    expect(both).toBeCloseTo((1000 - BLOCK_GAP) / 560, 3);
    expect(blockWidth(500, both) + blockWidth(60, both) + BLOCK_GAP).toBeLessThanOrEqual(1000);
    // 8 would be thinner than a block may be, so it keeps the minimum and 500 gets the rest.
    const held = blockScale([[500, 8]], 1000);
    expect(held).toBeCloseTo((1000 - BLOCK_GAP - BLOCK_MIN) / 500, 3);
    expect(blockWidth(8, held)).toBe(BLOCK_MIN);
  });

  it("has nothing to scale by before the lane is measured, or when nothing has a size", () => {
    expect(blockScale([[10, 20]], 0)).toBe(0);
    expect(blockScale([[0, 0]], 800)).toBe(0);
    expect(blockScale([], 800)).toBe(0);
  });

  it("lets a lane too crowded to fit wrap, without holding the others back", () => {
    const crowded = Array.from({ length: 12 }, () => 1);
    expect(crowded.length * BLOCK_MIN).toBeGreaterThan(800);
    expect(blockScale([crowded, [100]], 800)).toBe(8);
  });
});

describe("blockWidth", () => {
  it("never goes under the minimum, and rounds down to the half pixel", () => {
    expect(blockWidth(1, 1.8)).toBe(BLOCK_MIN);
    expect(blockWidth(0, 0)).toBe(BLOCK_MIN);
    expect(blockWidth(100, 1.847)).toBe(184.5);
  });
});

describe("BlockMap", () => {
  const lanes: MapLane[] = [
    {
      key: "node:cpu-3",
      label: "cpu-3",
      blocks: [
        { key: "scratch", label: "scratch", figure: "20 GiB", weight: 20, selected: true },
        { key: "run-logs", label: "run-logs", figure: "8 GiB", weight: 8 },
      ],
    },
    { key: "node:gpu-a", label: "gpu-a", blocks: [{ key: "datasets", label: "datasets", figure: "500 GiB", weight: 500, off: "It lives on gpu-a." }] },
  ];

  it("draws a lane per group and a toggle per block, named with its figure", () => {
    render(<BlockMap lanes={lanes} onToggle={() => undefined} label="Volumes" />);
    expect(screen.getByRole("group", { name: "Volumes" })).toBeTruthy();
    expect(screen.getByRole("group", { name: "cpu-3" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "scratch, 20 GiB" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("button", { name: "run-logs, 8 GiB" }).getAttribute("aria-pressed")).toBe("false");
  });

  it("toggles the block that is pressed", () => {
    const onToggle = vi.fn();
    render(<BlockMap lanes={lanes} onToggle={onToggle} label="Volumes" />);
    fireEvent.click(screen.getByRole("button", { name: "run-logs, 8 GiB" }));
    fireEvent.click(screen.getByRole("button", { name: "scratch, 20 GiB" }));
    expect(onToggle.mock.calls).toEqual([["run-logs"], ["scratch"]]);
  });

  it("holds a block that can't be picked, and says why", () => {
    const onToggle = vi.fn();
    render(<BlockMap lanes={lanes} onToggle={onToggle} label="Volumes" />);
    const off = screen.getByRole("button", { name: "datasets, 500 GiB" });
    expect(off.getAttribute("aria-disabled")).toBe("true");
    expect(document.getElementById(off.getAttribute("aria-describedby")!)?.textContent).toBe("It lives on gpu-a.");
    fireEvent.click(off);
    expect(onToggle).not.toHaveBeenCalled();
  });
});
