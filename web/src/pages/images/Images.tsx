// The image registry: repositories with their size and last push, how much the registry stores and
// has free, when it last cleaned up (admins can run a cleanup now), and how to push with this
// server's own address. On a server without the registry, the part-is-off state.
import { useState } from "react";
import { collectGarbage, getRegistryUsage, listRepositories } from "../../api/resource-endpoints.ts";
import type { GcReport } from "../../api/resource-types.ts";
import { bytes, plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { paths } from "../../router.ts";
import { useInfo, useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { PartOff, isPartOff } from "../../ui/blocks.tsx";
import { Avatar, Button } from "../../ui/controls.tsx";
import { Segmented } from "../../ui/fields.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Modal } from "../../ui/overlay.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton, Section, Stat, Stats, StatsSkeleton } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { HowToPush } from "./push.tsx";

type Whose = "mine" | "all";

function cleanupLine(r: GcReport): string {
  if (r.error) {
    return `The last cleanup failed: ${r.error}`;
  }
  return r.bytes_freed > 0 || r.tags_removed > 0 ? `Freed ${bytes(r.bytes_freed)} and removed ${plural(r.tags_removed, "tag")}.` : "Nothing needed removing.";
}

function Storage({ admin }: { admin: boolean }) {
  const usage = useResource((signal) => getRegistryUsage({ signal }), [], { live: { topics: ["image"] } });
  const [busy, setBusy] = useState(false);
  const [ran, setRan] = useState<GcReport | null>(null);
  const [error, setError] = useState<unknown>(null);
  if (usage.loading) {
    return (
      <Card>
        <StatsSkeleton count={4} />
      </Card>
    );
  }
  if (usage.error) {
    return isPartOff(usage.error) ? null : (
      <Card>
        <ErrorState compact error={usage.error} onRetry={() => void usage.reload()} />
      </Card>
    );
  }
  const u = usage.data!;
  const last = ran ?? u.last_gc;
  return (
    <Section
      title="Storage"
      action={
        admin ? (
          <Button
            size="chip"
            icon="sparkles"
            busy={busy}
            onClick={async () => {
              setBusy(true);
              setError(null);
              try {
                setRan(await collectGarbage());
                await usage.reload();
              } catch (e) {
                setError(e);
              } finally {
                setBusy(false);
              }
            }}
          >
            Clean up now
          </Button>
        ) : null
      }
    >
      <Card>
        <Stats count={4}>
          <Stat label="Stored" value={bytes(u.stored_bytes)} />
          <Stat label="Free" value={u.free_bytes != null ? bytes(u.free_bytes) : "Unknown"} />
          <Stat label="Repositories" value={u.repositories} sub={plural(u.tags, "tag")} />
          <Stat label="Last cleanup" value={last ? <RelativeTime at={last.finished_at} /> : "Never"} />
        </Stats>
      </Card>
      <p className={last?.error ? "error-line" : "soft"} style={{ fontSize: 12.5 }}>
        {last ? `${cleanupLine(last)} ` : ""}Cleanup applies each repository's retention and runs daily at 03:00 UTC.
      </p>
      {error ? <ErrorLine error={error} /> : null}
    </Section>
  );
}

export function Images() {
  useTitle("Images");
  const me = useMe();
  const info = useInfo();
  const admin = me.user.role === "admin";
  const [whose, setWhose] = useState<Whose>("mine");
  const [push, setPush] = useState(false);
  const list = useResource((signal) => listRepositories({ user: whose === "mine" ? me.user.username : undefined, limit: 500 }, { signal }), [whose], { live: { topics: ["image"] } });
  const items = list.data?.items ?? [];
  const off = isPartOff(list.error);
  const canPush = me.user.policy.push_images || admin;

  if (off) {
    return (
      <Page>
        <PageHeader title="Images" />
        <Card>
          <PartOff title="The image registry is off" error={list.error} />
        </Card>
      </Page>
    );
  }

  return (
    <Page>
      <PageHeader title="Images">
        <Button tone="primary" icon="upload" onClick={() => setPush(true)}>
          How to push
        </Button>
      </PageHeader>
      <Storage admin={admin} />
      <Section title="Repositories">
        <div className="toolbar">
          <Segmented
            label="Whose repositories"
            value={whose}
            onChange={setWhose}
            options={[
              { value: "mine", label: "Mine" },
              { value: "all", label: "Everyone's" },
            ]}
          />
        </div>
        <Card clip>
          {list.loading ? (
            <RowsSkeleton rows={4} lead={whose === "all"} />
          ) : list.error ? (
            <ErrorState error={list.error} onRetry={() => void list.reload()} />
          ) : items.length === 0 ? (
            whose === "mine" ? (
              <div className="card-pad">
                <EmptyState compact icon="box" title="You haven't pushed an image yet" line="Push one here and run it in a job or service by its short name." />
                <HowToPush info={info} username={me.user.username} canPush={canPush} />
              </div>
            ) : (
              <EmptyState icon="box" title="No images yet" line="Nobody has pushed an image to this server yet." />
            )
          ) : (
            <Rows label="Repositories">
              {items.map((r) => (
                <Row
                  key={r.name}
                  href={paths.repository(r.name)}
                  mine={whose === "all" && r.owner === me.user.username}
                  lead={
                    whose === "all" ? (
                      <Avatar name={r.owner} seed={r.owner} size={22} />
                    ) : (
                      <span className="row-icon" aria-hidden="true">
                        <Icon name="box" size={15} />
                      </span>
                    )
                  }
                  name={<span className="mono">{r.name}</span>}
                  sub={
                    <>
                      {plural(r.tags, "tag")}
                      {r.pushed_at ? (
                        <>
                          {" "}
                          · pushed <RelativeTime at={r.pushed_at} />
                        </>
                      ) : null}
                      {r.pulled_at ? (
                        <>
                          {" "}
                          · pulled <RelativeTime at={r.pulled_at} />
                        </>
                      ) : null}
                    </>
                  }
                  end={<span className="row-figure">{bytes(r.size_bytes)}</span>}
                />
              ))}
            </Rows>
          )}
        </Card>
      </Section>
      <Modal open={push} onClose={() => setPush(false)} title="How to push" width={620}>
        <HowToPush info={info} username={me.user.username} canPush={canPush} />
      </Modal>
    </Page>
  );
}
