import { describe, expect, it } from "vitest";
import { until } from "./format.ts";
import { accessLine, exposeFor, exposureOf, hostnameError, privateUrl, publicUrl } from "./services.ts";

const info = { gateway: { private_url: "https://{label}.internal.example.com", public_domains: ["example.com", "lab.example.org"] } };

describe("service URLs", () => {
  it("fills the private pattern with <service>-<owner>", () => {
    expect(privateUrl(info, "notebook", "ada")).toBe("https://notebook-ada.internal.example.com");
  });
  it("has no private URL without a pattern, or for a caller who is not signed in", () => {
    expect(privateUrl({ gateway: { private_url: "", public_domains: [] } }, "a", "b")).toBeNull();
    expect(privateUrl({ gateway: { private_url: "https://gw.example.com", public_domains: [] } }, "a", "b")).toBeNull();
  });
  it("publishes under the first domain unless a hostname is chosen", () => {
    expect(publicUrl(info, "demo", "ada")).toBe("https://demo-ada.example.com");
    expect(publicUrl(info, "demo", "ada", " Demo.Lab.Example.org ")).toBe("https://demo.lab.example.org");
    expect(publicUrl({ gateway: { private_url: "", public_domains: [] } }, "demo", "ada")).toBeNull();
  });
  it("checks a hostname is under a domain", () => {
    expect(hostnameError("", info.gateway.public_domains)).toBeNull();
    expect(hostnameError("demo.example.com", info.gateway.public_domains)).toBeNull();
    expect(hostnameError("example.com", info.gateway.public_domains)).toBeNull();
    expect(hostnameError("demo.example.net", info.gateway.public_domains)).toBe("It must be under example.com or lab.example.org.");
    expect(hostnameError("notexample.com", info.gateway.public_domains)).not.toBeNull();
    expect(hostnameError("bad host", info.gateway.public_domains)).toMatch(/hostname like/);
  });
});

describe("exposure", () => {
  it("round-trips each choice", () => {
    for (const k of ["private", "quark", "password", "open"] as const) {
      expect(exposureOf(exposeFor(k, { secret: "pw" }))).toBe(k);
    }
  });
  it("sends people only when there are some", () => {
    expect(exposeFor("private", {})).toBeUndefined();
    expect(exposeFor("private", { users: ["grace"] })).toEqual({ access: { mode: "quark", users: ["grace"] } });
    expect(exposureOf(exposeFor("private", { users: ["grace"] }))).toBe("private");
    expect(exposeFor("quark", {})).toEqual({ public: true, access: { mode: "quark" } });
    expect(exposeFor("quark", { users: ["grace"], hostname: "Demo.example.com" })).toEqual({ public: true, hostname: "demo.example.com", access: { mode: "quark", users: ["grace"] } });
  });
  it("names the secret, never a value", () => {
    expect(accessLine({ public: true, access: { mode: "password", secret: "labeling-password" } }, "ada")).toContain("labeling-password");
    expect(accessLine({ public: true, access: { mode: "quark", users: ["grace"] } }, "ada")).toBe("Public behind Quark sign-in, for ada, grace and admins.");
    // With nobody named it is its owner's and the admins', never everyone's.
    expect(accessLine({ public: true, access: { mode: "quark" } }, "ada")).toBe("Public behind Quark sign-in, for ada and admins.");
    expect(accessLine(undefined, "ada")).toBe("Private, for ada and admins, at its private address.");
    expect(accessLine({ access: { mode: "quark", users: ["grace"] } }, "ada")).toBe("Private, for ada, grace and admins, at its private address.");
  });
});

describe("until", () => {
  it("never reads 60 minutes", () => {
    const now = Date.parse("2026-01-01T00:00:00Z");
    expect(until(new Date(now + (5 * 3600 - 20) * 1000).toISOString(), now)).toBe("in 5h");
    expect(until(new Date(now + (3 * 3600 + 12 * 60) * 1000).toISOString(), now)).toBe("in 3h 12m");
  });
});
