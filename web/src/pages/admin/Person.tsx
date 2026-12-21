// One person, for admins: their usage against their limits, their account (role, name, email),
// every field of their policy with where it comes from, a fresh invite link, and disabling or
// deleting the account with what each will stop spelled out first.
import { useState } from "react";
import { ApiError } from "../../api/client.ts";
import { deleteUser, getSettings, getUsage, getUser, inviteUser, removeAvatar, updateUser } from "../../api/endpoints.ts";
import type { Invite, Policy, PolicyPatch, User } from "../../api/types.ts";
import { ago, dateTime } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { displayNameError, optionalEmailError } from "../../lib/validation.ts";
import { navigate, paths } from "../../router.ts";
import { useTitle } from "../../shell/frame.tsx";
import { AutoPicker, AutoTextField, saveError, useSaveQueue } from "../../ui/AutoSave.tsx";
import { Avatar, Button, IconButton } from "../../ui/controls.tsx";
import { Menu, MenuRow, Modal, useMenu, useToast } from "../../ui/overlay.tsx";
import { Bone, Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Section, SettingRow, Settings } from "../../ui/page.tsx";
import { WindowMeter } from "../usage/parts.tsx";
import { AdminOnly, DisabledBadge, ROLE_OPTIONS, RoleBadge } from "./parts.tsx";
import { InviteResult } from "./People.tsx";
import { PolicyEditor } from "./PolicyEditor.tsx";
import { overrideCount, resetOverride, setOverride, type PolicyKey } from "./policy.ts";

function DeleteModal({ user, open, onClose }: { user: User; open: boolean; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [blocked, setBlocked] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const toast = useToast();
  const go = async () => {
    setBusy(true);
    setError(null);
    try {
      await deleteUser(user.username, !!blocked);
      toast({ message: `${user.username} was deleted.` });
      navigate(paths.people(), { replace: true });
    } catch (e) {
      if (e instanceof ApiError && e.code === "conflict" && !blocked && /unfinished|live service/.test(e.message)) {
        setBlocked(e.message);
      } else {
        setError(saveError(e));
      }
    } finally {
      setBusy(false);
    }
  };
  const close = () => {
    onClose();
    window.setTimeout(() => {
      setBlocked(null);
      setError(null);
    }, 200);
  };
  return (
    <Modal
      open={open}
      onClose={close}
      locked={busy}
      title={`Delete ${user.username}?`}
      line={
        blocked
          ? `${blocked} Deleting now cancels those jobs and deletes those services first.`
          : "Their account, tokens, images, secrets and volumes go, and so does their usage history. This can't be undone."
      }
      footer={
        <>
          <Button size="pill" onClick={close} disabled={busy}>
            Cancel
          </Button>
          <Button tone="danger" size="pill" busy={busy} onClick={() => void go()}>
            {blocked ? "Stop work and delete" : "Delete"}
          </Button>
        </>
      }
    >
      {error ? <ErrorLine error={error} /> : null}
    </Modal>
  );
}

function RemovePictureModal({ user, open, onClose, onDone }: { user: User; open: boolean; onClose: () => void; onDone: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <Modal
      open={open}
      onClose={onClose}
      locked={busy}
      title={`Remove ${user.username}'s picture?`}
      footer={
        <>
          <Button size="pill" onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button
            tone="danger"
            size="pill"
            busy={busy}
            onClick={async () => {
              setBusy(true);
              setError(null);
              try {
                await removeAvatar(user.username);
                onDone();
                onClose();
              } catch (e) {
                setError(saveError(e));
              } finally {
                setBusy(false);
              }
            }}
          >
            Remove picture
          </Button>
        </>
      }
    >
      {error ? <ErrorLine error={error} /> : null}
    </Modal>
  );
}

function DisableModal({ user, open, onClose, onDone }: { user: User; open: boolean; onClose: () => void; onDone: (u: User) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <Modal
      open={open}
      onClose={onClose}
      locked={busy}
      title={`Disable ${user.username}?`}
      line="They are signed out everywhere and their tokens stop working. Jobs and services they already started keep running."
      footer={
        <>
          <Button size="pill" onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button
            tone="danger"
            size="pill"
            busy={busy}
            onClick={async () => {
              setBusy(true);
              setError(null);
              try {
                onDone(await updateUser(user.username, { status: "disabled" }));
                onClose();
              } catch (e) {
                setError(saveError(e));
              } finally {
                setBusy(false);
              }
            }}
          >
            Disable
          </Button>
        </>
      }
    >
      {error ? <ErrorLine error={error} /> : null}
    </Modal>
  );
}

function PersonView({ username }: { username: string }) {
  const toast = useToast();
  const queue = useSaveQueue();
  const user = useResource((signal) => getUser(username, { signal }), [username], { live: { topics: ["user"], owner: username } });
  const settings = useResource((signal) => getSettings({ signal }), [], { live: { topics: ["settings"] } });
  const usage = useResource((signal) => getUsage({ signal, user: username }), [username], { live: { topics: ["usage", "job", "service"], owner: username } });
  const menu = useMenu();
  const [confirm, setConfirm] = useState<"disable" | "delete" | "picture" | null>(null);
  const [invite, setInvite] = useState<Invite | null>(null);
  const [inviting, setInviting] = useState(false);
  const u = user.data;
  useTitle(u ? u.display_name || u.username : username);

  if (user.error instanceof ApiError && user.error.code === "not_found") {
    return (
      <Page>
        <PageHeader title={username} back={{ href: paths.people(), label: "People" }} />
        <Card>
          <EmptyState icon="user-off" title="No such person" line="They may have been deleted." />
        </Card>
      </Page>
    );
  }

  const change = (body: Parameters<typeof updateUser>[1]) =>
    queue(async () => {
      const next = await updateUser(username, body);
      user.set(() => next);
      // A new role can bring new limits, and the meters show them.
      void usage.reload();
    });

  const rolePolicy: Policy | undefined = u && settings.data ? settings.data.roles[u.role] : undefined;
  const savePolicy = (key: PolicyKey, value: Policy[PolicyKey] | undefined) =>
    queue(async () => {
      // Read the latest overrides inside the queue, so quick changes build on each other.
      const current = (await getUser(username)).overrides;
      const role = rolePolicy ?? (u as User).policy;
      const overrides: PolicyPatch = value === undefined ? resetOverride(current, key) : setOverride(current, key, value, role);
      const next = await updateUser(username, { overrides });
      user.set(() => next);
      if (key === "cu_weekly" || key === "cu_monthly") {
        void usage.reload();
      }
    });

  const newInvite = async () => {
    setInviting(true);
    try {
      setInvite(await inviteUser(username));
    } catch (e) {
      toast({ kind: "error", message: saveError(e) });
    } finally {
      setInviting(false);
    }
  };

  return (
    <Page>
      <PageHeader
        title={u ? u.display_name || u.username : username}
        back={{ href: paths.people(), label: "People" }}
        lead={
          u ? (
            <>
              <RoleBadge role={u.role} />
              {u.status === "disabled" ? <DisabledBadge /> : null}
            </>
          ) : null
        }
      >
        {u ? (
          <>
            <Button icon="link" busy={inviting} onClick={() => void newInvite()}>
              Invite link
            </Button>
            <IconButton ref={menu.anchor} icon="dots" label="More" onClick={menu.toggle} aria-expanded={menu.open} />
            <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="More" align="end" width={230}>
              {overrideCount(u.overrides) ? (
                <MenuRow
                  icon="arrow-back-up"
                  label="Reset policy to role"
                  onSelect={() => {
                    menu.close();
                    void change({ overrides: {} }).catch((e) => toast({ kind: "error", message: saveError(e) }));
                  }}
                />
              ) : null}
              {u.status === "disabled" ? (
                <MenuRow
                  icon="user"
                  label="Enable"
                  onSelect={() => {
                    menu.close();
                    void change({ status: "active" }).then(
                      () => toast({ message: `${u.username} can sign in again.` }),
                      (e) => toast({ kind: "error", message: saveError(e) }),
                    );
                  }}
                />
              ) : (
                <MenuRow
                  icon="user-off"
                  label="Disable"
                  danger
                  onSelect={() => {
                    menu.close();
                    setConfirm("disable");
                  }}
                />
              )}
              <MenuRow
                icon="trash"
                label="Delete"
                danger
                onSelect={() => {
                  menu.close();
                  setConfirm("delete");
                }}
              />
            </Menu>
          </>
        ) : null}
      </PageHeader>

      {user.error ? (
        <ErrorState error={user.error} onRetry={() => void user.reload()} />
      ) : !u ? (
        <>
          <div className="grid-2">
            <Card pad>
              <Bone w="100%" h={74} />
            </Card>
            <Card pad>
              <Bone w="100%" h={74} />
            </Card>
          </div>
          <Card pad>
            <Bone w="100%" h={160} />
          </Card>
        </>
      ) : (
        <>
          {usage.data ? (
            <div className="grid-2">
              <Card pad>
                <WindowMeter title="This week" w={usage.data.week} />
              </Card>
              <Card pad>
                <WindowMeter title="This month" w={usage.data.month} />
              </Card>
            </div>
          ) : usage.error ? (
            <ErrorState compact error={usage.error} onRetry={() => void usage.reload()} />
          ) : null}

          <Section title="Account">
            <Card>
              <Settings>
                <SettingRow name="Picture">
                  <span className="setting-value" style={{ display: "flex", alignItems: "center", justifyContent: "flex-end", gap: 10 }}>
                    <Avatar name={u.display_name || u.username} seed={u.username} src={u.avatar_url} size={34} />
                    {u.avatar_url ? (
                      <Button tone="danger" onClick={() => setConfirm("picture")}>
                        Remove
                      </Button>
                    ) : (
                      <span className="soft">None</span>
                    )}
                  </span>
                </SettingRow>
                <SettingRow name="Role" why="Their policy starts from the role's.">
                  <AutoPicker label="Role" value={u.role} options={ROLE_OPTIONS} save={(role) => change({ role })} menuWidth={300} />
                </SettingRow>
                <SettingRow name="Name">
                  <AutoTextField label="Name" value={u.display_name} validate={(v) => (v.trim() ? displayNameError(v) : "Enter a name.")} save={(v) => change({ display_name: v.trim() })} />
                </SettingRow>
                <SettingRow name="Email" why={u.email && u.email_confirmed === false ? "Unconfirmed: no password resets." : undefined}>
                  <AutoTextField label="Email" value={u.email ?? ""} placeholder="None" validate={optionalEmailError} save={(v) => change({ email: v.trim() })} />
                </SettingRow>
                <SettingRow name="Username">
                  <span className="setting-value mono">{u.username}</span>
                </SettingRow>
                <SettingRow name="Joined">
                  <span className="setting-value">{dateTime(u.created_at)}</span>
                </SettingRow>
                <SettingRow name="Last seen">
                  <span className="setting-value">{u.last_seen_at ? ago(u.last_seen_at) : "Never"}</span>
                </SettingRow>
              </Settings>
            </Card>
          </Section>

          {settings.error ? (
            <ErrorState error={settings.error} onRetry={() => void settings.reload()} />
          ) : rolePolicy ? (
            <PolicyEditor policy={u.policy} role={rolePolicy} overrides={u.overrides} save={savePolicy} />
          ) : null}

          <DisableModal user={u} open={confirm === "disable"} onClose={() => setConfirm(null)} onDone={(next) => user.set(() => next)} />
          <DeleteModal user={u} open={confirm === "delete"} onClose={() => setConfirm(null)} />
          <RemovePictureModal user={u} open={confirm === "picture"} onClose={() => setConfirm(null)} onDone={() => user.set(() => ({ ...u, avatar_url: undefined }))} />
          <Modal
            open={!!invite}
            onClose={() => setInvite(null)}
            srTitle="Invite link"
            width={480}
            footer={
              <Button tone="primary" size="pill" onClick={() => setInvite(null)}>
                Done
              </Button>
            }
          >
            {invite ? (
              <InviteResult
                user={u}
                url={invite.url}
                email={invite.email}
                reset={invite.kind === "reset"}
                title={invite.kind === "reset" ? "Reset link created" : "Invite created"}
              />
            ) : null}
          </Modal>
        </>
      )}
    </Page>
  );
}

export function Person({ username }: { username: string }) {
  return (
    <AdminOnly title="People">
      <PersonView username={username} />
    </AdminOnly>
  );
}
