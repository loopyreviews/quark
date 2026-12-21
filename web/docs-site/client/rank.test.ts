// @vitest-environment node
import { describe, expect, it } from "vitest";
import { type IndexPage, rank, words } from "./rank.ts";

const INDEX: IndexPage[] = [
  ["/docs/jobs", "Jobs", "", "Work", "Size, submit and watch work.", [
    ["", "", "A job runs once."],
    ["submit", "Submit", "Pass the image and the command."],
  ]],
  ["/docs/queue", "The queue and priorities", "Queue", "Work", "Why a job waits.", [
    ["priorities", "Priorities", "Low, normal and high."],
    ["holds", "Holds", "A held job waits until released, whatever its priority."],
  ]],
];

describe("words", () => {
  it("lowercases, splits and drops plural and -y endings", () => {
    expect(words("Images, Priority jobs")).toEqual(["imag", "priorit", "jobs"]);
    expect(words("  ")).toEqual([]);
  });
});

describe("rank", () => {
  it("puts a page whose title matches above sections that mention it", () => {
    const hits = rank(INDEX, "priority");
    expect(hits[0]).toMatchObject({ href: "/docs/queue", section: false });
    expect(hits[1]).toMatchObject({ href: "/docs/queue#priorities", title: "Priorities", context: "The queue and priorities" });
    expect(hits.at(-1)).toMatchObject({ href: "/docs/queue#holds" });
    expect(hits.at(-1)?.snippet).toContain("priority");
  });

  it("needs every word", () => {
    expect(rank(INDEX, "submit image").map((h) => h.href)).toEqual(["/docs/jobs#submit"]);
    expect(rank(INDEX, "submit zebra")).toEqual([]);
  });

  it("finds a page by the text before its first heading", () => {
    expect(rank(INDEX, "runs once")).toEqual([expect.objectContaining({ href: "/docs/jobs", section: false })]);
  });
});
