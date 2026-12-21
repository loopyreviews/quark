import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AutoTextField } from "./AutoSave.tsx";
import { TextField } from "./fields.tsx";

afterEach(cleanup);

describe("a field's action", () => {
  const field = (error: string | null) => (
    <TextField label="Password" value="" onChange={() => {}} hint="At least 10 characters." error={error} action={<a href="/forgot-password">Forgot password?</a>} />
  );

  it("stays when the field has an error, where the hint gives way", () => {
    const { rerender } = render(field(null));
    expect(screen.getByText("At least 10 characters.")).toBeTruthy();
    expect(screen.getByText("Forgot password?")).toBeTruthy();

    rerender(field("Enter your password."));
    expect(screen.queryByText("At least 10 characters.")).toBeNull();
    expect(screen.getByRole("alert").textContent).toBe("Enter your password.");
    expect(screen.getByText("Forgot password?")).toBeTruthy();
  });

  it("comes after the control in the markup, so Tab reaches the control first", () => {
    const { container } = render(field(null));
    const input = container.querySelector("input")!;
    const link = container.querySelector("a")!;
    expect(input.compareDocumentPosition(link) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(container.querySelector(".field")!.classList.contains("has-action")).toBe(true);
  });

  it("leaves a field without one as it was", () => {
    const { container } = render(<TextField label="Name" value="" onChange={() => {}} />);
    expect(container.querySelector(".field")!.classList.contains("has-action")).toBe(false);
    expect(container.querySelector(".field-action")).toBeNull();
  });
});

describe("AutoTextField", () => {
  const number = (v: string) => (/^\d+$/.test(v) ? null : "Use a number, 0 or more.");

  it("keeps a wrong value on screen with its reason when it is left, and saves nothing", () => {
    const save = vi.fn(async () => {});
    render(<AutoTextField label="CPU" value="1" validate={number} save={save} />);
    const input = screen.getByLabelText("CPU") as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "abc" } });
    expect(screen.getByRole("alert").textContent).toBe("Use a number, 0 or more.");

    fireEvent.blur(input);
    expect(input.value).toBe("abc");
    expect(screen.getByRole("alert").textContent).toBe("Use a number, 0 or more.");
    expect(save).not.toHaveBeenCalled();
  });

  it("goes back to the saved value on Escape", () => {
    render(<AutoTextField label="CPU" value="1" validate={number} save={async () => {}} />);
    const input = screen.getByLabelText("CPU") as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "abc" } });
    fireEvent.blur(input);
    fireEvent.keyDown(input, { key: "Escape" });
    expect(input.value).toBe("1");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("saves a changed value that is fine when the field is left", async () => {
    const save = vi.fn(async () => {});
    render(<AutoTextField label="CPU" value="1" validate={number} save={save} />);
    const input = screen.getByLabelText("CPU") as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "2" } });
    fireEvent.blur(input);
    await vi.waitFor(() => expect(save).toHaveBeenCalledWith("2"));
  });
});
