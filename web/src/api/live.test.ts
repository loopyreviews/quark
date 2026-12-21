import { describe, expect, it } from "vitest";
import { matches } from "./live.ts";

describe("matches", () => {
  it("reads the documented topic and the server's plural alike", () => {
    expect(matches({ topics: ["service"] }, { topic: "service" })).toBe(true);
    expect(matches({ topics: ["service"] }, { topic: "services" })).toBe(true);
    expect(matches({ topics: ["service"] }, { topic: "jobs" })).toBe(false);
    expect(matches({ topics: ["queue"] }, { topic: "queue" })).toBe(true);
  });

  it("narrows by id and owner", () => {
    expect(matches({ topics: ["service"], id: "s-1" }, { topic: "services", id: "s-2" })).toBe(false);
    expect(matches({ topics: ["secret"], owner: "ada" }, { topic: "secrets", owner: "ada" })).toBe(true);
  });

  it("takes the server's resync, and the client's own, as everything", () => {
    expect(matches({ topics: ["volume"] }, { topic: "resync" })).toBe(true);
    expect(matches({ topics: ["volume"] }, { topic: "*" })).toBe(true);
  });
});
