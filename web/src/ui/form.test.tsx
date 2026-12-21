import { act, render, renderHook, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ApiError } from "../api/client.ts";
import { afterPress, mapViolations, sortViolations, useForm } from "./form.ts";
import { ErrorLine } from "./page.tsx";

const policyError = () =>
  new ApiError(403, {
    code: "policy_denied",
    message: "Your policy doesn't allow this job.",
    retryable: false,
    violations: [
      { field: "resources.memory", code: "memory_over_limit", message: "64Gi is above your limit of 16Gi." },
      { field: "pool", code: "pool_not_allowed", message: "You can't use the gpu pool." },
      { field: "resources.memory", code: "other", message: "A second complaint about memory." },
    ],
  });

describe("mapViolations", () => {
  it("puts each violation under the field it names, by path, and the rest in the line", () => {
    const r = mapViolations(policyError(), ["name", "memory"], { memory: "resources.memory" });
    expect(r.fields).toEqual({ memory: "64Gi is above your limit of 16Gi." });
    expect(r.line).toBe("You can't use the gpu pool.");
  });

  it("matches nested paths under a field", () => {
    const r = sortViolations([{ field: "env.9LIVES", code: "invalid_env", message: "Bad name." }, { field: "after[1]", code: "x", message: "Empty." }], ["env", "after"]);
    expect(r.fields).toEqual({ env: "Bad name.", after: "Empty." });
  });

  it("puts an error without violations, with its hint, in the line", () => {
    const e = new ApiError(503, { code: "unavailable", message: "Quark did not answer.", hint: "Try again.", retryable: true });
    expect(mapViolations(e, ["name"])).toEqual({ fields: {}, line: "Quark did not answer. Try again." });
    expect(mapViolations(new Error("boom"), ["name"]).line).toMatch(/Something went wrong/);
  });
});

function setup() {
  return renderHook(() =>
    useForm({
      initial: { name: "", memory: "4Gi" },
      required: { name: "Name the job." },
      rules: { name: (v: string) => (/^[a-z-]*$/.test(v) ? null : "Use lowercase letters and hyphens."), memory: (v: string) => (/Gi$/.test(v) ? null : "Add a unit.") },
      paths: { memory: "resources.memory" },
    }),
  );
}

// A press as the window hears it: down, then up, then the click's own task is over.
const pressDown = (button = 0) => window.dispatchEvent(new MouseEvent("mousedown", { button, bubbles: true }));
const pressUp = async () => {
  window.dispatchEvent(new MouseEvent("mouseup", { button: 0, bubbles: true }));
  await new Promise((r) => setTimeout(r, 0));
};

describe("a field left by pressing something else", () => {
  it("shows its error only once the press is over, so nothing moves under the pointer", async () => {
    const { result } = setup();
    pressDown();
    act(() => result.current.field("name").onBlur());
    expect(result.current.field("name").error).toBeNull();
    await act(pressUp);
    expect(result.current.field("name").error).toBe("Name the job.");
  });

  it("stays quiet when that press reset the form", async () => {
    const { result } = setup();
    pressDown();
    act(() => result.current.field("name").onBlur());
    act(() => result.current.reset());
    await act(pressUp);
    expect(result.current.field("name").error).toBeNull();
  });

  it("does not wait for a press that opens the context menu, or for one that has ended", async () => {
    const { result } = setup();
    pressDown(2);
    act(() => result.current.field("name").onBlur());
    expect(result.current.field("name").error).toBe("Name the job.");

    const second = setup();
    pressDown();
    await act(pressUp);
    act(() => second.result.current.field("name").onBlur());
    expect(second.result.current.field("name").error).toBe("Name the job.");
  });

  it("calls off what waits when the form goes away", async () => {
    const { result, unmount } = setup();
    pressDown();
    act(() => result.current.field("name").onBlur());
    unmount();
    await act(pressUp);
    // The press is over and nothing is left waiting: the next piece of work runs at once.
    let ran = false;
    expect(
      afterPress(() => {
        ran = true;
      }),
    ).toBeNull();
    expect(ran).toBe(true);
  });
});

describe("useForm", () => {
  it("keeps a required field quiet until it is left", () => {
    const { result } = setup();
    expect(result.current.valid).toBe(false);
    expect(result.current.field("name").error).toBeNull();
    act(() => result.current.field("name").onBlur());
    expect(result.current.field("name").error).toBe("Name the job.");
  });

  it("checks one step's fields, and lets them speak, without waking the rest", () => {
    const { result } = setup();
    expect(result.current.wrong(["name"])).toBe(true);
    expect(result.current.wrong(["memory"])).toBe(false);
    act(() => result.current.set("memory", "4"));
    act(() => result.current.reset({ name: "", memory: "4" }));
    // A reset form is quiet: nothing has been typed or left.
    expect(result.current.wrong(["memory"])).toBe(true);
    expect(result.current.field("memory").error).toBeNull();
    act(() => result.current.touch(["memory"]));
    expect(result.current.field("memory").error).toBe("Add a unit.");
    expect(result.current.field("name").error).toBeNull();
  });

  it("speaks as soon as a wrong value is typed", () => {
    const { result } = setup();
    act(() => result.current.set("name", "Train"));
    expect(result.current.field("name").error).toBe("Use lowercase letters and hyphens.");
    act(() => result.current.set("memory", "4"));
    expect(result.current.field("memory").error).toBe("Add a unit.");
  });

  it("never sends while anything is wrong, and shows every error after a submit attempt", async () => {
    const { result } = setup();
    let sent = false;
    await act(async () => {
      await result.current.submit(async () => {
        sent = true;
      });
    });
    expect(sent).toBe(false);
    expect(result.current.field("name").error).toBe("Name the job.");
  });

  it("maps the server's violations onto fields, and editing a field clears its complaint", async () => {
    const { result } = setup();
    act(() => result.current.set("name", "train"));
    let ok = true;
    await act(async () => {
      ok = await result.current.submit(async () => {
        throw policyError();
      });
    });
    expect(ok).toBe(false);
    expect(result.current.field("memory").error).toBe("64Gi is above your limit of 16Gi.");
    expect(result.current.serverLine).toBe("You can't use the gpu pool.");
    act(() => result.current.set("memory", "8Gi"));
    expect(result.current.field("memory").error).toBeNull();
  });

  it("reports success and resets", async () => {
    const { result } = setup();
    act(() => result.current.set("name", "train"));
    let ok = false;
    await act(async () => {
      ok = await result.current.submit(async () => undefined);
    });
    expect(ok).toBe(true);
    expect(result.current.busy).toBe(false);
    act(() => result.current.reset());
    expect(result.current.values.name).toBe("");
  });
});

describe("a form's line on the page", () => {
  // The line is a sentence by the time the page draws it, not an error object: a refusal without
  // violations (a wrong password, a quota) must read as the server wrote it.
  function Refused() {
    const form = useForm({ initial: { name: "ada" } });
    return (
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async () => {
            throw new ApiError(429, { code: "quota_exceeded", message: "You have 3 integrations of your own, the most an account may have.", hint: "Delete one you no longer use.", retryable: false });
          });
        }}
      >
        <ErrorLine error={form.serverLine} />
        <button type="submit">Send</button>
      </form>
    );
  }

  it("shows the server's sentence and its hint", async () => {
    render(<Refused />);
    expect(screen.queryByRole("alert")).toBeNull();
    await act(async () => {
      screen.getByRole("button", { name: "Send" }).click();
    });
    expect(screen.getByRole("alert").textContent).toBe("You have 3 integrations of your own, the most an account may have. Delete one you no longer use.");
  });
});
