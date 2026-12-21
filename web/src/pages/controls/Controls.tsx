// Controls: small pages, each on its own address, with buttons that start, stop or restart chosen
// jobs and services, for people who don't use Quark. Each row says what it acts on, who may open it
// and until when. On a server without control pages, the part-is-off state.
import { useState } from "react";
import { deleteControl, listControls } from "../../api/resource-endpoints.ts";
import type { Control } from "../../api/resource-types.ts";
import { plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { exposureOf } from "../../lib/services.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { PartOff, isPartOff } from "../../ui/blocks.tsx";
import { Button, CopyButton, IconButton, copyText } from "../../ui/controls.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Menu, MenuRow, MenuSeparator, Modal, useMenu } from "../../ui/overlay.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { hostOf } from "../services/parts.tsx";

export const ACTION_LABEL: Record<string, string> = { start: "start", stop: "stop", restart: "restart", logs: "logs" };

/** "start, stop and logs for 2 jobs and 1 service". */
export function controlLine(c: Control): string {
  const jobs = c.spec.jobs?.length ?? 0;
  const svcs = c.spec.services?.length ?? 0;
  const what = [jobs ? plural(jobs, "job") : null, svcs ? plural(svcs, "service") : null].filter(Boolean).join(" and ");
  const acts = c.spec.actions?.length ? c.spec.actions.map((a) => ACTION_LABEL[a] ?? a) : ["every action"];
  const list = acts.length > 1 ? `${acts.slice(0, -1).join(", ")} and ${acts[acts.length - 1]}` : acts[0];
  return `${list.charAt(0).toUpperCase()}${list.slice(1)} for ${what || "nothing"}`;
}

function ControlRow({ c, onDelete }: { c: Control; onDelete: () => void }) {
  const menu = useMenu();
  const url = c.urls.find((u) => u.public) ?? c.urls[0];
  const kind = exposureOf(c.spec.expose);
  return (
    <Row
      lead={
        <span className="row-icon" aria-hidden="true">
          <Icon name={kind === "password" ? "password" : "lock-access"} size={15} />
        </span>
      }
      name={c.spec.title ?? c.spec.name}
      sub={
        <>
          {url ? <span className="mono">{hostOf(url.url)}</span> : "No address"} · {controlLine(c)}
          {c.expires_at ? (
            <>
              {" "}
              · ends <RelativeTime at={c.expires_at} kind="until" />
            </>
          ) : null}
        </>
      }
      end={
        <>
          {url ? <CopyButton text={url.url} size="chip" label="Copy URL" /> : null}
          <IconButton ref={menu.anchor} icon="dots" label={`Actions for ${c.spec.name}`} aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} />
          <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Control actions" align="end" width={220}>
            {url ? (
              <MenuRow
                icon="external-link"
                label="Open"
                onSelect={() => {
                  menu.close();
                  window.open(url.url, "_blank", "noopener");
                }}
              />
            ) : null}
            <MenuRow
              icon="copy"
              label="Copy ID"
              detail={<span className="mono">{c.id}</span>}
              onSelect={() => {
                menu.close();
                void copyText(c.id);
              }}
            />
            <MenuSeparator />
            <MenuRow
              icon="trash"
              label="Delete"
              danger
              onSelect={() => {
                menu.close();
                onDelete();
              }}
            />
          </Menu>
        </>
      }
    />
  );
}

export function Controls() {
  useTitle("Controls");
  const me = useMe();
  // Controls have no topic of their own; this list changes only by what is done on it.
  const list = useResource((signal) => listControls({ signal }), []);
  const [del, setDel] = useState<{ c: Control | null; open: boolean }>({ c: null, open: false });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const items = (list.data ?? []).filter((c) => c.owner === me.user.username || me.user.role === "admin");
  const create =
    me.user.role === "viewer" ? null : (
      <Button tone="primary" icon="plus" onClick={() => navigate(paths.newControl())}>
        New control
      </Button>
    );
  if (isPartOff(list.error)) {
    return (
      <Page>
        <PageHeader title="Controls" />
        <Card>
          <PartOff title="Control pages are off" error={list.error} />
        </Card>
      </Page>
    );
  }
  return (
    <Page>
      <PageHeader title="Controls">{create}</PageHeader>
      <Card clip>
        {list.loading ? (
          <RowsSkeleton rows={3} />
        ) : list.error ? (
          <ErrorState error={list.error} onRetry={() => void list.reload()} />
        ) : items.length === 0 ? (
          <EmptyState
            icon="adjustments"
            title="No controls yet"
            line="A control is a page of buttons for chosen jobs and services, for people who don't use Quark: start the demo, restart the API."
            action={create}
          />
        ) : (
          <Rows label="Controls">
            {items.map((c) => (
              <ControlRow key={c.id} c={c} onDelete={() => setDel({ c, open: true })} />
            ))}
          </Rows>
        )}
      </Card>
      <Modal
        open={del.open}
        onClose={() => {
          setError(null);
          setDel((d) => ({ ...d, open: false }));
        }}
        title={del.c ? `Delete ${del.c.spec.title ?? del.c.spec.name}?` : undefined}
        line="Its address stops answering. The jobs and services it acts on are not touched."
        locked={busy}
        footer={
          <>
            <Button size="pill" block disabled={busy} onClick={() => setDel((d) => ({ ...d, open: false }))}>
              Keep it
            </Button>
            <Button
              tone="danger"
              size="pill"
              block
              busy={busy}
              onClick={async () => {
                const c = del.c;
                if (!c) {
                  return;
                }
                setBusy(true);
                setError(null);
                try {
                  await deleteControl(c.id);
                  list.set((p) => (p ?? []).filter((x) => x.id !== c.id));
                  setDel((d) => ({ ...d, open: false }));
                } catch (e) {
                  setError(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              Delete control
            </Button>
          </>
        }
      >
        {error ? <ErrorLine error={error} /> : null}
      </Modal>
    </Page>
  );
}
