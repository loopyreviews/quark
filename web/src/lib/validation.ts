// The server's rules for what people type, mirrored in one place so the browser and the server
// never disagree (crates/quark-model/src/ids.rs, job.rs, user.rs). Each check returns one
// sentence that says what to write, or null when the value is fine.
import { PASSWORD_MIN } from "../api/types.ts";

export const USERNAME_MAX = 24;
export const NAME_MAX = 40;

// ids.rs RESERVED_USERNAMES.
const RESERVED_USERNAMES = new Set([
  "admin",
  "api",
  "app",
  "auth",
  "dashboard",
  "gateway",
  "grafana",
  "internal",
  "library",
  "login",
  "me",
  "metrics",
  "platform",
  "prometheus",
  "public",
  "quark",
  "registry",
  "root",
  "static",
  "system",
  "v2",
  "www",
]);

/** ids.rs `check_label`: a DNS label. `what` starts the sentence: "Job name". */
function labelError(what: string, s: string, max: number): string | null {
  if (!s) {
    return `Enter a ${what.toLowerCase()}.`;
  }
  if (s.length > max) {
    return `${what} must be at most ${max} characters.`;
  }
  if (!/^[a-z0-9-]+$/.test(s)) {
    return `${what} may only contain lowercase letters, digits and hyphens.`;
  }
  if (!/^[a-z]/.test(s)) {
    return `${what} must start with a letter.`;
  }
  if (s.endsWith("-")) {
    return `${what} must not end with a hyphen.`;
  }
  if (s.includes("--")) {
    return `${what} must not contain two hyphens in a row.`;
  }
  return null;
}

export function usernameError(s: string): string | null {
  const e = labelError("Username", s, USERNAME_MAX);
  if (e) {
    return e;
  }
  if (s.length < 2) {
    return "Username must be at least 2 characters.";
  }
  if (RESERVED_USERNAMES.has(s)) {
    return `"${s}" is reserved; choose another username.`;
  }
  return null;
}

/** Job, service, secret, volume and pipeline names (ids.rs `validate_name`). */
export function nameError(what: string, s: string): string | null {
  return labelError(what, s, NAME_MAX);
}

/** ids.rs `validate_env_name`. */
export function envNameError(s: string): string | null {
  if (!s) {
    return "Enter a variable name.";
  }
  if (s.length > 128) {
    return "Variable names are at most 128 characters.";
  }
  if (!/^[A-Za-z_]/.test(s)) {
    return `${s} must start with a letter or an underscore.`;
  }
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(s)) {
    return `${s} may only contain letters, digits and underscores.`;
  }
  if (s.startsWith("QUARK_")) {
    return `${s} starts with QUARK_, which the platform sets itself.`;
  }
  return null;
}

/** job.rs `validate_image`: enough to catch typos before the cluster does. */
export function imageError(raw: string): string | null {
  const image = raw.trim();
  if (!image) {
    return "A container job needs an image.";
  }
  const bad =
    image.length > 512 ||
    /[\s\u0000-\u001f\u007f]/.test(image) ||
    /^[/:@-]/.test(image) ||
    /[/:@]$/.test(image) ||
    image.includes("//") ||
    image.includes("..");
  return bad ? `"${image}" is not an image reference like ada/train:1 or ghcr.io/org/app:1.2.` : null;
}

/** A new password (user.rs `PASSWORD_MIN`). */
export function newPasswordError(s: string): string | null {
  if (!s) {
    return "Choose a password.";
  }
  return [...s].length < PASSWORD_MIN ? `Use at least ${PASSWORD_MIN} characters.` : null;
}

export function requiredError(what: string, s: string): string | null {
  return s.trim() ? null : `Enter ${what}.`;
}

/** An optional email: empty is fine, anything else needs to look like one. */
export function optionalEmailError(raw: string): string | null {
  const e = raw.trim();
  if (!e) {
    return null;
  }
  const at = e.indexOf("@");
  const ok = at > 0 && e.length <= 254 && e.slice(at + 1).includes(".") && !/\s/.test(e);
  return ok ? null : "Enter an email like ada@example.com, or leave it empty.";
}

/** A display name: optional, at most 100 characters, no control characters. */
export function displayNameError(raw: string): string | null {
  const n = raw.trim();
  if ([...n].length > 100 || /[\u0000-\u001f\u007f]/.test(n)) {
    return "Use at most 100 characters.";
  }
  return null;
}

/** A whole number within bounds, for counts like workers and retries. */
export function countError(what: string, raw: string, min: number, max: number): string | null {
  const s = raw.trim();
  if (!/^\d+$/.test(s)) {
    return `${what} must be a whole number.`;
  }
  const n = Number(s);
  if (n < min) {
    return `${what} must be at least ${min}.`;
  }
  if (n > max) {
    return `${what} must be at most ${max}.`;
  }
  return null;
}

// ------------------------------------------------------------------------------------ Email
// The rules of quark-server's mail settings (`mail::seal`), with its words.

/** The from address, which may carry a name: `Quark <noreply@example.com>`. */
export function mailFromError(raw: string): string | null {
  const s = raw.trim();
  if (!s) {
    return "Enter the address mail comes from.";
  }
  const m = /^(.*)<([^<>]*)>$/.exec(s);
  const address = (m ? m[2] : s).trim();
  if (m && /[<>]/.test(m[1])) {
    return `"${s}" is not an email address like Quark <noreply@example.com>.`;
  }
  const at = address.lastIndexOf("@");
  const ok = at > 0 && at < address.length - 1 && !/[\s<>]/.test(address) && address.length <= 254;
  return ok ? null : `"${s}" is not an email address like Quark <noreply@example.com>.`;
}

/** An AWS access key ID: 16 to 128 letters and digits. */
export function accessKeyIdError(raw: string): string | null {
  return /^[A-Za-z0-9]{16,128}$/.test(raw.trim()) ? null : "Use the IAM user's access key ID: 16 to 128 letters and digits, like AKIA….";
}

/** An SES secret access key, when one is typed: at most 128 characters, no spaces. */
export function secretAccessKeyError(raw: string): string | null {
  const s = raw.trim();
  return !s || (s.length <= 128 && !/\s/.test(s)) ? null : "That is not a secret access key: at most 128 characters, no spaces.";
}

/** A mail server's host name. */
export function mailHostError(raw: string): string | null {
  const h = raw.trim().toLowerCase();
  const ok = h.length > 0 && h.length <= 253 && h.split(".").every((l) => l.length > 0 && l.length <= 63 && /^[a-z0-9-]+$/.test(l));
  return ok ? null : "Enter the SMTP server's host name, like smtp.example.com.";
}

/** An SMTP port. */
export function mailPortError(raw: string): string | null {
  const n = Number(raw.trim());
  return /^\d+$/.test(raw.trim()) && n >= 1 && n <= 65535 ? null : "Use a port from 1 to 65535, usually 587 or 465.";
}

/** An email address to change to: required, and shaped like one. */
export function emailError(raw: string): string | null {
  return raw.trim() ? optionalEmailError(raw)?.replace(", or leave it empty", "") ?? null : "Enter an email address.";
}
