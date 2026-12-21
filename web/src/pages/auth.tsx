// The signed-out pages: sign in, first-run setup, accept an invite or a reset link, ask for a reset
// link, confirm a new email address, and approve a device sign-in (the CLI's `quark login` opens
// `/device?code=`). Each is one card on the ground under the lockup.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { ApiError } from "../api/client.ts";
import { acceptInvite, confirmEmail, decideDevice, forgotPassword, getDeviceRequest, getInvite, login, setup } from "../api/endpoints.ts";
import { PASSWORD_MIN, type Scope } from "../api/types.ts";
import { useResource } from "../lib/resource.ts";
import { displayNameError, newPasswordError, optionalEmailError, usernameError } from "../lib/validation.ts";
import { linkClick, navigate, paths, safeNext } from "../router.ts";
import { useSession } from "../session.tsx";
import { Standalone, useTitle } from "../shell/frame.tsx";
import { Button, Spinner } from "../ui/controls.tsx";
import { PasswordField, TextField } from "../ui/fields.tsx";
import { useForm } from "../ui/form.ts";
import { Icon } from "../ui/icons/Icon.tsx";
import { ErrorLine } from "../ui/page.tsx";
import { RelativeTime } from "../ui/RelativeTime.tsx";

function nextFromUrl(): string {
  return safeNext(new URLSearchParams(location.search).get("next")) ?? paths.overview();
}

/**
 * The heading of a result that takes a form's place. The control that had focus is gone with the
 * form, so the heading takes it: a screen reader reads what happened, and Tab goes on to the
 * button under it rather than starting over at the top of the page.
 */
function ResultTitle({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLHeadingElement>(null);
  useEffect(() => ref.current?.focus(), []);
  return (
    <h1 className="result-title" tabIndex={-1} ref={ref}>
      {children}
    </h1>
  );
}

export function SignIn() {
  useTitle("Sign in");
  const { signedIn, state } = useSession();
  const email = state.status === "ready" && state.info.features.email === true;
  const form = useForm({
    initial: { login: "", password: "" },
    required: { login: "Enter your username or email.", password: "Enter your password." },
  });
  return (
    <Standalone art>
      <form
        className="standalone-card"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async (v) => {
            const me = await login({ login: v.login.trim(), password: v.password });
            signedIn(me);
            navigate(nextFromUrl(), { replace: true });
          });
        }}
      >
        <h1 className="standalone-title">Sign in</h1>
        <div className="standalone-form">
          <TextField label="Username or email" autoComplete="username" autoFocus autoCapitalize="off" spellCheck={false} {...form.field("login")} />
          <PasswordField
            label="Password"
            autoComplete="current-password"
            action={
              email ? (
                <a className="field-link" href={paths.forgot()} onClick={(e) => linkClick(e, paths.forgot())}>
                  Forgot password?
                </a>
              ) : undefined
            }
            {...form.field("password")}
          />
        </div>
        <ErrorLine error={form.serverLine} />
        <Button type="submit" tone="primary" size="pill" block busy={form.busy} disabled={!form.valid}>
          Sign in
        </Button>
        <p className="standalone-foot">No account? Ask an admin of this Quark for an invite.</p>
      </form>
    </Standalone>
  );
}

/** First run: whoever holds the setup token creates the first admin. */
export function Setup() {
  useTitle("Set up Quark");
  const { signedIn } = useSession();
  const form = useForm({
    initial: { setup_token: "", username: "", display_name: "", email: "", password: "" },
    required: { setup_token: "Paste the setup token.", username: "Choose a username.", password: "Choose a password." },
    rules: {
      username: (v) => usernameError(v.trim()),
      display_name: (v) => displayNameError(v),
      email: (v) => optionalEmailError(v),
      password: (v) => newPasswordError(v),
    },
  });
  return (
    <Standalone art>
      <form
        className="standalone-card is-wide"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async (v) => {
            const me = await setup({
              setup_token: v.setup_token.trim(),
              username: v.username.trim(),
              display_name: v.display_name.trim() || null,
              email: v.email.trim() || null,
              password: v.password,
            });
            signedIn(me);
            navigate(paths.overview(), { replace: true });
          });
        }}
      >
        <h1 className="standalone-title">Set up Quark</h1>
        <p className="standalone-line">Create the first admin. The setup token is in the server's log from its first start, and in the quark-setup secret.</p>
        <div className="standalone-form">
          <TextField label="Setup token" mono autoFocus autoComplete="off" {...form.field("setup_token")} />
          <TextField label="Username" mono autoComplete="username" hint="Lowercase letters, numbers and hyphens." {...form.field("username")} />
          <TextField label="Display name" autoComplete="name" placeholder="Optional" {...form.field("display_name")} />
          <TextField label="Email" type="email" autoComplete="email" placeholder="Optional" {...form.field("email")} />
          <PasswordField label="Password" autoComplete="new-password" hint={`At least ${PASSWORD_MIN} characters.`} {...form.field("password")} />
        </div>
        <ErrorLine error={form.serverLine} />
        <Button type="submit" tone="primary" size="pill" block busy={form.busy} disabled={!form.valid}>
          Create admin
        </Button>
      </form>
    </Standalone>
  );
}

/** Asks for a link to choose a new password. The answer is the same whoever is asked about. */
export function ForgotPassword() {
  useTitle("Forgot password");
  const [sent, setSent] = useState(false);
  const form = useForm({
    initial: { login: "" },
    required: { login: "Enter your username or email." },
  });
  if (sent) {
    return (
      <Standalone art>
        <div className="standalone-card">
          <div className="result-head">
            <span className="result-pic">
              <Icon name="mail" size={20} />
            </span>
            <div>
              <ResultTitle>Check your email</ResultTitle>
              <p className="result-line">If {form.values.login.trim()} has an account with a confirmed address, a link to choose a new password is on its way. It works for an hour.</p>
            </div>
          </div>
          <a href={paths.signin()} className="btn btn-secondary btn-pill btn-block" onClick={(e) => linkClick(e, paths.signin())}>
            <span>Back to sign in</span>
          </a>
        </div>
      </Standalone>
    );
  }
  return (
    <Standalone art>
      <form
        className="standalone-card"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async (v) => {
            await forgotPassword({ login: v.login.trim() });
            setSent(true);
          });
        }}
      >
        <h1 className="standalone-title">Forgot password</h1>
        <div className="standalone-form">
          <TextField label="Username or email" autoComplete="username" autoFocus autoCapitalize="off" spellCheck={false} {...form.field("login")} />
        </div>
        <ErrorLine error={form.serverLine} />
        <Button type="submit" tone="primary" size="pill" block busy={form.busy} disabled={!form.valid}>
          Send link
        </Button>
        <p className="standalone-foot">
          <a href={paths.signin()} onClick={(e) => linkClick(e, paths.signin())}>
            Back to sign in
          </a>
        </p>
      </form>
    </Standalone>
  );
}

/** Opened from the link mailed to a new address. A click confirms it, so a mail scanner that only
 * fetches the page changes nothing. */
export function ConfirmEmail({ token, signedIn }: { token: string; signedIn: boolean }) {
  useTitle("Confirm email");
  const { refresh } = useSession();
  const [done, setDone] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const next = signedIn ? paths.account() : paths.signin();
  if (done) {
    return (
      <Standalone>
        <div className="standalone-card">
          <div className="result-head">
            <span className="result-pic">
              <Icon name="mail" size={20} />
              <span className="result-check">
                <Icon name="check" size={10} stroke={3} />
              </span>
            </span>
            <div>
              <ResultTitle>Email confirmed</ResultTitle>
              <p className="result-line">Quark now writes to {done}.</p>
            </div>
          </div>
          <a href={next} className="btn btn-secondary btn-pill btn-block" onClick={(e) => linkClick(e, next)}>
            <span>{signedIn ? "Go to account" : "Sign in"}</span>
          </a>
        </div>
      </Standalone>
    );
  }
  const gone = error instanceof ApiError && error.status === 409;
  return (
    <Standalone>
      <div className="standalone-card">
        <h1 className="standalone-title">{gone ? "This link has ended" : "Confirm your email"}</h1>
        <div className="standalone-line">
          {gone ? "Links to confirm an address work once, for 30 minutes. Change it again from your account page." : "Your new address takes effect once you confirm it."}
        </div>
        {gone ? null : <ErrorLine error={error} />}
        {gone ? (
          <a href={next} className="btn btn-secondary btn-pill btn-block" onClick={(e) => linkClick(e, next)}>
            <span>{signedIn ? "Go to account" : "Sign in"}</span>
          </a>
        ) : (
          <Button
            tone="primary"
            size="pill"
            block
            busy={busy}
            onClick={async () => {
              setBusy(true);
              setError(null);
              try {
                const r = await confirmEmail({ token });
                setDone(r.email);
                if (signedIn) {
                  void refresh();
                }
              } catch (e) {
                setError(e);
              } finally {
                setBusy(false);
              }
            }}
          >
            Confirm
          </Button>
        )}
      </div>
    </Standalone>
  );
}

export function AcceptInvite({ token }: { token: string }) {
  const { signedIn } = useSession();
  const invite = useResource((signal) => getInvite(token, { signal }), [token]);
  const reset = invite.data?.kind === "reset" || location.pathname.startsWith("/reset/");
  useTitle(reset ? "Choose a new password" : "Accept invite");
  const form = useForm({
    initial: { display_name: "", password: "" },
    required: { password: "Choose a password." },
    rules: { display_name: (v) => displayNameError(v), password: (v) => newPasswordError(v) },
  });

  if (invite.loading) {
    return (
      <Standalone art>
        <div className="standalone-card" aria-busy="true">
          <Spinner size={16} />
        </div>
      </Standalone>
    );
  }
  if (invite.error || !invite.data) {
    const gone = invite.error instanceof ApiError && (invite.error.status === 404 || invite.error.status === 409 || invite.error.status === 410 || invite.error.status === 401);
    return (
      <Standalone art>
        <div className="standalone-card">
          <h1 className="standalone-title">{gone ? (reset ? "This link has ended" : "This invite has ended") : "This link didn't load"}</h1>
          <div className="standalone-line">
            {gone ? (
              reset ? (
                "Links to choose a new password work once. Ask for a new one."
              ) : (
                "Invite links work once and for 7 days. Ask the admin who invited you for a fresh link."
              )
            ) : (
              <ErrorLine error={invite.error} />
            )}
          </div>
          {gone ? (
            reset ? (
              <a href={paths.forgot()} className="btn btn-primary btn-pill btn-block" onClick={(e) => linkClick(e, paths.forgot())}>
                <span>Get a new link</span>
              </a>
            ) : (
              <a href={paths.signin()} className="btn btn-secondary btn-pill btn-block" onClick={(e) => linkClick(e, paths.signin())}>
                <span>Sign in</span>
              </a>
            )
          ) : (
            <Button tone="primary" size="pill" block icon="refresh" onClick={() => void invite.reload()}>
              Try again
            </Button>
          )}
        </div>
      </Standalone>
    );
  }
  const inv = invite.data;
  return (
    <Standalone art>
      <form
        className="standalone-card"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async (v) => {
            const me = await acceptInvite({ token, password: v.password, display_name: v.display_name.trim() || null });
            signedIn(me);
            navigate(paths.overview(), { replace: true });
          });
        }}
      >
        {reset ? (
          <>
            <h1 className="standalone-title">New password</h1>
            <p className="standalone-line">
              For <span className="mono">{inv.username}</span>. Your other sessions end when you save it.
            </p>
          </>
        ) : (
          <>
            <h1 className="standalone-title">
              Join as <span className="mono">{inv.username}</span>
            </h1>
            <p className="standalone-line">
              Invited by {inv.created_by}. The link ends <RelativeTime at={inv.expires_at} kind="until" />.
            </p>
          </>
        )}
        <div className="standalone-form">
          {reset ? (
            <input type="text" name="username" autoComplete="username" value={inv.username} readOnly hidden />
          ) : (
            <TextField label="Display name" autoComplete="name" placeholder="Optional" autoFocus {...form.field("display_name")} />
          )}
          <PasswordField label="Password" autoComplete="new-password" autoFocus={reset} hint={`At least ${PASSWORD_MIN} characters.`} {...form.field("password")} />
        </div>
        <ErrorLine error={form.serverLine} />
        <Button type="submit" tone="primary" size="pill" block busy={form.busy} disabled={!form.valid}>
          {reset ? "Save password" : "Create account"}
        </Button>
      </form>
    </Standalone>
  );
}

const SCOPE_NAME: Record<Scope, string> = { read: "read", write: "write", admin: "admin", registry: "registry" };

/** Approve or deny a CLI sign-in. Only reached signed in: the app sends people to sign in first. */
export function Device() {
  useTitle("Approve sign-in");
  const code = new URLSearchParams(location.search).get("code")?.trim().toUpperCase() ?? "";
  const [entered, setEntered] = useState(code);
  const [decided, setDecided] = useState<"approved" | "denied" | null>(null);
  const [busy, setBusy] = useState<"approve" | "deny" | null>(null);
  const [error, setError] = useState<unknown>(null);
  const req = useResource(code ? (signal) => getDeviceRequest(code, { signal }) : null, [code]);

  if (!code) {
    return (
      <Standalone>
        <form
          className="standalone-card"
          onSubmit={(e) => {
            e.preventDefault();
            if (entered.trim()) {
              navigate(paths.device(entered.trim().toUpperCase()), { replace: true });
            }
          }}
        >
          <h1 className="standalone-title">Approve a sign-in</h1>
          <p className="standalone-line">Enter the code your terminal shows after quark login.</p>
          <TextField label="Code" mono autoFocus autoComplete="off" value={entered} onChange={(v) => setEntered(v.toUpperCase())} />
          <Button type="submit" tone="primary" size="pill" block disabled={!entered.trim()}>
            Continue
          </Button>
        </form>
      </Standalone>
    );
  }

  const decide = async (approve: boolean) => {
    setBusy(approve ? "approve" : "deny");
    setError(null);
    try {
      await decideDevice({ user_code: code, approve });
      setDecided(approve ? "approved" : "denied");
    } catch (e) {
      setError(e);
    } finally {
      setBusy(null);
    }
  };

  if (decided) {
    return (
      <Standalone>
        <div className="standalone-card">
          <div className="result-head">
            <span className="result-pic">
              <Icon name={decided === "approved" ? "terminal-2" : "ban"} size={20} />
              {decided === "approved" ? (
                <span className="result-check">
                  <Icon name="check" size={10} stroke={3} />
                </span>
              ) : null}
            </span>
            <div>
              <ResultTitle>{decided === "approved" ? "Sign-in approved" : "Sign-in denied"}</ResultTitle>
              <p className="result-line">{decided === "approved" ? "Go back to your terminal; it is signed in now." : "Your terminal will say the sign-in was refused."}</p>
            </div>
          </div>
          <a href={paths.overview()} className="btn btn-secondary btn-pill btn-block">
            <span>Go to overview</span>
          </a>
        </div>
      </Standalone>
    );
  }

  if (req.loading) {
    return (
      <Standalone>
        <div className="standalone-card" aria-busy="true">
          <Spinner size={16} />
        </div>
      </Standalone>
    );
  }
  if (req.error || !req.data) {
    const gone = req.error instanceof ApiError && (req.error.status === 404 || req.error.status === 410);
    return (
      <Standalone>
        <div className="standalone-card">
          <h1 className="standalone-title">{gone ? "This code has ended" : "This sign-in didn't load"}</h1>
          <div className="standalone-line">{gone ? "Codes last a few minutes. Run quark login again for a new one." : <ErrorLine error={req.error} />}</div>
          <Button tone="primary" size="pill" block icon="refresh" onClick={() => (gone ? navigate(paths.device(), { replace: true }) : void req.reload())}>
            {gone ? "Enter another code" : "Try again"}
          </Button>
        </div>
      </Standalone>
    );
  }
  const r = req.data;
  return (
    <Standalone>
      <div className="standalone-card">
        <h1 className="standalone-title">Approve sign-in?</h1>
        <p className="standalone-line">
          {r.client_name} wants to act as you with {r.scopes.map((s) => SCOPE_NAME[s]).join(", ")} access. Only approve a code your own terminal shows.
        </p>
        <p className="standalone-code">{r.user_code}</p>
        <ErrorLine error={error} />
        <div className="btn-row">
          <Button size="pill" busy={busy === "deny"} disabled={busy !== null} onClick={() => void decide(false)}>
            Deny
          </Button>
          <Button tone="primary" size="pill" busy={busy === "approve"} disabled={busy !== null} onClick={() => void decide(true)}>
            Approve
          </Button>
        </div>
        <p className="standalone-foot">
          The code ends <RelativeTime at={r.expires_at} kind="until" />.
        </p>
      </div>
    </Standalone>
  );
}
