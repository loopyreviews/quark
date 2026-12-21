// People: everyone with an account, their role, status, this week's and month's units against
// their limits and when they were last seen. Admins add people here, with an invite link to send
// or a first password.
import { useMemo, useRef, useState } from "react";
import { newIdempotencyKey } from "../../api/client.ts";
import { createUser, listUserUsage } from "../../api/endpoints.ts";
import type { CreatedUser, Delivery, Role, User, UserUsage } from "../../api/types.ts";
import { ago } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { displayNameError, newPasswordError, optionalEmailError, usernameError } from "../../lib/validation.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { Avatar, Button, CopyButton } from "../../ui/controls.tsx";
import { PasswordField, Picker, SearchField, Segmented, TextField } from "../../ui/fields.tsx";
import { useForm } from "../../ui/form.ts";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Modal } from "../../ui/overlay.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton } from "../../ui/page.tsx";
import { useNow } from "../../ui/RelativeTime.tsx";
import { WindowCell } from "../usage/parts.tsx";
import { AdminOnly, DisabledBadge, ROLE_OPTIONS, RoleBadge, allUsers } from "./parts.tsx";

/** The one line under an invite's heading: what happened to the email, and what to do next. */
export function inviteLine(username: string, url: string | undefined, email: Delivery | undefined, reset = false): string {
  if (!url) {
    return `${username} can sign in with the password you chose.`;
  }
  const what = reset ? "choose a new password" : "choose a password";
  switch (email?.status) {
    case "sent":
      return `Emailed to ${email.to}. The link below works once, for 7 days.`;
    case "failed":
      return `The email to ${email.to} didn't send, so send ${username} the link below yourself.`;
    case "no_address":
      return `${username} has no email address, so send them the link below to ${what}.`;
    default:
      return `Send ${username} the link below to ${what}. It works once, for 7 days.`;
  }
}

/** The result of an invite: the person's picture with a check, what happened, and the link. */
export function InviteResult({
  user,
  url,
  title,
  email,
  reset,
}: {
  user: Pick<User, "username" | "display_name" | "avatar_url">;
  url?: string;
  title: string;
  email?: Delivery;
  reset?: boolean;
}) {
  return (
    <div className="stack">
      <div className="result-head">
        <span className="result-pic is-avatar">
          <Avatar name={user.display_name || user.username} seed={user.username} src={user.avatar_url} size={44} />
          <span className="result-check">
            <Icon name="check" size={10} stroke={3} />
          </span>
        </span>
        <div>
          <h2 className="result-title">{title}</h2>
          <p className="result-line">{inviteLine(user.username, url, email, reset)}</p>
        </div>
      </div>
      {url ? (
        <div className="secret-row">
          <span className="secret-text">{url}</span>
          <CopyButton text={url} tone="primary" />
        </div>
      ) : null}
      {email?.status === "failed" ? <p className="field-error mail-reply">{email.error}</p> : null}
    </div>
  );
}

function AddPerson({ open, onClose, onCreated }: { open: boolean; onClose: () => void; onCreated: (u: User) => void }) {
  const key = useRef(newIdempotencyKey());
  const [created, setCreated] = useState<CreatedUser | null>(null);
  const form = useForm<{ username: string; display_name: string; email: string; role: Role; access: "invite" | "password"; password: string }>({
    initial: { username: "", display_name: "", email: "", role: "member", access: "invite", password: "" },
    required: { username: "Choose a username." },
    rules: {
      username: (v) => usernameError(v),
      display_name: (v) => (v.trim() ? displayNameError(v) : null),
      email: (v) => optionalEmailError(v),
      password: (v, all) => (all.access === "password" ? (v ? newPasswordError(v) : "Choose a first password.") : null),
    },
  });
  const close = () => {
    onClose();
    window.setTimeout(() => {
      setCreated(null);
      form.reset();
      key.current = newIdempotencyKey();
    }, 200);
  };
  if (created) {
    return (
      <Modal
        open={open}
        onClose={close}
        srTitle={created.invite_url ? "Invite created" : "Account created"}
        width={480}
        footer={
          <>
            <Button size="pill" onClick={() => navigate(paths.person(created.user.username))}>
              Open
            </Button>
            <Button tone="primary" size="pill" onClick={close}>
              Done
            </Button>
          </>
        }
      >
        <InviteResult user={created.user} url={created.invite_url} email={created.invite_email} title={created.invite_url ? "Invite created" : "Account created"} />
      </Modal>
    );
  }
  return (
    <Modal
      open={open}
      onClose={close}
      title="Add person"
      width={480}
      locked={form.busy}
      footer={
        <>
          <Button size="pill" onClick={close} disabled={form.busy}>
            Cancel
          </Button>
          <Button
            tone="primary"
            size="pill"
            busy={form.busy}
            disabled={!form.valid}
            onClick={() =>
              void form.submit(async (v) => {
                const res = await createUser(
                  {
                    username: v.username,
                    display_name: v.display_name.trim() || null,
                    email: v.email.trim() || null,
                    role: v.role,
                    password: v.access === "password" ? v.password : null,
                  },
                  key.current,
                );
                setCreated(res);
                onCreated(res.user);
              })
            }
          >
            Add
          </Button>
        </>
      }
    >
      <div className="stack is-form">
        <TextField label="Username" placeholder="grace" mono autoComplete="off" {...form.field("username")} />
        <TextField label="Name" placeholder="Grace Hopper" {...form.field("display_name")} />
        <TextField label="Email" placeholder="grace@example.com" autoComplete="off" {...form.field("email")} />
        <Picker label="Role" showLabel value={form.values.role} onChange={(v) => form.set("role", v)} options={ROLE_OPTIONS} />
        <div className="field">
          <span className="field-label">Sign-in</span>
          <Segmented
            block
            quiet
            label="Sign-in"
            value={form.values.access}
            onChange={(v) => form.set("access", v)}
            options={[
              { value: "invite", label: "Invite link", icon: "link" },
              { value: "password", label: "Password", icon: "key" },
            ]}
          />
        </div>
        {form.values.access === "password" ? <PasswordField label="First password" autoComplete="new-password" {...form.field("password")} /> : null}
        <ErrorLine error={form.serverLine} />
      </div>
    </Modal>
  );
}

function lastSeen(u: User, now: number): string {
  return u.last_seen_at ? `seen ${ago(u.last_seen_at, now)}` : "never signed in";
}

function PersonRow({ u, usage, me }: { u: User; usage?: UserUsage; me: string }) {
  const now = useNow();
  return (
    <Row
      href={paths.person(u.username)}
      mine={u.username === me}
      lead={<Avatar name={u.display_name || u.username} seed={u.username} src={u.avatar_url} size={28} />}
      name={u.display_name || u.username}
      line={
        <>
          <RoleBadge role={u.role} />
          {u.status === "disabled" ? <DisabledBadge /> : null}
        </>
      }
      sub={
        <>
          <span className="mono">{u.username}</span> · {lastSeen(u, now)}
        </>
      }
      end={
        usage ? (
          <span className="usage-pair">
            <span>
              <span className="soft">Week </span>
              <WindowCell w={usage.week} />
            </span>
            <span>
              <span className="soft">Month </span>
              <WindowCell w={usage.month} />
            </span>
          </span>
        ) : null
      }
    />
  );
}

function PeopleList() {
  const me = useMe();
  const [query, setQuery] = useState("");
  const [adding, setAdding] = useState(false);
  const users = useResource((signal) => allUsers(signal), [], { live: { topics: ["user"] } });
  const usage = useResource((signal) => listUserUsage({ signal }), [], { live: { topics: ["usage", "user"] } });
  const byName = useMemo(() => new Map((usage.data ?? []).map((u) => [u.username, u])), [usage.data]);
  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = (users.data ?? []).filter((u) => !q || u.username.includes(q) || u.display_name.toLowerCase().includes(q) || (u.email ?? "").toLowerCase().includes(q));
    // Admins first, then by name; disabled people last.
    const rank = (u: User) => (u.status === "disabled" ? 3 : u.role === "admin" ? 0 : u.role === "member" ? 1 : 2);
    return list.sort((a, b) => rank(a) - rank(b) || (a.display_name || a.username).localeCompare(b.display_name || b.username));
  }, [users.data, query]);

  return (
    <Page>
      <PageHeader title="People">
        <Button tone="primary" icon="user-plus" onClick={() => setAdding(true)}>
          Add
        </Button>
      </PageHeader>
      <div className="toolbar">
        <SearchField label="Search people" value={query} onChange={setQuery} width={280} />
      </div>
      <Card clip>
        {users.loading ? (
          <RowsSkeleton rows={6} />
        ) : users.error ? (
          <ErrorState error={users.error} onRetry={() => void users.reload()} />
        ) : shown.length ? (
          <Rows label="People">
            {shown.map((u) => (
              <PersonRow key={u.username} u={u} usage={byName.get(u.username)} me={me.user.username} />
            ))}
          </Rows>
        ) : (
          <EmptyState compact icon="users" title={query ? "No one matches" : "No one yet"} />
        )}
      </Card>
      <AddPerson open={adding} onClose={() => setAdding(false)} onCreated={(u) => users.set((prev) => (prev ? [...prev.filter((x) => x.username !== u.username), u] : [u]))} />
    </Page>
  );
}

export function People() {
  return (
    <AdminOnly title="People">
      <PeopleList />
    </AdminOnly>
  );
}
