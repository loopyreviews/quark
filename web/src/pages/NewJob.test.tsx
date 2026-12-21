import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client.ts";
import { estimateJob, submitJob } from "../api/endpoints.ts";
import type { Estimate, Job, Me } from "../api/types.ts";
import { navigate } from "../router.ts";
import { NewJob } from "./NewJob.tsx";

vi.mock("../api/endpoints.ts", () => ({ estimateJob: vi.fn(), submitJob: vi.fn() }));
vi.mock("../shell/frame.tsx", () => ({ useTitle: () => undefined }));
vi.mock("../router.ts", async (original) => ({ ...(await original<typeof import("../router.ts")>()), navigate: vi.fn() }));
vi.mock("../session.tsx", () => ({
  useMe: () =>
    ({
      user: {
        username: "ada",
        policy: { submit_jobs: true, max_priority: "high", max_cpu: "64", max_memory: "256Gi", max_gpu: 4, max_workers: 8, max_runtime: 86_400 },
      },
    }) as unknown as Me,
}));

const window_ = { used: 10, reserved: 2, limit: null };
const ESTIMATE = { rate: 1, max_cost: 4, max_runtime: 14_400, schedulable: true, fits_now: true, queue_ahead: 0, week: window_, month: window_, within_limits: true } as unknown as Estimate;

const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
const current = () => document.querySelector("[aria-current=step]")?.textContent ?? "";
const disabled = (name: string) => screen.getByRole("button", { name }).hasAttribute("disabled");

function fillDetails() {
  type("Name", "train-resnet");
  type("Image", "ada/trainer:1.4");
}

beforeEach(() => {
  vi.mocked(estimateJob).mockResolvedValue(ESTIMATE);
  // jsdom has no layout, so nothing to scroll.
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("NewJob", () => {
  it("opens on the first step and holds it until its fields are right", () => {
    render(<NewJob />);
    expect(current()).toContain("Details");
    expect(disabled("Next")).toBe(true);
    // The steps ahead have not been reached, so the rail does not open them.
    expect(disabled("Queue")).toBe(true);

    type("Name", "Train");
    expect(screen.getByText(/lowercase/i)).toBeTruthy();
    expect(disabled("Next")).toBe(true);

    fillDetails();
    expect(disabled("Next")).toBe(false);
    press("Next");
    expect(current()).toContain("Resources");
    expect(screen.getByLabelText("CPU")).toBeTruthy();
    expect(screen.queryByLabelText("Name")).toBeNull();
  });

  it("keeps what was typed when going back, and stops a jump ahead at a step that is wrong", () => {
    render(<NewJob />);
    fillDetails();
    press("Next");
    type("Memory", "64Gi");
    press("Next");
    expect(current()).toContain("Queue");

    press("Previous");
    expect((screen.getByLabelText("Memory") as HTMLInputElement).value).toBe("64Gi");

    // Back on the first step with the name emptied, the rail's Queue step stops here.
    press("Details, done");
    type("Name", "");
    press("Queue");
    expect(current()).toContain("Details");
    expect(screen.getByText("Name the job.")).toBeTruthy();
  });

  it("reviews every step, with the way back to each", async () => {
    render(<NewJob />);
    fillDetails();
    type("Environment", "EPOCHS=20\nDATA_DIR=/data");
    press("Next");
    type("Memory", "64Gi");
    press("Next");
    press("Next");
    expect(current()).toContain("Review");
    expect(screen.getByText("train-resnet")).toBeTruthy();
    expect(screen.getByText("ada/trainer:1.4")).toBeTruthy();
    expect(screen.getByText("EPOCHS, DATA_DIR")).toBeTruthy();
    expect(screen.getByText("64Gi")).toBeTruthy();
    expect(screen.getByText("NORMAL")).toBeTruthy();
    // The time limit left empty reads as the default the server gives it.
    expect(await screen.findByText("4h")).toBeTruthy();

    press("Edit resources");
    expect(current()).toContain("Resources");
    expect((screen.getByLabelText("Memory") as HTMLInputElement).value).toBe("64Gi");
  });

  it("submits from the review and opens the job", async () => {
    vi.mocked(submitJob).mockResolvedValue({ id: "j-4k2x9a" } as Job);
    render(<NewJob />);
    fillDetails();
    press("Next");
    press("Next");
    press("Next");
    await waitFor(() => expect(disabled("Submit")).toBe(false));
    press("Submit");
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("/jobs/j-4k2x9a"));
    expect(vi.mocked(submitJob).mock.calls[0][0]).toEqual({ name: "train-resnet", image: "ada/trainer:1.4", resources: { cpu: "1", memory: "2Gi", gpu: 0 }, workers: 1, priority: "normal" });
  });

  it("opens the step that holds a field the server refuses", async () => {
    vi.mocked(submitJob).mockRejectedValue(
      new ApiError(422, { code: "validation_failed", message: "The job is not valid", violations: [{ field: "resources.memory", code: "too_large", message: "No node has that much memory." }] }),
    );
    render(<NewJob />);
    fillDetails();
    press("Next");
    press("Next");
    press("Next");
    await waitFor(() => expect(disabled("Submit")).toBe(false));
    press("Submit");
    expect(await screen.findByText("No node has that much memory.")).toBeTruthy();
    expect(current()).toContain("Resources");
  });
});
