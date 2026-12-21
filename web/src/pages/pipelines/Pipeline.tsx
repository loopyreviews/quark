// One pipeline: a timeline of when its jobs and services waited and ran, its jobs as a chain in
// dependency order with their states, then its services, dashboards and controls, and the units it
// used. Cancelling stops its unfinished jobs; deleting removes everything it made. Both ask first.
import { useMemo, useState } from "react";
import { ApiError } from "../../api/client.ts";
import { cancelPipeline, deletePipeline, getPipeline } from "../../api/resource-endpoints.ts";
import type { Pipeline } from "../../api/resource-types.ts";
import { cu, plural, rate } from "../../lib/format.ts";
import { stageDot, stagesOf } from "../../lib/pipeline.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Chain } from "../../ui/blocks.tsx";
import { Badge, Button, CopyButton, IconButton, copyText } from "../../ui/controls.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Menu, MenuRow, MenuSeparator, Modal, useMenu, useToast } from "../../ui/overlay.tsx";
import { Bone, Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton, Section, Stat, Stats, StatsSkeleton } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { Timeline, TimelineSkeleton } from "../../ui/timeline.tsx";
import { JobRow } from "../parts.tsx";
import { ServiceRow } from "../services/parts.tsx";
import { PipelineState, contents } from "./Pipelines.tsx";
import { pipelineRows } from "./rows.ts";

type Confirm = null | "cancel" | "delete";

function ConfirmDialog({ p, what, onClose, set }: { p: Pipeline; what: Confirm; onClose: () => void; set: (p: Pipeline) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [shown, setShown] = useState<Exclude<Confirm, null>>("cancel");
  if (what && what !== shown) {
    setShown(what);
  }
  const unfinished = p.jobs.filter((j) => j.state === "queued" || j.state === "running" || j.state === "starting").length;
  const del = shown === "delete";
  return (
    <Modal
      open={!!what}
      onClose={() => {
        setError(null);
        onClose();
      }}
      title={del ? `Delete ${p.name}?` : `Cancel ${p.name}?`}
      line={
        del
          ? `Its ${contents(p).toLowerCase()} are removed. Running jobs and services stop now; the units they used still count.`
          : `Its ${plural(unfinished, "unfinished job")} ${unfinished === 1 ? "stops" : "stop"} and the jobs waiting on ${unfinished === 1 ? "it" : "them"} never start. Its services keep running.`
      }
      locked={busy}
      footer={
        <>
          <Button size="pill" block onClick={onClose} disabled={busy}>
            Keep it
          </Button>
          <Button
            tone="danger"
            size="pill"
            block
            busy={busy}
            onClick={async () => {
              setBusy(true);
              setError(null);
              try {
                if (del) {
                  await deletePipeline(p.name);
                  navigate(paths.pipelines(), { replace: true });
                  return;
                }
                set(await cancelPipeline(p.name));
                onClose();
              } catch (e) {
                setError(e);
              } finally {
                setBusy(false);
              }
            }}
          >
            {del ? "Delete pipeline" : "Cancel pipeline"}
          </Button>
        </>
      }
    >
      {error ? <ErrorLine error={error} /> : null}
    </Modal>
  );
}

function Actions({ p, open }: { p: Pipeline; open: (c: Confirm) => void }) {
  const menu = useMenu();
  const toast = useToast();
  const running = p.state === "running";
  return (
    <>
      <IconButton ref={menu.anchor} icon="dots" label="More actions" aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} />
      <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Pipeline actions" align="end" width={220}>
        <MenuRow
          icon="copy"
          label="Copy name"
          onSelect={() => {
            menu.close();
            void copyText(p.name).then((ok) => ok || toast({ kind: "error", message: "The clipboard isn't available here." }));
          }}
        />
        <MenuSeparator />
        {running ? (
          <MenuRow
            icon="ban"
            label="Cancel"
            danger
            onSelect={() => {
              menu.close();
              open("cancel");
            }}
          />
        ) : null}
        <MenuRow
          icon="trash"
          label="Delete"
          danger
          onSelect={() => {
            menu.close();
            open("delete");
          }}
        />
      </Menu>
    </>
  );
}

function Jobs({ p }: { p: Pipeline }) {
  if (!p.jobs.length) {
    return <EmptyState compact icon="terminal-2" title="No jobs" line="This pipeline runs services only." />;
  }
  const stages = stagesOf(p.jobs);
  return (
    <Chain
      label="Jobs in the order they run"
      stages={stages.map((s, i) => ({
        key: String(i),
        dot: stageDot(s),
        items: (
          <Rows label={`Stage ${i + 1}`}>
            {s.map((j) => (
              <JobRow key={j.id} job={j} />
            ))}
          </Rows>
        ),
      }))}
    />
  );
}

export function PipelinePage({ name }: { name: string }) {
  const me = useMe();
  // A pipeline changes when its jobs and services do; it has no topic of its own.
  const res = useResource((signal) => getPipeline(name, { signal }), [name], { live: { topics: ["job", "service"], owner: me.user.username } });
  useTitle(name);
  const [confirm, setConfirm] = useState<Confirm>(null);
  const back = { href: paths.pipelines(), label: "Pipelines" };
  const rows = useMemo(() => (res.data ? pipelineRows(res.data) : []), [res.data]);

  if (res.loading) {
    return (
      <Page>
        <PageHeader title={<Bone w={160} h={22} />} back={back} />
        <Card>
          <StatsSkeleton count={3} />
        </Card>
        <TimelineSkeleton />
        <Card>
          <RowsSkeleton rows={4} />
        </Card>
      </Page>
    );
  }
  if (res.error || !res.data) {
    const missing = res.error instanceof ApiError && res.error.status === 404;
    return (
      <Page>
        <PageHeader title={name} back={back} />
        <Card>
          {missing ? (
            <EmptyState icon="search" title="No such pipeline" line={`You have no pipeline named ${name}.`} action={<Button onClick={() => navigate(paths.pipelines())}>All pipelines</Button>} />
          ) : (
            <ErrorState error={res.error} onRetry={() => void res.reload()} />
          )}
        </Card>
      </Page>
    );
  }
  const p = res.data;
  const done = p.jobs.filter((j) => j.state === "succeeded").length;
  return (
    <Page>
      <PageHeader
        title={p.name}
        back={back}
        lead={
          <>
            <PipelineState state={p.state} />
            {p.owner !== me.user.username ? <Badge tone="grey">{p.owner}</Badge> : null}
          </>
        }
      >
        {p.owner === me.user.username || me.user.role === "admin" ? <Actions p={p} open={setConfirm} /> : null}
      </PageHeader>

      <Card>
        <Stats count={3}>
          <Stat label="Jobs done" value={p.jobs.length ? `${done} of ${p.jobs.length}` : "None"} />
          <Stat
            label={p.cu.rate ? `Units used, ${rate(p.cu.rate)} now` : "Units used"}
            value={
              <>
                {cu(p.cu.used)} <span className="stat-unit">CU</span>
              </>
            }
          />
          <Stat label="Applied" value={<RelativeTime at={p.created_at} />} />
        </Stats>
      </Card>

      <Timeline key={`${p.owner}/${p.name}`} label="Jobs and services over time" rows={rows} />

      <Section title="Jobs">
        <Card>
          <Jobs p={p} />
        </Card>
      </Section>

      {p.services.length ? (
        <Section title="Services">
          <Card clip>
            <Rows label="Services">
              {p.services.map((s) => (
                <ServiceRow key={s.id} service={s} />
              ))}
            </Rows>
          </Card>
        </Section>
      ) : null}

      {p.dashboards.length ? (
        <Section title="Dashboards">
          <Card clip>
            <Rows label="Dashboards">
              {p.dashboards.map((d) => (
                <Row
                  key={d.id}
                  href={paths.dashboard(d.id)}
                  lead={
                    <span className="row-icon" aria-hidden="true">
                      <Icon name="layout-dashboard" size={15} />
                    </span>
                  }
                  name={d.spec.title ?? d.spec.name}
                  sub={plural(d.spec.charts.length, "chart")}
                />
              ))}
            </Rows>
          </Card>
        </Section>
      ) : null}

      {p.controls.length ? (
        <Section title="Controls">
          <Card clip>
            <Rows label="Controls">
              {p.controls.map((c) => (
                <Row
                  key={c.id}
                  lead={
                    <span className="row-icon" aria-hidden="true">
                      <Icon name="adjustments" size={15} />
                    </span>
                  }
                  name={c.spec.title ?? c.spec.name}
                  sub={c.urls[0] ? <span className="handle">{c.urls[0].url.replace(/^https?:\/\//, "")}</span> : "No address"}
                  end={c.urls[0] ? <CopyButton text={c.urls[0].url} size="chip" label="Copy URL" /> : undefined}
                />
              ))}
            </Rows>
          </Card>
        </Section>
      ) : null}

      <ConfirmDialog p={p} what={confirm} onClose={() => setConfirm(null)} set={(x) => res.set(() => x)} />
    </Page>
  );
}
