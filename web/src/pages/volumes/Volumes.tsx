// Your volumes: storage made the first time a job or service mounts a name, kept between runs. Each
// row has its size, the node its data lives on (work that mounts it runs there), and what mounts
// it now. A volume something is using can't be deleted.
import { useState } from "react";
import { deleteVolume, listVolumes } from "../../api/resource-endpoints.ts";
import type { Volume } from "../../api/resource-types.ts";
import { memLabel, plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Button, IconButton, copyText } from "../../ui/controls.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Menu, MenuRow, MenuSeparator, Modal, useMenu } from "../../ui/overlay.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { UsedBy, useWorkNames, type WorkName } from "../secrets/usedBy.tsx";

function DeleteDialog({ volume, open, onClose, onDeleted, names }: { volume: Volume | null; open: boolean; onClose: () => void; onDeleted: (name: string) => void; names: Map<string, WorkName> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const used = volume?.used_by ?? [];
  return (
    <Modal
      open={open}
      onClose={() => {
        setError(null);
        onClose();
      }}
      title={volume ? `Delete ${volume.name}?` : undefined}
      line={
        used.length ? (
          <>
            It can't go while <UsedBy ids={used} names={names} /> {used.length === 1 ? "mounts" : "mount"} it. Let {used.length === 1 ? "it" : "them"} finish, or stop{" "}
            {used.length === 1 ? "it" : "them"}, first.
          </>
        ) : (
          `Its ${volume ? memLabel(volume.size) : ""} of data is erased for good. The next workload that mounts the name gets an empty volume.`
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
                if (!volume) {
                  return;
                }
                setBusy(true);
                setError(null);
                try {
                  await deleteVolume(volume.name);
                  onDeleted(volume.name);
                  onClose();
                } catch (e) {
                  setError(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              Delete volume
            </Button>
          )}
        </>
      }
    >
      {error ? <ErrorLine error={error} /> : null}
    </Modal>
  );
}

function VolumeRow({ volume, names, canWrite, onDelete }: { volume: Volume; names: Map<string, WorkName>; canWrite: boolean; onDelete: () => void }) {
  const menu = useMenu();
  const used = volume.used_by ?? [];
  return (
    <Row
      lead={
        <span className="row-icon" aria-hidden="true">
          <Icon name="database" size={15} />
        </span>
      }
      name={<span className="mono">{volume.name}</span>}
      sub={
        <>
          {used.length ? (
            <>
              Mounted by <UsedBy ids={used} names={names} />
            </>
          ) : (
            "Not mounted"
          )}{" "}
          · {volume.node ? <>on {volume.node}</> : "not placed yet"} · made <RelativeTime at={volume.created_at} />
        </>
      }
      end={
        <>
          <span className="row-figure">{memLabel(volume.size)}</span>
          {canWrite ? <IconButton ref={menu.anchor} icon="dots" label={`Actions for ${volume.name}`} aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} /> : null}
          <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Volume actions" align="end" width={220}>
            <MenuRow
              icon="copy"
              label="Copy name"
              onSelect={() => {
                menu.close();
                void copyText(volume.name);
              }}
            />
            <MenuSeparator />
            <MenuRow
              icon="trash"
              label="Delete"
              danger
              detail={used.length ? `Mounted by ${plural(used.length, "workload")}` : undefined}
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

export function Volumes() {
  useTitle("Volumes");
  const me = useMe();
  // What mounts a volume changes as jobs and services come and go; volumes have no topic of their own.
  const list = useResource((signal) => listVolumes({ signal }), [], { live: { topics: ["job", "service"], owner: me.user.username } });
  const volumes = list.data ?? [];
  const names = useWorkNames(volumes.flatMap((v) => v.used_by ?? []));
  const [deleting, setDeleting] = useState<{ volume: Volume | null; open: boolean }>({ volume: null, open: false });

  return (
    <Page>
      <PageHeader title="Volumes" />
      <Card clip>
        {list.loading ? (
          <RowsSkeleton rows={4} />
        ) : list.error ? (
          <ErrorState error={list.error} onRetry={() => void list.reload()} />
        ) : volumes.length === 0 ? (
          <EmptyState icon="database" title="No volumes yet" line="A volume is made the first time a job or service mounts a name, and its data stays between runs." />
        ) : (
          <Rows label="Volumes">
            {volumes.map((v) => (
              <VolumeRow key={v.name} volume={v} names={names} canWrite={me.user.role !== "viewer"} onDelete={() => setDeleting({ volume: v, open: true })} />
            ))}
          </Rows>
        )}
      </Card>
      <DeleteDialog
        volume={deleting.volume}
        open={deleting.open}
        onClose={() => setDeleting((d) => ({ ...d, open: false }))}
        names={names}
        onDeleted={(n) => list.set((prev) => (prev ?? []).filter((x) => x.name !== n))}
      />
    </Page>
  );
}
