// The mock's email: the settings an admin saves, invites that say whether they were emailed,
// forgotten passwords and confirmed changes of address. Nothing is sent: each "email" is printed
// on the dev server's console with its link, so the flows can be walked by hand. Reset and
// confirmation tokens are fixed per person (`reset-grace`, `confirm-grace`) so links are easy to
// open. Development only, like the rest of `mock/`.
import type { Delivery, MailSettings, Me, SetMailSettings, Violation } from "../src/api/types.ts";
import { SES_REGIONS } from "../src/api/types.ts";
import type { Part2Context } from "./part2.ts";
import { iso, mailFor, type MailMode, type World } from "./world.ts";

type Account = NonNullable<ReturnType<World["user"]>>;

const HOUR = 3_600_000;

export interface MailContext extends Part2Context {
  /** Signs `username` in on this response and returns their `Me`. */
  startSession: (username: string) => Me;
  audit: (actor: string, action: string, target: string | undefined, summary: string, outcome?: "ok" | "denied" | "error") => void;
}

export function setMailMode(world: World, mode: MailMode) {
  world.mail = mailFor(mode);
}

function on(world: World): boolean {
  return world.mail.source !== "off";
}

/** "Sends" one email: prints it, or fails the way a mail server would. */
function post(world: World, to: string, subject: string, link?: string): Delivery {
  if (world.mail.failing) {
    return { status: "failed", to, error: "554 Message rejected: Email address is not verified. The following identities failed the check in region EU-WEST-1: noreply@example.com" };
  }
  console.log(`[mock mail] to ${to}: ${subject}${link ? `\n            ${link}` : ""}`);
  return { status: "sent", to };
}

/** How an invite link would be emailed to `u`. */
export function deliverInvite(world: World, u: Account, wanted: boolean, url: string, reset: boolean): Delivery {
  if (!wanted) {
    return { status: "skipped" };
  }
  if (!on(world)) {
    return { status: "off" };
  }
  if (!u.email) {
    return { status: "no_address" };
  }
  return post(world, u.email, reset ? "Choose a new Quark password" : "You're invited to Quark", url);
}

function view(world: World): MailSettings {
  const { failing: _failing, secret: _secret, ...rest } = world.mail as MailSettings & { failing?: boolean; secret?: string };
  return structuredClone(rest);
}

const EMAIL = /^[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+$/;

function fromProblem(from: string): string | null {
  const m = /^(.*)<([^<>]+)>\s*$/.exec(from.trim());
  const address = m ? m[2].trim() : from.trim();
  if (!address) {
    return "Give the address mail comes from.";
  }
  return EMAIL.test(address) ? null : `"${address}" is not an email address.`;
}

export function mailRoutes(c: MailContext): boolean {
  const { world, method, path, body } = c;
  let m: RegExpExecArray | null;

  // ------------------------------------------------------------------------------- Settings

  if (path === "/settings/mail" && method === "GET") {
    c.admin();
    c.send(200, view(world));
    return true;
  }
  if (path === "/settings/mail" && method === "PUT") {
    const a = c.admin();
    if (world.mail.source === "environment") {
      c.fail("conflict", "Email is configured by the server's environment, so these settings are read-only.", { hint: "Change the QUARK_MAIL_* variables instead." });
    }
    const b = (body ?? {}) as SetMailSettings;
    const violations: Violation[] = [];
    const v = (field: string, message: string) => violations.push({ field, code: "invalid", message });
    const fp = fromProblem(b.from ?? "");
    if (fp) {
      v("from", fp);
    }
    const same = world.mail.source === "settings" && world.mail.provider === b.provider && world.mail.has_secret;
    if (b.provider === "ses") {
      if (!SES_REGIONS.includes(b.region)) {
        v("region", `"${b.region}" is not an AWS region with an SES SMTP endpoint.`);
      }
      if (!/^[A-Za-z0-9]{16,128}$/.test(b.access_key_id ?? "")) {
        v("access_key_id", "Use the access key ID: 16 to 128 letters and digits.");
      }
      if (b.port !== undefined && b.port !== 465 && b.port !== 587) {
        v("port", "Use 465 (TLS) or 587 (STARTTLS).");
      }
      if (!b.secret_access_key && !same) {
        v("secret_access_key", "Give the secret access key.");
      }
    } else if (b.provider === "smtp") {
      if (!/^[A-Za-z0-9.-]{1,253}$/.test(b.host ?? "")) {
        v("host", "Use a host name, like smtp.example.com.");
      }
      if (!b.port || b.port < 1 || b.port > 65535) {
        v("port", "Use a port from 1 to 65535.");
      }
      if (b.password && !b.username) {
        v("username", "A password needs a username.");
      }
    } else {
      v("provider", "Choose ses or smtp.");
    }
    if (violations.length) {
      c.fail("validation_failed", "Some fields need fixing.", { violations });
    }
    const keep = same;
    world.mail =
      b.provider === "ses"
        ? {
            source: "settings",
            provider: "ses",
            from: b.from.trim(),
            via: `Amazon SES (${b.region})`,
            ses: { region: b.region, access_key_id: b.access_key_id, port: b.port ?? 465 },
            has_secret: Boolean(b.secret_access_key) || keep,
            updated_by: a.username,
            updated_at: iso(Date.now()),
          }
        : {
            source: "settings",
            provider: "smtp",
            from: b.from.trim(),
            via: `SMTP (${b.host}:${b.port})`,
            smtp: { host: b.host, port: b.port, security: b.security ?? "starttls", username: b.username ?? "" },
            has_secret: Boolean(b.password) || (keep && Boolean(b.username)),
            updated_by: a.username,
            updated_at: iso(Date.now()),
          };
    c.audit(a.username, "mail.settings", "mail", `${a.username} set email to go through ${world.mail.via}.`);
    c.send(200, view(world));
    return true;
  }
  if (path === "/settings/mail" && method === "DELETE") {
    const a = c.admin();
    if (world.mail.source === "environment") {
      c.fail("conflict", "Email is configured by the server's environment, so these settings are read-only.");
    }
    world.mail = mailFor("off");
    c.audit(a.username, "mail.settings", "mail", `${a.username} turned email off.`);
    c.send(204);
    return true;
  }
  if (path === "/settings/mail/test" && method === "POST") {
    const a = c.admin();
    if (!on(world)) {
      c.fail("not_configured", "Email is off.", { hint: "Save the email settings first." });
    }
    if (!a.email) {
      c.fail("conflict", "You have no email address to send the test to.", { hint: "Add one on your account page." });
    }
    const d = post(world, a.email!, "Quark test email");
    if (d.status === "failed") {
      c.fail("unavailable", d.error, { hint: "Check the settings, and that the from address is verified with the provider.", retryable: false });
    }
    c.send(200, { to: a.email, via: world.mail.via });
    return true;
  }

  // ------------------------------------------------------------------------ Forgot password

  if (path === "/auth/password/forgot" && method === "POST") {
    const login = ((body ?? {}) as { login?: string }).login?.trim().toLowerCase() ?? "";
    if (!login) {
      c.fail("validation_failed", "Some fields need fixing.", { violations: [{ field: "login", code: "required", message: "Enter your username or email." }] });
    }
    if (!on(world)) {
      c.fail("not_configured", "This Quark does not send email.", { hint: "Ask an admin for a link to choose a new password." });
    }
    const u = world.users.find((x) => x.username === login || x.email?.toLowerCase() === login);
    if (u && u.status === "active" && u.email && u.email_confirmed) {
      const token = `reset-${u.username}`;
      world.resetTokens.set(token, { username: u.username, expires_at: iso(Date.now() + HOUR) });
      post(world, u.email, "Reset your Quark password", `${world.info().base_url}/reset/${token}`);
    }
    c.send(202, null);
    return true;
  }
  if ((m = /^\/auth\/invites\/(reset-[\w-]+)$/.exec(path)) && method === "GET") {
    const r = world.resetTokens.get(m[1]);
    if (!r || Date.parse(r.expires_at) < Date.now()) {
      c.fail("not_found", "This link has ended or never existed.");
    }
    c.send(200, { id: `i-${m[1]}`, kind: "reset", username: r!.username, created_by: r!.username, created_at: iso(Date.now()), expires_at: r!.expires_at });
    return true;
  }
  if (path === "/auth/invites/accept" && method === "POST") {
    const b = (body ?? {}) as { token?: string; password?: string };
    const r = b.token ? world.resetTokens.get(b.token) : undefined;
    if (!r) {
      return false;
    }
    if (!b.password || b.password.length < 10) {
      c.fail("validation_failed", "The password is too short.", { violations: [{ field: "password", code: "too_short", message: "Use at least 10 characters." }] });
    }
    const u = world.user(r.username)!;
    u.password = b.password!;
    world.resetTokens.delete(b.token!);
    world.pendingEmail.delete(u.username);
    for (const [id, s] of world.sessions) {
      if (s.username === u.username) {
        world.sessions.delete(id);
      }
    }
    if (u.email) {
      post(world, u.email, "Your Quark password was changed");
    }
    c.send(200, c.startSession(u.username));
    return true;
  }

  // --------------------------------------------------------------------- Change of address

  if (path === "/auth/email" && method === "POST") {
    const u = c.me();
    const b = (body ?? {}) as { email?: string; password?: string };
    const email = (b.email ?? "").trim();
    const violations: Violation[] = [];
    if (!EMAIL.test(email)) {
      violations.push({ field: "email", code: "invalid_email", message: `"${email}" is not an email address.` });
    }
    if (b.password !== u.password) {
      violations.push({ field: "password", code: "wrong_password", message: "That's not your password." });
    }
    if (violations.length) {
      c.fail("validation_failed", "Some fields need fixing.", { violations });
    }
    if (email.toLowerCase() === u.email?.toLowerCase() && (u.email_confirmed || !on(world))) {
      c.fail("conflict", "That is already your address.");
    }
    if (world.users.some((x) => x.username !== u.username && x.email?.toLowerCase() === email.toLowerCase())) {
      c.fail("conflict", "Another account has that address.");
    }
    if (!on(world)) {
      u.email = email;
      u.email_confirmed = false;
      c.send(200, { status: "changed", email });
      return true;
    }
    const token = `confirm-${u.username}`;
    const expires_at = iso(Date.now() + HOUR / 2);
    const d = post(world, email, "Confirm your email for Quark", `${world.info().base_url}/confirm-email/${token}`);
    if (d.status === "failed") {
      c.fail("unavailable", "The confirmation email did not send.", { hint: "Try again later, or ask an admin to check the email settings." });
    }
    world.pendingEmail.set(u.username, { email, expires_at, token });
    c.send(202, { status: "pending", email, expires_at });
    return true;
  }
  if (path === "/auth/email" && method === "DELETE") {
    world.pendingEmail.delete(c.me().username);
    c.send(204);
    return true;
  }
  if (path === "/auth/email/confirm" && method === "POST") {
    const token = ((body ?? {}) as { token?: string }).token ?? "";
    const entry = [...world.pendingEmail.entries()].find(([, p]) => p.token === token && Date.parse(p.expires_at) > Date.now());
    if (!entry) {
      c.fail("conflict", "This link has expired or was already used.", { hint: "Change your address again from your account page." });
    }
    const [username, p] = entry!;
    const u = world.user(username)!;
    const old = u.email;
    u.email = p.email;
    u.email_confirmed = true;
    world.pendingEmail.delete(username);
    if (old && old.toLowerCase() !== p.email.toLowerCase()) {
      post(world, old, "Your Quark email changed");
    }
    c.send(200, { username, email: p.email });
    return true;
  }
  return false;
}
