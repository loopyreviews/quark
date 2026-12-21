// Your secrets: values workloads get as environment variables or use as a service's password. A
// value is set once and never shown again: it can be replaced, not read. Each row says what uses
// the secret, and deleting one that is in use is refused, by the server and here.
import { useState } from "react";
import { ApiError } from "../../api/client.ts";
import { deleteSecret, listSecrets, setSecret } from "../../api/resource-endpoints.ts";
import { SECRET_MAX_BYTES, type Secret } from "../../api/resource-types.ts";
import { plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { nameError } from "../../lib/validation.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Button, IconButton, copyText } from "../../ui/controls.tsx";
import { PasswordField, TextField } from "../../ui/fields.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Menu, MenuRow, MenuSeparator, Modal, useMenu } from "../../ui/overlay.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { UsedBy, useWorkNames, type WorkName } from "./usedBy.tsx";

export function secretValueError(v: string): string | null {
  if (!v) {
    return "Give the value.";
  }
  return new TextEncoder().encode(v).length > SECRET_MAX_BYTES ? "A secret holds at most 64 KiB. For a file, use quark secret set NAME --from-file FILE." : null;
}

/** Sets a new secret, or replaces one's value (`name` given). The value is never prefilled. */
function SetDialog({ open, onClose, name: fixed, existing, onSaved }: { open: boolean; onClose: () => void; name?: string; existing: string[]; onSaved: (s: Secret) => void }) {
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const reset = () => {
    setName("");
    setValue("");
    setTried(false);
    setError(null);
  };
  const close = () => {
    if (!busy) {
      reset();
      onClose();
    }
  };
  const theName = fixed ?? name.trim();
  const nameProblem = fixed ? null : (nameError("Name", theName) ?? (existing.includes(theName) ? `You already have ${theName}. Replace its value from its row.` : null));
  const valueProblem = secretValueError(value);
  const server = error instanceof ApiError ? error : null;
  const nameShown = (tried || name ? nameProblem : null) ?? server?.violationFor("name")?.message ?? null;
  const valueShown = (tried ? valueProblem : null) ?? server?.violationFor("value")?.message ?? null;
  const save = async () => {
    setTried(true);
    if (nameProblem || valueProblem) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const s = await setSecret(theName, value);
      onSaved(s);
      reset();
      onClose();
    } catch (e) {
      setError(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal
      open={open}
      onClose={close}
      title={fixed ? `Replace ${fixed}` : "New secret"}
      line={fixed ? "The new value takes over at each workload's next start. The old one can't be read back." : "It is stored encrypted. Once saved, nobody can read it back, you included."}
      locked={busy}
      width={440}
      footer={
        <>
          <Button size="pill" block onClick={close} disabled={busy}>
            Cancel
          </Button>
          <Button tone="primary" size="pill" block busy={busy} onClick={() => void save()}>
            {fixed ? "Replace value" : "Save secret"}
          </Button>
        </>
      }
    >
      <form
        style={{ display: "flex", flexDirection: "column", gap: 12 }}
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        {fixed ? null : <TextField label="Name" mono autoFocus placeholder="hf-token" value={name} onChange={setName} error={nameShown} hint="Workloads ask for it by this name." />}
        <PasswordField label="Value" autoFocus={!!fixed} autoComplete="off" value={value} onChange={setValue} error={valueShown} />
        {error && !server?.violations?.length ? <ErrorLine error={error} /> : null}
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

function DeleteDialog({ secret, open, onClose, onDeleted, names }: { secret: Secret | null; open: boolean; onClose: () => void; onDeleted: (name: string) => void; names: Map<string, WorkName> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const used = secret?.used_by ?? [];
  return (
    <Modal
      open={open}
      onClose={() => {
        setError(null);
        onClose();
      }}
      title={secret ? `Delete ${secret.name}?` : undefined}
      line={
        used.length ? (
          <>
            It can't go while <UsedBy ids={used} names={names} /> {used.length === 1 ? "uses" : "use"} it. Stop or delete {used.length === 1 ? "that" : "those"} first.
          </>
        ) : (
          "Its value is gone for good. Workloads that ask for it later fail to start."
        )
      }
      locked={busy}
      footer={
        <>
          <Button size="pill" block onClick={onClose} disabled={busy}>
            {used.length ? "Close" : "Keep it"}
          </Button>
          {used.length ? null : (
            <Button
              tone="danger"
              size="pill"
              block
              busy={busy}
              onClick={async () => {
                if (!secret) {
                  return;
                }
                setBusy(true);
                setError(null);
                try {
                  await deleteSecret(secret.name);
                  onDeleted(secret.name);
                  onClose();
                } catch (e) {
                  setError(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              Delete secret
            </Button>
          )}
        </>
      }
    >
      {error ? <ErrorLine error={error} /> : null}
    </Modal>
  );
}

function SecretRow({ secret, names, canWrite, onReplace, onDelete }: { secret: Secret; names: Map<string, WorkName>; canWrite: boolean; onReplace: () => void; onDelete: () => void }) {
  const menu = useMenu();
  const used = secret.used_by ?? [];
  return (
    <Row
      lead={
        <span className="row-icon" aria-hidden="true">
          <Icon name="key" size={15} />
        </span>
      }
      name={<span className="mono">{secret.name}</span>}
      sub={
        <>
          {used.length ? (
            <>
              Used by <UsedBy ids={used} names={names} />
            </>
          ) : (
            "Not used by anything running"
          )}{" "}
          · {secret.updated_at !== secret.created_at ? "replaced" : "set"} <RelativeTime at={secret.updated_at} />
        </>
      }
      end={
        canWrite ? (
          <>
            <IconButton ref={menu.anchor} icon="dots" label={`Actions for ${secret.name}`} aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} />
            <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Secret actions" align="end" width={220}>
              <MenuRow
                icon="pencil"
                label="Replace value"
                onSelect={() => {
                  menu.close();
                  onReplace();
                }}
              />
              <MenuRow
                icon="copy"
                label="Copy name"
                onSelect={() => {
                  menu.close();
                  void copyText(secret.name);
                }}
              />
              <MenuSeparator />
              <MenuRow
                icon="trash"
                label="Delete"
                danger
                detail={used.length ? `In use by ${plural(used.length, "workload")}` : undefined}
                onSelect={() => {
                  menu.close();
                  onDelete();
                }}
              />
            </Menu>
          </>
        ) : undefined
      }
    />
  );
}

export function Secrets() {
  useTitle("Secrets");
  const me = useMe();
  // A secret's users change as jobs and services come and go; secrets have no topic of their own.
  const list = useResource((signal) => listSecrets({ signal }), [], { live: { topics: ["job", "service"], owner: me.user.username } });
  const secrets = list.data ?? [];
  const names = useWorkNames(secrets.flatMap((s) => s.used_by ?? []));
  const [creating, setCreating] = useState(false);
  const canWrite = me.user.role !== "viewer";
  // The last one picked stays while its dialog fades out, so the title doesn't change on the way.
  const [replacing, setReplacing] = useState<{ name: string; open: boolean }>({ name: "", open: false });
  const [deleting, setDeleting] = useState<{ secret: Secret | null; open: boolean }>({ secret: null, open: false });
  const upsert = (s: Secret) => list.set((prev) => [...(prev ?? []).filter((x) => x.name !== s.name), s].sort((a, b) => a.name.localeCompare(b.name)));

  return (
    <Page>
      <PageHeader title="Secrets">
        {canWrite ? (
          <Button tone="primary" icon="plus" onClick={() => setCreating(true)}>
            New secret
          </Button>
        ) : null}
      </PageHeader>
      <Card clip>
        {list.loading ? (
          <RowsSkeleton rows={5} />
        ) : list.error ? (
          <ErrorState error={list.error} onRetry={() => void list.reload()} />
        ) : secrets.length === 0 ? (
          <EmptyState
            icon="key"
            title="No secrets yet"
            line="Keep tokens and passwords here instead of in a spec. Jobs and services ask for them by name."
            action={
              canWrite ? (
                <Button tone="primary" icon="plus" onClick={() => setCreating(true)}>
                  New secret
                </Button>
              ) : null
            }
          />
        ) : (
          <Rows label="Secrets">
            {secrets.map((s) => (
              <SecretRow
                key={s.name}
                secret={s}
                names={names}
                canWrite={canWrite}
                onReplace={() => setReplacing({ name: s.name, open: true })}
                onDelete={() => setDeleting({ secret: s, open: true })}
              />
            ))}
          </Rows>
        )}
      </Card>
      <SetDialog open={creating} onClose={() => setCreating(false)} existing={secrets.map((s) => s.name)} onSaved={upsert} />
      <SetDialog open={replacing.open} onClose={() => setReplacing((r) => ({ ...r, open: false }))} name={replacing.name || undefined} existing={[]} onSaved={upsert} />
      <DeleteDialog
        secret={deleting.secret}
        open={deleting.open}
        onClose={() => setDeleting((d) => ({ ...d, open: false }))}
        names={names}
        onDeleted={(n) => list.set((prev) => (prev ?? []).filter((x) => x.name !== n))}
      />
    </Page>
  );
}
