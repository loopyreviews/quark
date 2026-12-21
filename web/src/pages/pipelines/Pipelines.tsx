// Pipelines: the jobs, services, dashboards and controls applied together from one manifest. Each
// row says how far it got and what it used. A new one comes from pasting a manifest.
import { listPipelines } from "../../api/resource-endpoints.ts";
import type { Pipeline } from "../../api/resource-types.ts";
import { cu, plural } from "../../lib/format.ts";
import { pipelineState } from "../../lib/pipeline.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Button, StatePill } from "../../ui/controls.tsx";
import { Card, EmptyState, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";

export function PipelineState({ state }: { state: string }) {
  const s = pipelineState(state);
  return <StatePill tone={s.tone} label={s.label} live={s.live} />;
}

/** "3 jobs, 1 service": only the parts it has. */
export function contents(p: Pick<Pipeline, "jobs" | "services" | "dashboards" | "controls">): string {
  const parts = [
    p.jobs.length ? plural(p.jobs.length, "job") : null,
    p.services.length ? plural(p.services.length, "service") : null,
    p.dashboards.length ? plural(p.dashboards.length, "dashboard") : null,
    p.controls.length ? plural(p.controls.length, "control") : null,
  ].filter(Boolean);
  return parts.length ? parts.join(", ") : "Empty";
}

function PipelineRow({ p }: { p: Pipeline }) {
  const done = p.jobs.filter((j) => j.state === "succeeded").length;
  return (
    <Row
      href={paths.pipeline(p.name)}
      name={p.name}
      sub={
        <>
          {contents(p)}
          {p.jobs.length && p.state === "running" ? ` · ${done} of ${p.jobs.length} done` : ""} · applied <RelativeTime at={p.created_at} />
        </>
      }
      end={
        <>
          <span className="row-figure">{cu(p.cu.used)} CU</span>
          <PipelineState state={p.state} />
        </>
      }
    />
  );
}

export function Pipelines() {
  useTitle("Pipelines");
  const me = useMe();
  // Pipelines have no topic of their own: they change when their jobs and services do.
  const list = useResource((signal) => listPipelines({ limit: 200 }, { signal }), [], { live: { topics: ["job", "service"], owner: me.user.username } });
  const items = list.data?.items ?? [];
  const apply =
    me.user.role === "viewer" ? null : (
      <Button tone="primary" icon="upload" onClick={() => navigate(paths.applyManifest())}>
        Apply manifest
      </Button>
    );
  return (
    <Page>
      <PageHeader title="Pipelines">{apply}</PageHeader>
      <Card clip>
        {list.loading ? (
          <RowsSkeleton rows={4} lead={false} />
        ) : list.error ? (
          <ErrorState error={list.error} onRetry={() => void list.reload()} />
        ) : items.length === 0 ? (
          <EmptyState icon="git-merge" title="No pipelines yet" line="Paste a manifest of jobs and services to run them together, each starting when what it needs is done." action={apply} />
        ) : (
          <Rows label="Pipelines">
            {items.map((p) => (
              <PipelineRow key={p.name} p={p} />
            ))}
          </Rows>
        )}
      </Card>
    </Page>
  );
}
