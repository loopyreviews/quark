import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { NOMINAL_WIDTH, type TimelineRow } from "../lib/timeline.ts";
import { Timeline, TimelineSkeleton } from "./timeline.tsx";

// Local time, so the tests read the same in any zone.
const at = (h: number, m = 0, s = 0) => new Date(2026, 11, 20, h, m, s).getTime();
const NOW = at(14, 30);

const ROWS: TimelineRow[] = [
  { key: "pipeline", name: "Pipeline", tone: "live", start: at(14), state: "Running", amount: "12.5 CU" },
  { key: "j1", name: "prepare", href: "/jobs/j1", tone: "ok", queued: at(14), start: at(14, 1), end: at(14, 3), state: "Succeeded", amount: "0.03 CU" },
  { key: "j2", name: "train", href: "/jobs/j2", tone: "live", queued: at(14), start: at(14, 4), state: "Running", amount: "2.7 CU" },
  { key: "j3", name: "evaluate", href: "/jobs/j3", tone: "wait", queued: at(14), state: "Queued" },
  { key: "s1", name: "moons-status", href: "/services/s1", tone: "ok", start: at(14, 2), state: "Running", amount: "0.2 CU", verb: "up" },
];
/** A short job in the middle of the half hour: it stays in the window when the buttons zoom in. */
const MIDDLE: TimelineRow = { key: "j4", name: "report", href: "/jobs/j4", tone: "ok", queued: at(14, 14), start: at(14, 14), end: at(14, 16), state: "Succeeded" };
const DONE: TimelineRow[] = [
  { key: "pipeline", name: "Pipeline", tone: "err", start: at(9), end: at(10), state: "Failed" },
  { key: "j1", name: "extract", href: "/jobs/j1", tone: "ok", queued: at(9), start: at(9, 1), end: at(9, 40), state: "Succeeded" },
  { key: "j2", name: "load", href: "/jobs/j2", tone: "idle", queued: at(9), end: at(10), state: "Cancelled" },
];

beforeAll(() => {
  // jsdom has no ResizeObserver, and no layout: the plot draws at its nominal width.
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
});

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(NOW);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const show = (rows = ROWS) => render(<Timeline label="Jobs and services over time" rows={rows} />);
const rowOf = (name: string) => screen.getAllByRole("listitem").find((li) => li.querySelector(".tl-name")?.textContent === name) as HTMLElement;
const px = (el: Element | null, side: "left" | "width") => parseFloat((el as HTMLElement).style[side]);
/** Where a row's bar starts on its track. The bar is placed inside the row's one target, so the two add up. */
const barLeft = (name: string) => px(rowOf(name).querySelector(".tl-hit"), "left") + px(rowOf(name).querySelector(".tl-bar"), "left");
const barWidth = (name: string) => px(rowOf(name).querySelector(".tl-bar"), "width");
const nowLine = () => px(document.querySelector(".tl-now"), "left");
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
/** Sends the wheel to the plot, and says whether the timeline kept it from the page. */
const wheel = (init: WheelEventInit) => {
  const e = new WheelEvent("wheel", { bubbles: true, cancelable: true, ...init });
  act(() => void document.querySelector(".tl-grid")!.dispatchEvent(e));
  return e.defaultPrevented;
};
/** The plot has a size, as it would in a browser, so the wheel and a drag know where they are. */
const giveThePlotASize = () =>
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ left: 0, right: NOMINAL_WIDTH, top: 0, bottom: 200, width: NOMINAL_WIDTH, height: 200, x: 0, y: 0, toJSON: () => ({}) });

describe("Timeline", () => {
  it("draws a row for each thing, named in order, under its heading", () => {
    show();
    expect(screen.getByRole("heading", { name: "Timeline" })).toBeTruthy();
    expect(screen.getByRole("figure", { name: "Jobs and services over time" })).toBeTruthy();
    expect(screen.getAllByRole("listitem").map((li) => li.querySelector(".tl-name")?.textContent)).toEqual(["Pipeline", "prepare", "train", "evaluate", "moons-status"]);
  });

  it("links a row's name and its bar to the same page, with the name as the one stop", () => {
    show();
    const name = screen.getByRole("link", { name: "train" });
    expect(name.getAttribute("href")).toBe("/jobs/j2");
    const bar = rowOf("train").querySelector("a.tl-marks") as HTMLAnchorElement;
    expect(bar.getAttribute("href")).toBe("/jobs/j2");
    expect(bar.tabIndex).toBe(-1);
    expect(bar.getAttribute("aria-hidden")).toBe("true");
    expect(screen.getByRole("link", { name: "moons-status" }).getAttribute("href")).toBe("/services/s1");
    // The pipeline's own row is this page: nothing to open.
    expect(rowOf("Pipeline").querySelector("a")).toBeNull();
    expect(screen.getAllByRole("link")).toHaveLength(4);
  });

  it("draws a wait as a line and a run as a bar in its state's colour", () => {
    show();
    const prepare = rowOf("prepare");
    expect(prepare.querySelector(".tl-wait")).toBeTruthy();
    expect(prepare.querySelector(".tl-bar")?.classList.contains("is-ok")).toBe(true);
    expect(prepare.querySelector(".tl-note")?.textContent).toBe("2m");
    // Running is ink with a square end at the present; queued is the line alone.
    const train = rowOf("train").querySelector(".tl-bar")!;
    expect(train.classList.contains("is-live") && train.classList.contains("is-edge")).toBe(true);
    const evaluate = rowOf("evaluate");
    expect(evaluate.querySelector(".tl-wait")).toBeTruthy();
    expect(evaluate.querySelector(".tl-bar")).toBeNull();
    expect(evaluate.querySelector(".tl-note")).toBeNull();
  });

  it("marks where a job ended without running, and draws no present on a finished pipeline", () => {
    show(DONE);
    const load = rowOf("load");
    expect(load.querySelector(".tl-dot")).toBeTruthy();
    expect(load.querySelector(".tl-bar")).toBeNull();
    expect(document.querySelector(".tl-now")).toBeNull();
    expect(document.querySelector(".tl-bar.is-edge")).toBeNull();
  });

  it("says a row's name, state, wait, run and units in a tooltip", () => {
    show();
    const bar = rowOf("train").querySelector("a.tl-marks")!;
    fireEvent.pointerEnter(bar.parentElement!, { pointerType: "mouse" });
    expect(screen.queryByRole("tooltip")).toBeNull();
    act(() => void vi.advanceTimersByTime(400));
    expect(screen.getByRole("tooltip").textContent).toBe("trainRunning · waited 4m · ran 26m · 2.7 CU");
    fireEvent.pointerLeave(bar.parentElement!);
    expect(screen.queryByRole("tooltip")).toBeNull();

    // The name has the same tooltip, and carries the same facts for a screen reader.
    const name = screen.getByRole("link", { name: "moons-status" });
    fireEvent.pointerEnter(name.parentElement!, { pointerType: "mouse" });
    act(() => void vi.advanceTimersByTime(400));
    expect(screen.getByRole("tooltip").textContent).toBe("moons-statusRunning · up 28m · 0.2 CU");
    expect(document.getElementById(name.getAttribute("aria-describedby")!)?.textContent).toBe("Running, up 28m, 0.2 CU");
  });

  it("offers zoom out, zoom in and fit as one group", () => {
    show();
    const group = screen.getByRole("group", { name: "Zoom" });
    expect([...group.querySelectorAll("button")].map((b) => b.getAttribute("aria-label") ?? b.textContent)).toEqual(["Zoom out", "Zoom in", "Fit"]);
  });

  it("zooms in about the middle, and fits again", () => {
    show([...ROWS, MIDDLE]);
    const wide = barWidth("report");
    const middle = NOMINAL_WIDTH / 2;
    const off = barLeft("report") - middle;
    expect(button("Zoom out").disabled && button("Fit").disabled).toBe(true);
    expect(button("Zoom in").disabled).toBe(false);

    // Twice the scale, and twice as far from the middle, which is what stayed put.
    fireEvent.click(button("Zoom in"));
    expect(barWidth("report")).toBeCloseTo(wide * 2, 4);
    expect(barLeft("report") - middle).toBeCloseTo(off * 2, 4);
    expect(button("Zoom out").disabled || button("Fit").disabled).toBe(false);

    fireEvent.click(button("Zoom out"));
    expect(barWidth("report")).toBeCloseTo(wide, 4);
    expect(button("Fit").disabled).toBe(true);

    fireEvent.click(button("Zoom in"));
    fireEvent.click(button("Zoom in"));
    expect(barWidth("report")).toBeCloseTo(wide * 4, 4);
    fireEvent.click(button("Fit"));
    expect(barWidth("report")).toBeCloseTo(wide, 4);
    expect(barLeft("report") - middle).toBeCloseTo(off, 4);
  });

  it("changes the ruler's step with the zoom", () => {
    show();
    const labels = () => [...document.querySelectorAll(".tl-tick-label")].map((l) => l.textContent);
    expect(labels()).toEqual(["14:00", "14:05", "14:10", "14:15", "14:20", "14:25", "14:30"]);
    // A quarter of the span: a label a minute.
    fireEvent.click(button("Zoom in"));
    fireEvent.click(button("Zoom in"));
    expect(labels()).toEqual(["14:13", "14:14", "14:15", "14:16", "14:17", "14:18", "14:19"]);
    // Closer than a minute, a label says its seconds.
    fireEvent.click(button("Zoom in"));
    fireEvent.click(button("Zoom in"));
    expect(labels()).toEqual(["14:15:15", "14:15:30", "14:15:45", "14:16:00", "14:16:15", "14:16:30", "14:16:45", "14:17:00"]);
  });

  it("names the day in the ruler's corner when it is not today", () => {
    show(DONE);
    expect(document.querySelector(".tl-corner")?.textContent).toBe("");
    cleanup();
    const day = 24 * 60 * 60 * 1000;
    const back = (t?: number) => (t === undefined ? t : t - day);
    show(DONE.map((r) => ({ ...r, queued: back(r.queued), start: back(r.start), end: back(r.end) })));
    expect(document.querySelector(".tl-corner")?.textContent).toBe("Dec 19");
    expect(document.querySelector(".tl-tick-label")?.textContent).toBe("09:00");
  });

  it("stops zooming in at the closest the ruler goes", () => {
    show();
    for (let i = 0; i < 12; i++) {
      fireEvent.click(button("Zoom in"));
    }
    expect(button("Zoom in").disabled).toBe(true);
    expect(document.querySelector(".tl-tick-label")?.textContent).toMatch(/^\d\d:\d\d:\d\d$/);
  });

  it("zooms about the pointer with ctrl or cmd and the wheel, and leaves a plain scroll to the page", () => {
    giveThePlotASize();
    show([...ROWS, MIDDLE]);
    const start = barLeft("report");
    const wide = barWidth("report");

    // A plain vertical scroll is the page's, and so is a sideways one while everything is in view.
    expect(wheel({ deltaY: 120 })).toBe(false);
    expect(wheel({ deltaX: 80 })).toBe(false);
    expect(barWidth("report")).toBe(wide);

    // Ctrl and the wheel, the pointer a little left of the bar: the bar widens, and the moment
    // under the pointer stays under it, so the bar's start moves away in step with the scale.
    const pointer = Math.round(start) - 40;
    expect(wheel({ deltaY: -30, ctrlKey: true, clientX: pointer })).toBe(true);
    expect(barWidth("report")).toBeGreaterThan(wide);
    expect(barLeft("report") - pointer).toBeCloseTo((start - pointer) * (barWidth("report") / wide), 3);
    expect(wheel({ deltaY: -30, metaKey: true, clientX: pointer })).toBe(true);
    expect(barLeft("report") - pointer).toBeCloseTo((start - pointer) * (barWidth("report") / wide), 3);
    const zoomed = barWidth("report");
    // And back out again with the wheel the other way.
    expect(wheel({ deltaY: 30, ctrlKey: true, clientX: pointer })).toBe(true);
    expect(barWidth("report")).toBeLessThan(zoomed);
    expect(wheel({ deltaY: -30, ctrlKey: true, clientX: pointer })).toBe(true);

    // Zoomed, a sideways scroll pans by its distance, and a vertical one is still the page's.
    const before = barLeft("report");
    expect(wheel({ deltaX: 20 })).toBe(true);
    expect(barLeft("report")).toBeCloseTo(before - 20, 3);
    expect(wheel({ deltaY: 120 })).toBe(false);
    expect(barLeft("report")).toBeCloseTo(before - 20, 3);
    expect(barWidth("report")).toBeCloseTo(zoomed, 3);
  });

  it("pans with a drag, and the click that ends a drag opens nothing", () => {
    giveThePlotASize();
    show([...ROWS, MIDDLE]);
    fireEvent.click(button("Zoom in"));
    const grid = document.querySelector(".tl-grid")!;
    const before = barLeft("report");
    const pointer = (type: string, x: number) => {
      const e = new MouseEvent(type, { clientX: x, bubbles: true });
      Object.assign(e, { pointerId: 1, pointerType: "mouse" });
      return e;
    };
    act(() => void rowOf("report").querySelector(".tl-track")!.dispatchEvent(pointer("pointerdown", 300)));
    // A couple of pixels is a click with an unsteady hand, not a drag.
    act(() => void window.dispatchEvent(pointer("pointermove", 302)));
    expect(barLeft("report")).toBe(before);
    expect(grid.classList.contains("is-dragging")).toBe(false);
    act(() => void window.dispatchEvent(pointer("pointermove", 340)));
    expect(grid.classList.contains("is-dragging")).toBe(true);
    expect(barLeft("report")).toBeCloseTo(before + 40, 3);
    act(() => void window.dispatchEvent(pointer("pointerup", 340)));
    expect(grid.classList.contains("is-dragging")).toBe(false);

    // The click a browser sends after the drag is swallowed; the next one is a click again.
    const link = rowOf("report").querySelector("a.tl-marks")!;
    const clicked = vi.fn((e: Event) => e.preventDefault());
    link.addEventListener("click", clicked);
    fireEvent.click(link);
    expect(clicked).not.toHaveBeenCalled();
    fireEvent.click(link);
    expect(clicked).toHaveBeenCalledTimes(1);
  });

  it("zooms and pans from the keyboard when a row has focus", () => {
    show([...ROWS, MIDDLE]);
    const name = screen.getByRole("link", { name: "report" });
    act(() => name.focus());
    const wide = barWidth("report");
    // At fit there is nowhere to pan to.
    const fitted = barLeft("report");
    fireEvent.keyDown(name, { key: "ArrowRight" });
    expect(barLeft("report")).toBe(fitted);

    fireEvent.keyDown(name, { key: "+" });
    expect(barWidth("report")).toBeCloseTo(wide * 2, 4);
    expect(button("Fit").disabled).toBe(false);
    // Left shows what came before: everything drawn moves right by a fifth of the plot.
    const before = barLeft("report");
    fireEvent.keyDown(name, { key: "ArrowLeft" });
    expect(barLeft("report")).toBeCloseTo(before + NOMINAL_WIDTH / 5, 3);
    fireEvent.keyDown(name, { key: "ArrowRight" });
    expect(barLeft("report")).toBeCloseTo(before, 3);
    fireEvent.keyDown(name, { key: "-" });
    expect(barWidth("report")).toBeCloseTo(wide, 4);
    fireEvent.keyDown(name, { key: "=" });
    fireEvent.keyDown(name, { key: "0" });
    expect(barWidth("report")).toBeCloseTo(wide, 4);
    expect(button("Fit").disabled).toBe(true);
    // With a modifier the key is the browser's: cmd + plus zooms the page, not the plot.
    fireEvent.keyDown(name, { key: "+", metaKey: true });
    expect(button("Fit").disabled).toBe(true);
  });

  it("moves the present on once a second while something runs", () => {
    giveThePlotASize();
    show();
    const note = () => rowOf("train").querySelector(".tl-note")?.textContent;
    const end = (name: string) => barLeft(name) + barWidth(name);
    expect(note()).toBe("26m");
    expect(end("train")).toBeCloseTo(nowLine(), 3);

    // Zoomed in about the present, the window stays where it was put and the present crosses it.
    const pointer = Math.round(nowLine());
    wheel({ deltaY: -40, ctrlKey: true, clientX: pointer });
    wheel({ deltaY: -40, ctrlKey: true, clientX: pointer });
    const x = nowLine();
    act(() => void vi.advanceTimersByTime(1000));
    const step = nowLine() - x;
    expect(step).toBeGreaterThan(0);
    act(() => void vi.advanceTimersByTime(59_000));
    expect(nowLine() - x).toBeCloseTo(step * 60, 2);
    expect(note()).toBe("27m");
    // What is still going ends on the line, wherever the line is.
    expect(end("train")).toBeCloseTo(nowLine(), 3);
    expect(end("Pipeline")).toBeCloseTo(nowLine(), 3);
    expect(end("moons-status")).toBeCloseTo(nowLine(), 3);
  });

  it("keeps the whole in view as time passes while it is fitted", () => {
    show();
    const x = nowLine();
    act(() => void vi.advanceTimersByTime(5 * 60_000));
    expect(nowLine()).toBeCloseTo(x, 3);
    expect(rowOf("train").querySelector(".tl-note")?.textContent).toBe("31m");
  });

  it("leaves what is over where it is as time passes", () => {
    show(DONE);
    const before = document.querySelector(".tl-grid")!.innerHTML;
    act(() => void vi.advanceTimersByTime(5 * 60_000));
    expect(document.querySelector(".tl-grid")!.innerHTML).toBe(before);
  });

  it("repeats the ruler under a long list of rows", () => {
    const many: TimelineRow[] = Array.from({ length: 13 }, (_, i) => ({ key: `j${i}`, name: `trial-${i}`, tone: "ok", start: at(13, i), end: at(14, i), state: "Succeeded" }));
    const { container, rerender } = render(<Timeline label="Jobs" rows={many} />);
    expect(container.querySelectorAll(".tl-ruler")).toHaveLength(2);
    rerender(<Timeline label="Jobs" rows={many.slice(0, 12)} />);
    expect(container.querySelectorAll(".tl-ruler")).toHaveLength(1);
  });

  it("draws nothing to zoom when no row has a time", () => {
    render(<Timeline label="Jobs" rows={[]} />);
    expect(screen.queryByRole("button", { name: "Zoom in" })).toBeNull();
    expect(screen.queryAllByRole("listitem")).toHaveLength(0);
  });
});

describe("TimelineSkeleton", () => {
  it("is shaped like the timeline: a heading, a ruler and rows of bars", () => {
    const { container } = render(<TimelineSkeleton rows={3} />);
    expect(screen.getByRole("heading", { name: "Timeline" })).toBeTruthy();
    expect(container.querySelector("[aria-busy=true]")).toBeTruthy();
    expect(container.querySelectorAll(".tl-row")).toHaveLength(3);
    expect(container.querySelectorAll(".tl-track .bone")).toHaveLength(3);
  });
});
