import { describe, expect, it } from "vitest";
import { accessKeyIdError, emailError, mailFromError, mailHostError, mailPortError, secretAccessKeyError } from "./validation.ts";

// The same rules the server applies to email settings and to a change of address.
describe("email validation", () => {
  it("takes a from address with or without a name", () => {
    expect(mailFromError("noreply@example.com")).toBeNull();
    expect(mailFromError("Quark <noreply@example.com>")).toBeNull();
    expect(mailFromError("")).toBe("Enter the address mail comes from.");
    expect(mailFromError("Quark")).toMatch(/is not an email address/);
    expect(mailFromError("Quark <noreply>")).toMatch(/is not an email address/);
    expect(mailFromError("a<b <noreply@example.com>")).toMatch(/is not an email address/);
  });

  it("checks SES keys", () => {
    expect(accessKeyIdError("AKIAIOSFODNN7EXAMPLE")).toBeNull();
    expect(accessKeyIdError("short")).toMatch(/16 to 128/);
    expect(accessKeyIdError("AKIA IOSFODNN7EXAMPLE")).toMatch(/16 to 128/);
    // Empty keeps the saved secret.
    expect(secretAccessKeyError("")).toBeNull();
    expect(secretAccessKeyError("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY")).toBeNull();
    expect(secretAccessKeyError("has space")).toMatch(/no spaces/);
    expect(secretAccessKeyError("x".repeat(129))).toMatch(/at most 128/);
  });

  it("checks an SMTP server", () => {
    expect(mailHostError("smtp.example.com")).toBeNull();
    expect(mailHostError("")).toMatch(/host name/);
    expect(mailHostError("smtp..example.com")).toMatch(/host name/);
    expect(mailHostError("smtp.example.com:587")).toMatch(/host name/);
    expect(mailPortError("587")).toBeNull();
    expect(mailPortError("0")).toMatch(/1 to 65535/);
    expect(mailPortError("65536")).toMatch(/1 to 65535/);
    expect(mailPortError("5x")).toMatch(/1 to 65535/);
  });

  it("needs an address to change to", () => {
    expect(emailError("grace@example.com")).toBeNull();
    expect(emailError("")).toBe("Enter an email address.");
    expect(emailError("grace")).toBe("Enter an email like ada@example.com.");
  });
});
