import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { parseAnsi, stripAnsi } from "./ansi.ts";
import { LogViewer, findMatches, splitPrefix, visibleRange } from "./LogViewer.tsx";

beforeAll(() => {
  // jsdom has no layout: give the viewer the observers it expects.
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
});

describe("parseAnsi", () => {
  it("styles text and resets", () => {
    const { spans } = parseAnsi("\x1b[1;31mERROR\x1b[0m done");
    expect(spans).toEqual([{ text: "ERROR", bold: true, fg: "#ec776b" }, { text: " done" }]);
  });

  it("reads 256-colour and true-colour codes", () => {
    expect(parseAnsi("\x1b[38;5;196mx").spans[0].fg).toBe("rgb(255,0,0)");
    expect(parseAnsi("\x1b[38;2;1;2;3mx").spans[0].fg).toBe("rgb(1,2,3)");
    expect(parseAnsi("\x1b[48;5;232mx").spans[0].bg).toBe("rgb(8,8,8)");
  });

  it("carries a style across lines until it is reset", () => {
    const first = parseAnsi("\x1b[33mwarn starts");
    const second = parseAnsi("still yellow\x1b[39m plain", first.state);
    expect(second.spans[0]).toEqual({ text: "still yellow", fg: "#f1bd50" });
    expect(second.spans[1]).toEqual({ text: " plain" });
  });

  it("drops cursor moves, titles and control characters, and keeps only the last redraw", () => {
    expect(stripAnsi("\x1b[2K\x1b]0;title\x07progress\x07 ok")).toBe("progress ok");
    expect(stripAnsi("10%\r50%\r100%")).toBe("100%");
    expect(stripAnsi("line\r")).toBe("line");
  });
});

describe("log viewer helpers", () => {
  it("draws only the rows in view, with a margin", () => {
    expect(visibleRange(0, 200, 1000, 20, 5)).toEqual([0, 15]);
    expect(visibleRange(2000, 200, 1000, 20, 5)).toEqual([95, 115]);
    expect(visibleRange(19_990, 200, 1000, 20, 5)).toEqual([994, 1000]);
    expect(visibleRange(0, 200, 0)).toEqual([0, 0]);
  });

  it("finds every match, case-insensitively, up to a cap", () => {
    expect(findMatches(["Error here", "no", "error error"], "ERROR")).toEqual([
      { line: 0, start: 0, end: 5 },
      { line: 2, start: 0, end: 5 },
      { line: 2, start: 6, end: 11 },
    ]);
    expect(findMatches(["aaaa"], "a", 2)).toHaveLength(2);
    expect(findMatches(["x"], "")).toEqual([]);
  });

  it("splits the server's time and worker prefixes off a line", () => {
    expect(splitPrefix("[w1] hello")).toEqual({ prefix: "[w1]", rest: "hello" });
    // The server's order: the worker, then the time.
    const t = splitPrefix("[w0] 2026-12-20T09:00:00.123456789Z step 1");
    expect(t.rest).toBe("step 1");
    expect(t.prefix).toMatch(/^\d\d:\d\d:\d\d \[w0\]$/);
    expect(splitPrefix("2026-12-20T09:00:00Z [w0] step 1").rest).toBe("step 1");
    expect(splitPrefix("2026-12-20T09:00:00Z only a time").rest).toBe("only a time");
    expect(splitPrefix("plain [w1] text")).toEqual({ prefix: "", rest: "plain [w1] text" });
    // A program's own output that looks like a prefix stays in the line.
    expect(splitPrefix("[w1] [w2] twice")).toEqual({ prefix: "[w1]", rest: "[w2] twice" });
  });
});

describe("LogViewer", () => {
  it("searches and counts matches, and moves through them with Enter", () => {
    const lines = Array.from({ length: 50 }, (_, i) => (i % 10 === 0 ? `\x1b[31mERROR\x1b[0m at ${i}` : `step ${i}`));
    render(<LogViewer name="train" lines={lines} height={200} />);
    const search = screen.getByLabelText("Search logs");
    fireEvent.change(search, { target: { value: "error" } });
    expect(screen.getByText("1 of 5")).toBeTruthy();
    fireEvent.keyDown(search, { key: "Enter" });
    expect(screen.getByText("2 of 5")).toBeTruthy();
    fireEvent.keyDown(search, { key: "Enter", shiftKey: true });
    fireEvent.keyDown(search, { key: "Enter", shiftKey: true });
    expect(screen.getByText("5 of 5")).toBeTruthy();
    fireEvent.change(search, { target: { value: "nothing like this" } });
    expect(screen.getByText("No matches")).toBeTruthy();
  });

  it("says when there is nothing to read", () => {
    render(<LogViewer name="queued" lines={[]} empty="It hasn't started yet." />);
    expect(screen.getByText("It hasn't started yet.")).toBeTruthy();
  });

  it("offers a jump back with a count of new lines when scrolled away from the tail", () => {
    const { rerender, container } = render(<LogViewer name="run" lines={["a", "b"]} height={40} />);
    const scroller = container.querySelector(".log-scroll") as HTMLDivElement;
    // Pretend the page is taller than the viewport and the reader scrolled up.
    Object.defineProperty(scroller, "scrollHeight", { configurable: true, value: 1000 });
    Object.defineProperty(scroller, "clientHeight", { configurable: true, value: 40 });
    scroller.scrollTop = 100;
    act(() => {
      fireEvent.scroll(scroller);
    });
    rerender(<LogViewer name="run" lines={["a", "b", "c", "d", "e"]} height={40} />);
    expect(screen.getByText("3 new lines")).toBeTruthy();
  });
});
