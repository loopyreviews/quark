import type React from "react";
import { describe, expect, it, vi } from "vitest";
import { isDocs, linkClick, navigate } from "./router.ts";

describe("the docs are not the app's", () => {
  it("knows the docs' paths", () => {
    for (const p of ["/docs", "/docs/", "/docs/jobs", "/docs/guide/queue#holds", "/docs?q=1"]) {
      expect(isDocs(p), p).toBe(true);
    }
    for (const p of ["/", "/docsx", "/jobs/docs", "/dashboards", "/doc"]) {
      expect(isDocs(p), p).toBe(false);
    }
  });

  it("never pushes a docs path into the app's history", () => {
    const push = vi.spyOn(history, "pushState");
    // jsdom does not navigate; it reports the full load it was asked for on the console.
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    vi.spyOn(window, "scrollTo").mockImplementation(() => undefined);
    navigate("/docs/jobs");
    expect(push).not.toHaveBeenCalled();
    navigate("/jobs");
    expect(push).toHaveBeenCalledWith(null, "", "/jobs");
  });

  it("leaves a click on a docs link to the browser", () => {
    const click = (href: string) => {
      const preventDefault = vi.fn();
      linkClick({ defaultPrevented: false, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, button: 0, preventDefault } as unknown as React.MouseEvent, href);
      return preventDefault;
    };
    expect(click("/docs")).not.toHaveBeenCalled();
    expect(click("/queue")).toHaveBeenCalled();
  });
});
