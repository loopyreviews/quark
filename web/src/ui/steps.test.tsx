import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { StepActions, Steps } from "./steps.tsx";

afterEach(cleanup);

const STEPS = [
  { key: "details", label: "Details" },
  { key: "resources", label: "Resources" },
  { key: "review", label: "Review" },
] as const;

describe("Steps", () => {
  it("marks the steps done, in hand and ahead", () => {
    render(<Steps steps={[...STEPS]} current="resources" reached={1} onGo={() => undefined} label="Steps" />);
    const [done, now, ahead] = screen.getAllByRole("listitem");
    expect(done.className).toContain("is-done");
    expect(now.className).toContain("is-current");
    expect(now.querySelector("button")?.getAttribute("aria-current")).toBe("step");
    expect(ahead.className).toContain("is-ahead");
    // A done step shows a check in place of its number; the others keep theirs.
    expect(done.querySelector(".step-dot svg")).toBeTruthy();
    expect(now.querySelector(".step-dot")?.textContent).toBe("2");
  });

  it("opens a step that was reached, and not one still ahead", () => {
    const go = vi.fn();
    render(<Steps steps={[...STEPS]} current="resources" reached={1} onGo={go} label="Steps" />);
    const [done, now, ahead] = screen.getAllByRole("listitem").map((li) => li.querySelector("button")!);
    expect(ahead.disabled).toBe(true);
    fireEvent.click(ahead);
    fireEvent.click(now);
    expect(go).not.toHaveBeenCalled();
    fireEvent.click(done);
    expect(go).toHaveBeenCalledWith("details");
  });
});

describe("StepActions", () => {
  it("offers Previous only when there is a step to go back to", () => {
    const { rerender } = render(<StepActions onCancel={() => undefined} />);
    expect(screen.queryByRole("button", { name: "Previous" })).toBeNull();
    expect(screen.getByRole("button", { name: "Next" }).getAttribute("type")).toBe("submit");
    const back = vi.fn();
    rerender(<StepActions onCancel={() => undefined} onPrevious={back} next="Submit" />);
    fireEvent.click(screen.getByRole("button", { name: "Previous" }));
    expect(back).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Submit" })).toBeTruthy();
  });
});
