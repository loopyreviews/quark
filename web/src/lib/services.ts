// What a service will be reachable at and who may open it, worked out the way the server does
// (crates/quark-server/src/work/exposure.rs), so the create form can show the URL before anything
// is created.
import type { Access, Expose, ServerInfo } from "../api/types.ts";

/** The four ways to expose a service, as one choice. */
export type Exposure = "private" | "quark" | "password" | "open";

/** `<service>-<owner>`, the label in both the private and the default public hostname. */
export function hostLabel(name: string, owner: string): string {
  return `${name}-${owner}`;
}

/** The private URL, when the server has a private gateway address (a pattern with `{label}`). */
export function privateUrl(info: Pick<ServerInfo, "gateway">, name: string, owner: string): string | null {
  const pattern = info.gateway.private_url;
  return pattern && pattern.includes("{label}") ? pattern.replace("{label}", hostLabel(name, owner)) : null;
}

/**
 * The public URL: the chosen hostname, or `<label>.<domain>` under the first domain the server
 * publishes on. Null when there is no domain to publish under.
 */
export function publicUrl(info: Pick<ServerInfo, "gateway">, name: string, owner: string, hostname?: string): string | null {
  const host = hostname?.trim().toLowerCase();
  if (host) {
    return `https://${host}`;
  }
  const domain = info.gateway.public_domains[0];
  return domain ? `https://${hostLabel(name, owner)}.${domain}` : null;
}

/** A hostname that isn't under any domain the server publishes on gets this sentence; else null. */
export function hostnameError(raw: string, domains: string[]): string | null {
  const h = raw.trim().toLowerCase();
  if (!h) {
    return null;
  }
  if (!/^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/.test(h)) {
    return "Use a hostname like demo.example.com: letters, digits, dashes and dots.";
  }
  if (!domains.some((d) => h === d || h.endsWith(`.${d}`))) {
    return domains.length ? `It must be under ${domains.join(" or ")}.` : "There is no domain to publish under yet.";
  }
  return null;
}

/** The choice an `expose` block makes. */
export function exposureOf(expose: Expose | undefined): Exposure {
  if (!expose?.public) {
    return "private";
  }
  return expose.access?.mode ?? "quark";
}

/**
 * The `expose` block for a choice. A private service that names nobody sends none: its owner and
 * admins open it. Naming people lets them in too, at the private address.
 */
export function exposeFor(kind: Exposure, opts: { users?: string[]; secret?: string; hostname?: string }): Expose | undefined {
  if (kind === "private") {
    return opts.users?.length ? { access: { mode: "quark", users: opts.users } } : undefined;
  }
  let access: Access;
  if (kind === "password") {
    access = { mode: "password", secret: opts.secret ?? "" };
  } else if (kind === "open") {
    access = { mode: "open" };
  } else {
    access = opts.users?.length ? { mode: "quark", users: opts.users } : { mode: "quark" };
  }
  const expose: Expose = { public: true, access };
  if (opts.hostname?.trim()) {
    expose.hostname = opts.hostname.trim().toLowerCase();
  }
  return expose;
}

/** Who may open it, in one line. Never names a password, only the secret that holds it. */
export function accessLine(expose: Expose | undefined, owner: string): string {
  const kind = exposureOf(expose);
  const access = expose?.access;
  // Behind Quark's sign-in it opens for its owner, the people it names, and admins.
  const users = access && access.mode === "quark" ? (access.users ?? []) : [];
  const people = `${[owner, ...users.filter((u) => u !== owner)].join(", ")} and admins`;
  switch (kind) {
    case "private":
      return `Private, for ${people}, at its private address.`;
    case "open":
      return "Public and open: anyone with the link can open it.";
    case "password":
      return `Public behind a password, kept in the secret ${access && access.mode === "password" ? access.secret : ""}.`;
    default:
      return `Public behind Quark sign-in, for ${people}.`;
  }
}
