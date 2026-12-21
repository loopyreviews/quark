import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client.ts";
import { estimateJob, submitJob } from "../api/endpoints.ts";
import { listVolumes } from "../api/resource-endpoints.ts";
import type { Volume } from "../api/resource-types.ts";
import type { Estimate, Job, Me } from "../api/types.ts";
import { navigate } from "../router.ts";
import { NewJob } from "./NewJob.tsx";

vi.mock("../api/endpoints.ts", () => ({ estimateJob: vi.fn(), submitJob: vi.fn() }));
vi.mock("../api/resource-endpoints.ts", () => ({ listVolumes: vi.fn() }));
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

// As the server sends them: after reserving the job, so `reserved` holds its 4 and 2 of other work.
const window_ = { used: 10, reserved: 6, limit: null };
const ESTIMATE = { rate: 1, max_cost: 4, max_runtime: 14_400, schedulable: true, fits_now: true, queue_ahead: 0, week: window_, month: window_, within_limits: true } as unknown as Estimate;

const volume = (name: string, size: string, node?: string): Volume => ({ name, owner: "ada", size, node, created_at: "2026-11-02T09:00:00Z" });
const VOLUMES = [volume("datasets", "500Gi", "gpu-a"), volume("scratch", "20Gi", "cpu-3"), volume("checkpoints", "200Gi")];

const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
const current = () => document.querySelector("[aria-current=step]")?.textContent ?? "";
const disabled = (name: string) => screen.getByRole("button", { name }).hasAttribute("disabled");

function fillDetails() {
  type("Name", "train-resnet");
  type("Image", "ada/trainer:1.4");
}

/** Presses Next once for each step named, checking it lands there. */
function next(...steps: string[]) {
  for (const s of steps) {
    press("Next");
    expect(current()).toContain(s);
  }
}

beforeEach(() => {
  vi.mocked(estimateJob).mockResolvedValue(ESTIMATE);
  vi.mocked(listVolumes).mockResolvedValue(VOLUMES);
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
    next("Resources");
    type("Memory", "64Gi");
    next("Storage", "Queue");

    press("Previous");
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
    next("Resources");
    type("Memory", "64Gi");
    next("Storage", "Queue", "Review");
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

  it("draws the week and month the estimate carries, without adding the job to them again", async () => {
    // The server's windows are the ones after reserving the job: 6 reserved is its 4 and 2 of
    // other work, and 16 of 20 is where the week would stand.
    const week = { used: 10, reserved: 6, limit: 20 };
    vi.mocked(estimateJob).mockResolvedValue({ ...ESTIMATE, week } as unknown as Estimate);
    render(<NewJob />);
    fillDetails();
    expect(await screen.findByText("16 of 20 CU")).toBeTruthy();
    expect(screen.getByRole("img", { name: "Used 10 CU, Reserved 2 CU, This job 4 CU, limit 20 CU" })).toBeTruthy();
    expect(screen.getByRole("img", { name: "Used 10 CU, Reserved 2 CU, This job 4 CU" })).toBeTruthy();
  });

  it("submits from the review and opens the job", async () => {
    vi.mocked(submitJob).mockResolvedValue({ id: "j-4k2x9a" } as Job);
    render(<NewJob />);
    fillDetails();
    next("Resources", "Storage", "Queue", "Review");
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
    next("Resources", "Storage", "Queue", "Review");
    await waitFor(() => expect(disabled("Submit")).toBe(false));
    press("Submit");
    // The refusal shows on the review first; the step that holds the field opens a beat later.
    await waitFor(() => expect(current()).toContain("Resources"));
    expect(screen.getByText("No node has that much memory.")).toBeTruthy();
  });

  it("mounts volumes on the storage step, reviews them and sends them", async () => {
    vi.mocked(submitJob).mockResolvedValue({ id: "j-4k2x9a" } as Job);
    render(<NewJob />);
    fillDetails();
    next("Resources", "Storage");
    // Nothing mounted is a step that is right: storage is there to use, not to fill in.
    expect(disabled("Next")).toBe(false);

    fireEvent.click(await screen.findByRole("button", { name: "scratch, 20 GiB" }));
    type("Path for scratch", "/work");
    fireEvent.click(screen.getByRole("switch", { name: "Read only for scratch" }));
    // scratch lives on cpu-3, and a job runs on one node.
    expect(screen.getByRole("button", { name: "datasets, 500 GiB" }).getAttribute("aria-disabled")).toBe("true");

    press("New volume");
    expect(disabled("Next")).toBe(true);
    type("Volume name", "ablation-out");
    type("Size", "50Gi");
    expect(disabled("Next")).toBe(true);
    type("Path for ablation-out", "/work/");
    expect(screen.getByText("/work/ is mounted more than once.")).toBeTruthy();
    expect(disabled("Next")).toBe(true);
    type("Path for ablation-out", "/out");
    expect(disabled("Next")).toBe(false);

    next("Queue", "Review");
    expect(screen.getByText("/work").parentElement?.textContent).toBe("/work · read only");
    expect(screen.getByText("/out").parentElement?.textContent).toBe("/out · new, 50 GiB");

    await waitFor(() => expect(disabled("Submit")).toBe(false));
    press("Submit");
    await waitFor(() => expect(navigate).toHaveBeenCalledWith("/jobs/j-4k2x9a"));
    expect(vi.mocked(submitJob).mock.calls[0][0].volumes).toEqual([
      { name: "scratch", path: "/work", read_only: true },
      { name: "ablation-out", path: "/out", size: "50Gi" },
    ]);
  });

  it("says what a new volume still needs when Storage is asked to be left", async () => {
    render(<NewJob />);
    fillDetails();
    next("Resources", "Storage");
    await screen.findByRole("button", { name: "scratch, 20 GiB" });
    press("New volume");
    expect(screen.queryByText("Name the volume.")).toBeNull();
    expect(disabled("Next")).toBe(true);
    // Enter in a field asks for the next step, which Next can't while the step is wrong.
    fireEvent.submit(document.querySelector("form")!);
    expect(current()).toContain("Storage");
    expect(screen.getByText("Name the volume.")).toBeTruthy();
    expect(screen.getByText("Give a size, like 20Gi.")).toBeTruthy();
    expect(screen.getByText("Say where it mounts, like /data.")).toBeTruthy();
  });

  it("opens Storage when the server refuses a volume", async () => {
    vi.mocked(submitJob).mockRejectedValue(
      new ApiError(422, { code: "validation_failed", message: "The job is not valid", violations: [{ field: "volumes[0].size", code: "missing_size", message: "The volume scratch does not exist yet: give it a size." }] }),
    );
    render(<NewJob />);
    fillDetails();
    next("Resources", "Storage");
    fireEvent.click(await screen.findByRole("button", { name: "scratch, 20 GiB" }));
    next("Queue", "Review");
    await waitFor(() => expect(disabled("Submit")).toBe(false));
    press("Submit");
    await waitFor(() => expect(current()).toContain("Storage"));
    expect(screen.getByText("The volume scratch does not exist yet: give it a size.")).toBeTruthy();
  });
});
