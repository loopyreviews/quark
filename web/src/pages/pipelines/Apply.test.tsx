import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { planManifest } from "../../api/resource-endpoints.ts";
import { ApplyManifest } from "./Apply.tsx";

vi.mock("../../api/resource-endpoints.ts", () => ({ planManifest: vi.fn() }));

it("shows page actions, missing addresses and secrets before applying", async () => {
  vi.mocked(planManifest).mockResolvedValue({
    jobs: [],
    services: [],
    dashboards: [{ name: "loss", action: "replace" }],
    controls: [
      { name: "buttons", action: "create", urls: [] },
      { name: "share", action: "create", urls: [{ url: "https://share.example.com", public: true }] },
    ],
    missing_secrets: ["page-password"],
    max_cost: 0,
    service_rate: 0,
    ok: false,
  });
  render(<ApplyManifest />);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "pipeline: moons\ncontrols: [{name: buttons, jobs: [train]}]" } });
  fireEvent.click(screen.getByRole("button", { name: "Check plan" }));
  expect(await screen.findByText("Replace dashboard loss")).toBeTruthy();
  expect(screen.getByText("Create control buttons · No gateway address")).toBeTruthy();
  expect(screen.getByText("Create control share · Public https://share.example.com")).toBeTruthy();
  expect(screen.getByText("Missing secrets · page-password")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Apply" }).hasAttribute("disabled")).toBe(true);
});
