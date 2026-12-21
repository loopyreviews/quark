import { afterEach, describe, expect, it, vi } from "vitest";
import { markScrollLane } from "./scrollbars.ts";

const inner = (width: number) => {
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(60);
  vi.spyOn(Element.prototype, "clientWidth", "get").mockReturnValue(width);
};

describe("markScrollLane", () => {
  afterEach(() => vi.restoreAllMocks());

  it("marks the document only where a scrollbar takes room, and leaves no probe behind", () => {
    inner(54);
    markScrollLane();
    expect(document.documentElement.hasAttribute("data-scroll-lane")).toBe(true);
    inner(60);
    markScrollLane();
    expect(document.documentElement.hasAttribute("data-scroll-lane")).toBe(false);
    expect(document.body.children.length).toBe(0);
  });
});
