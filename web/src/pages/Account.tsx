// The person's own page: who they are and what their role allows, their email address (a new one
// waits for the link mailed to it when the server sends email), their password, and their API
// tokens (create with the secret shown once, revoke with a confirm).
import { useState } from "react";
import { cancelEmailChange, changeEmail, changePassword, createToken, listTokens, removeAvatar, revokeToken, setAvatar } from "../api/endpoints.ts";
import { newIdempotencyKey } from "../api/client.ts";
import { PASSWORD_MIN, type CreatedToken, type PendingEmail, type Scope, type Token } from "../api/types.ts";
import { cu, durationSpec, left, shortDate } from "../lib/format.ts";
import { PRIORITY_NAME } from "../lib/jobs.ts";
import { useResource } from "../lib/resource.ts";
import { emailError, nameError, newPasswordError } from "../lib/validation.ts";
import { useInfo, useMe, useSession } from "../session.tsx";
import { useTitle } from "../shell/frame.tsx";
import { AvatarCrop, usePictureFile, type OpenedPicture } from "../ui/AvatarCrop.tsx";
import { Avatar, Badge, Button, Chips, CopyButton, MonoPill } from "../ui/controls.tsx";
import { CheckRow, PasswordField, Picker, TextField } from "../ui/fields.tsx";
import { useForm } from "../ui/form.ts";
import { Icon } from "../ui/icons/Icon.tsx";
import { Modal, useToast } from "../ui/overlay.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Kv, Page, PageHeader, Row, Rows, RowsSkeleton, Section, SettingRow, Settings } from "../ui/page.tsx";
import { RelativeTime, useNow } from "../ui/RelativeTime.tsx";

const SCOPES: { value: Scope; title: string; desc: string; admin?: boolean }[] = [
  { value: "read", title: "Read", desc: "See jobs, services, logs and usage." },
  { value: "write", title: "Write", desc: "Submit, change and cancel work." },
  { value: "registry", title: "Registry", desc: "Push and pull images, nothing else." },
  { value: "admin", title: "Admin", desc: "Manage users and settings.", admin: true },
];

const EXPIRY = [
  { value: "7d", title: "7 days", desc: "For a short task." },
  { value: "30d", title: "30 days", desc: "The default." },
  { value: "90d", title: "90 days", desc: "For a long-running script." },
  { value: "never", title: "Never", desc: "Lasts until you revoke it." },
];

/** Change or remove your own picture: choose a file, crop it, save. */
function usePictureActions() {
  const me = useMe();
  const { refresh } = useSession();
  const username = me.user.username;
  const [picture, setPicture] = useState<OpenedPicture | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [removing, setRemoving] = useState(false);
  const file = usePictureFile(
    (p) => {
      setError(null);
      setPicture(p);
    },
    (message) => setError(message),
  );
  const close = () => {
    const open = picture;
    setPicture(null);
    // Let go of the file after the exit fade, so the picture does not blink out mid-fade.
    window.setTimeout(() => open?.release(), 200);
  };
  const save = async (blob: Blob) => {
    await setAvatar(username, blob);
    await refresh();
    close();
  };
  const remove = async () => {
    setRemoving(true);
    setError(null);
    try {
      await removeAvatar(username);
      await refresh();
    } catch (e) {
      setError(e);
    } finally {
      setRemoving(false);
    }
  };
  const dialog = (
    <>
      {file.element}
      <AvatarCrop picture={picture} onClose={close} onSave={save} />
    </>
  );
  return { choose: () => file.choose(), remove, removing, error, dialog };
}

function Profile() {
  const me = useMe();
  const u = me.user;
  const p = u.policy;
  const pic = usePictureActions();
  return (
    <Card>
      <div className="card-pad profile-head">
        <Avatar name={u.display_name || u.username} seed={u.username} src={u.avatar_url} size={72} />
        <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 16 }}>
            {u.display_name || u.username}
            <Badge tone={u.role === "admin" ? "red" : u.role === "viewer" ? "grey" : "blue"} icon={u.role === "admin" ? "shield" : "user"}>
              {u.role.toUpperCase()}
            </Badge>
          </div>
          <span className="soft">
            <span className="mono">{u.username}</span>
            {u.email ? <> · {u.email}</> : null} · joined {shortDate(u.created_at)}
          </span>
          <div className="profile-actions">
            <Button icon={u.avatar_url ? "photo" : "upload"} onClick={pic.choose}>
              {u.avatar_url ? "Change" : "Upload picture"}
            </Button>
            {u.avatar_url ? (
              <Button tone="danger" busy={pic.removing} onClick={() => void pic.remove()}>
                Remove
              </Button>
            ) : null}
          </div>
          <ErrorLine error={pic.error} />
        </div>
        {pic.dialog}
      </div>
      <div className="card-pad" style={{ borderTop: "1px solid var(--line)" }}>
        <Kv
          items={[
            ["Weekly limit", p.cu_weekly != null ? `${cu(p.cu_weekly)} CU` : "None"],
            ["Monthly limit", p.cu_monthly != null ? `${cu(p.cu_monthly)} CU` : "None"],
            ["Per worker", `${p.max_cpu} CPU · ${p.max_memory} memory · ${p.max_gpu} GPU`],
            ["Jobs", `${p.max_workers} workers each, ${p.max_running_jobs} running and ${p.max_queued_jobs} queued at once`],
            ["Time limit", durationSpec(p.max_runtime)],
            ["Priority", `Up to ${PRIORITY_NAME[p.max_priority].toLowerCase()}`],
            ["Pools", p.pools ? <Chips items={p.pools} /> : "Every pool"],
          ]}
        />
      </div>
    </Card>
  );
}

/** Changing one's own address: the new address and the password, then a result. */
function ChangeEmailModal({ open, onClose, current, confirming }: { open: boolean; onClose: () => void; current?: string; confirming?: string }) {
  const { refresh } = useSession();
  const [pending, setPending] = useState<PendingEmail | null>(null);
  const form = useForm({
    initial: { email: confirming ?? "", password: "" },
    required: { email: "Enter an email address.", password: "Enter your password." },
    rules: { email: (v) => emailError(v) },
  });
  const close = () => {
    onClose();
    window.setTimeout(() => {
      setPending(null);
      form.reset();
    }, 200);
  };
  if (pending) {
    return (
      <Modal
        open={open}
        onClose={close}
        srTitle="Check your email"
        width={460}
        footer={
          <Button tone="primary" size="pill" block onClick={close}>
            Done
          </Button>
        }
      >
        <div className="result-head">
          <span className="result-pic">
            <Icon name="mail" size={20} />
          </span>
          <div>
            <h2 className="result-title">Check your email</h2>
            <p className="result-line">
              Open the link sent to {pending.email} within 30 minutes.{current ? ` Until then Quark writes to ${current}.` : ""}
            </p>
          </div>
        </div>
      </Modal>
    );
  }
  return (
    <Modal
      open={open}
      onClose={close}
      title={confirming ? "Confirm email" : current ? "Change email" : "Add email"}
      width={460}
      locked={form.busy}
      footer={
        <>
          <Button size="pill" block onClick={close} disabled={form.busy}>
            Cancel
          </Button>
          <Button
            tone="primary"
            size="pill"
            block
            busy={form.busy}
            disabled={!form.valid}
            onClick={() =>
              void form.submit(async (v) => {
                const r = await changeEmail({ email: v.email.trim(), password: v.password });
                await refresh();
                if (r.status === "pending") {
                  setPending({ email: r.email, expires_at: r.expires_at });
                } else {
                  close();
                }
              })
            }
          >
            Continue
          </Button>
        </>
      }
    >
      <div className="stack is-form">
        <TextField
          label={confirming ? "Email" : "New email"}
          type="email"
          placeholder="you@example.com"
          autoComplete="email"
          autoFocus={!confirming}
          {...form.field("email")}
        />
        <PasswordField label="Password" autoComplete="current-password" autoFocus={!!confirming} {...form.field("password")} />
        <ErrorLine error={form.serverLine} />
      </div>
    </Modal>
  );
}

function Email() {
  const me = useMe();
  const info = useInfo();
  const { refresh } = useSession();
  const now = useNow();
  const [changing, setChanging] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const u = me.user;
  const on = info.features.email === true;
  const pending = me.pending_email && Date.parse(me.pending_email.expires_at) > now ? me.pending_email : undefined;
  const unconfirmed = on && !!u.email && u.email_confirmed === false;
  return (
    <Card>
      <Settings>
        <SettingRow name="Address" why={unconfirmed ? "Unconfirmed: no password resets." : undefined}>
          <span className="setting-inline">
            {u.email ? <span className="setting-value">{u.email}</span> : <span className="setting-value soft">None</span>}
            <Button size="chip" onClick={() => setChanging(true)}>
              {unconfirmed ? "Confirm" : u.email ? "Change" : "Add"}
            </Button>
          </span>
        </SettingRow>
        {pending ? (
          <SettingRow name="Pending" why="Takes effect from the link mailed to it.">
            <span className="setting-inline">
              <span className="setting-value">
                {pending.email} <span className="soft">· {left(pending.expires_at, now)}</span>
              </span>
              <Button
                size="chip"
                busy={cancelling}
                onClick={async () => {
                  setCancelling(true);
                  setError(null);
                  try {
                    await cancelEmailChange();
                    await refresh();
                  } catch (e) {
                    setError(e);
                  } finally {
                    setCancelling(false);
                  }
                }}
              >
                Cancel
              </Button>
            </span>
            {error ? <ErrorLine error={error} /> : null}
          </SettingRow>
        ) : null}
      </Settings>
      <ChangeEmailModal
        key={`${u.email ?? ""}-${unconfirmed}`}
        open={changing}
        onClose={() => setChanging(false)}
        current={unconfirmed ? undefined : u.email}
        confirming={unconfirmed ? u.email : undefined}
      />
    </Card>
  );
}

function Password() {
  const [done, setDone] = useState(false);
  const form = useForm({
    initial: { current: "", next: "" },
    required: { current: "Enter your current password.", next: "Choose a new password." },
    rules: { next: (v: string, all) => newPasswordError(v) ?? (v && v === all.current ? "Choose a password different from the current one." : null) },
    paths: { next: "new" },
  });
  return (
    <Card>
      <form
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          setDone(false);
          void form.submit(async (v) => {
            await changePassword({ current: v.current, new: v.next });
            form.reset();
            setDone(true);
          });
        }}
      >
        <Settings>
          <SettingRow name="Current password">
            <PasswordField aria-label="Current password" autoComplete="current-password" {...form.field("current")} />
          </SettingRow>
          <SettingRow name="New password" why={`At least ${PASSWORD_MIN} characters. Other sessions stay signed in.`}>
            <PasswordField aria-label="New password" autoComplete="new-password" {...form.field("next")} />
          </SettingRow>
        </Settings>
        <div className="card-pad" style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 12, borderTop: "1px solid var(--line)" }}>
          {form.serverLine ? <ErrorLine error={form.serverLine} /> : null}
          {done ? (
            <span style={{ display: "inline-flex", alignItems: "center", gap: 6, color: "var(--ok)" }}>
              <Icon name="check" size={14} stroke={2.2} /> Password changed
            </span>
          ) : null}
          <Button type="submit" tone="primary" busy={form.busy} disabled={!form.valid}>
            Change password
          </Button>
        </div>
      </form>
    </Card>
  );
}

function CreateTokenModal({ open, onClose, onCreated, admin }: { open: boolean; onClose: () => void; onCreated: (t: CreatedToken) => void; admin: boolean }) {
  const [created, setCreated] = useState<CreatedToken | null>(null);
  const [key] = useState(() => newIdempotencyKey());
  const form = useForm<{ name: string; scopes: Scope[]; expires: string }>({
    initial: { name: "", scopes: ["read", "write"], expires: "30d" },
    required: { name: "Name the token.", scopes: "Pick at least one scope." },
    rules: { name: (v) => nameError("Name", v.trim()) },
  });
  const close = () => {
    onClose();
    // Clear after the exit fade so the secret never flashes back into a reopened form.
    window.setTimeout(() => {
      setCreated(null);
      form.reset();
    }, 200);
  };
  if (created) {
    return (
      <Modal
        open={open}
        onClose={close}
        srTitle="Token created"
        width={460}
        footer={
          <Button tone="primary" size="pill" block onClick={close}>
            Done
          </Button>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
          <div className="result-head">
            <span className="result-pic">
              <Icon name="key" size={20} />
              <span className="result-check">
                <Icon name="check" size={10} stroke={3} />
              </span>
            </span>
            <div>
              <h2 className="result-title">Token created</h2>
              <p className="result-line">Copy it now. You won't see it again.</p>
            </div>
          </div>
          <div className="secret-row">
            <span className="secret-text">{created.secret}</span>
            <CopyButton text={created.secret} tone="primary" />
          </div>
        </div>
      </Modal>
    );
  }
  const toggle = (s: Scope, on: boolean) => form.set("scopes", on ? [...form.values.scopes, s] : form.values.scopes.filter((x) => x !== s));
  return (
    <Modal
      open={open}
      onClose={close}
      title="New token"
      width={460}
      locked={form.busy}
      footer={
        <>
          <Button size="pill" block onClick={close} disabled={form.busy}>
            Cancel
          </Button>
          <Button
            tone="primary"
            size="pill"
            block
            busy={form.busy}
            disabled={!form.valid}
            onClick={() =>
              void form.submit(async (v) => {
                const t = await createToken(
                  { name: v.name.trim(), scopes: v.scopes, expires_in: v.expires === "never" ? null : v.expires },
                  key,
                );
                setCreated(t);
                onCreated(t);
              })
            }
          >
            Create
          </Button>
        </>
      }
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <TextField label="Name" placeholder="laptop-cli" {...form.field("name")} />
        <div className="field">
          <span className="field-label">Scopes</span>
          <div style={{ display: "flex", flexDirection: "column", gap: 4, padding: "0 2px" }}>
            {SCOPES.filter((s) => !s.admin || admin).map((s) => (
              <CheckRow key={s.value} checked={form.values.scopes.includes(s.value)} onChange={(on) => toggle(s.value, on)} title={s.title} desc={s.desc} />
            ))}
          </div>
          {form.errorOf("scopes") ? <span className="field-error">{form.errorOf("scopes")}</span> : null}
        </div>
        <Picker label="Expires" showLabel value={form.values.expires} onChange={(v) => form.set("expires", v)} options={EXPIRY} />
        <ErrorLine error={form.serverLine} />
      </div>
    </Modal>
  );
}

function TokenRow({ token, onRevoke }: { token: Token; onRevoke: () => void }) {
  const now = useNow();
  const expired = token.expires_at ? Date.parse(token.expires_at) <= now : false;
  return (
    <Row
      name={token.name}
      line={<MonoPill>{token.prefix}…</MonoPill>}
      sub={
        <>
          Created <RelativeTime at={token.created_at} />
          {" · "}
          {token.last_used_at ? (
            <>
              used <RelativeTime at={token.last_used_at} />
            </>
          ) : (
            "never used"
          )}
        </>
      }
      end={
        <>
          <Chips items={token.scopes} />
          {token.expires_at ? <span className={`row-figure ${expired ? "" : "soft"}`}>{left(token.expires_at, now)}</span> : null}
          <Button tone="danger" size="chip" onClick={onRevoke}>
            Revoke
          </Button>
        </>
      }
    />
  );
}

function Tokens() {
  const me = useMe();
  const toast = useToast();
  const tokens = useResource((signal) => listTokens({ signal }), []);
  const [creating, setCreating] = useState(false);
  const [revoking, setRevoking] = useState<Token | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);

  const revoke = async () => {
    if (!revoking) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await revokeToken(revoking.id);
      tokens.set((p) => (p ? { ...p, items: p.items.filter((t) => t.id !== revoking.id) } : p));
      setRevoking(null);
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Section
      id="tokens"
      title="API tokens"
      action={
        <Button tone="primary" icon="plus" size="chip" onClick={() => setCreating(true)}>
          New token
        </Button>
      }
    >
      <Card clip>
        {tokens.loading ? (
          <RowsSkeleton rows={3} lead={false} />
        ) : tokens.error ? (
          <ErrorState error={tokens.error} onRetry={() => void tokens.reload()} />
        ) : tokens.data?.items.length ? (
          <Rows label="API tokens">
            {tokens.data.items.map((t) => (
              <TokenRow key={t.id} token={t} onRevoke={() => setRevoking(t)} />
            ))}
          </Rows>
        ) : (
          <EmptyState compact icon="key" title="No tokens" line="The CLI signs in with quark login. Make a token for scripts, CI and docker login." />
        )}
      </Card>
      <CreateTokenModal
        open={creating}
        admin={me.user.role === "admin"}
        onClose={() => setCreating(false)}
        onCreated={(t) => {
          const { secret: _secret, ...plain } = t;
          tokens.set((p) => (p ? { ...p, items: [plain, ...p.items] } : { items: [plain] }));
        }}
      />
      <Modal
        open={revoking !== null}
        onClose={() => !busy && setRevoking(null)}
        title={revoking ? `Revoke ${revoking.name}?` : ""}
        line="Anything using it stops working at once. This can't be undone."
        locked={busy}
        footer={
          <>
            <Button size="pill" block disabled={busy} onClick={() => setRevoking(null)}>
              Cancel
            </Button>
            <Button tone="danger" size="pill" block busy={busy} onClick={() => void revoke().catch(() => toast({ kind: "error", message: "The token wasn't revoked. Try again." }))}>
              Revoke token
            </Button>
          </>
        }
      >
        {error ? <ErrorLine error={error} /> : undefined}
      </Modal>
    </Section>
  );
}

export function Account() {
  useTitle("Account");
  return (
    <Page>
      <PageHeader title="Account" />
      <Profile />
      <Section title="Email">
        <Email />
      </Section>
      <Section title="Password">
        <Password />
      </Section>
      <Tokens />
    </Page>
  );
}
