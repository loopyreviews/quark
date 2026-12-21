// The dashboards: the person's own, then the built-in ones (their work, the platform for admins,
// and one per job, service and pipeline), with the metrics explorer one click away.
import { listDashboards } from "../../api/endpoints.ts";
import type { Dashboard } from "../../api/types.ts";
import { plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths } from "../../router.ts";
import { useInfo, useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Button } from "../../ui/controls.tsx";
import { Card, EmptyState, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton, Section } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { isOff } from "../../ui/PartOff.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { MetricsOff, dashboardTitle, targetLabel, useCanEdit } from "./parts.tsx";

function DashboardRow({ d }: { d: Dashboard }) {
  const target = targetLabel(d.spec.target);
  return (
    <Row
      href={paths.dashboard(d.id)}
      lead={<Icon name={d.builtin ? "layout-dashboard" : "chart-line"} size={16} className="soft" />}
      name={dashboardTitle(d)}
      sub={
        <>
          {plural(d.spec.charts.length, "chart")}
          {target ? <> · <span className="handle">{target}</span></> : null}
          {!d.builtin ? (
            <>
              {" · "}changed <RelativeTime at={d.updated_at} />
            </>
          ) : null}
        </>
      }
    />
  );
}

export function Dashboards() {
  useTitle("Dashboards");
  const me = useMe();
  const info = useInfo();
  const canWrite = useCanEdit();
  const list = useResource(info.features.metrics ? (signal) => listDashboards({ signal }) : null, [info.features.metrics], { live: { topics: ["dashboard"] } });
  const off = !info.features.metrics || isOff(list.error);
  const own = (list.data ?? []).filter((d) => !d.builtin && d.owner === me.user.username);
  const builtin = (list.data ?? []).filter((d) => d.builtin);
  const others = (list.data ?? []).filter((d) => !d.builtin && d.owner !== me.user.username);

  return (
    <Page>
      <PageHeader title="Dashboards">
        {off ? null : (
          <>
            <Button icon="search" onClick={() => navigate(paths.explore())}>
              Explore
            </Button>
            {canWrite ? (
              <Button tone="primary" icon="plus" onClick={() => navigate(paths.newDashboard())}>
                New
              </Button>
            ) : null}
          </>
        )}
      </PageHeader>
      {off ? (
        <MetricsOff error={list.error ?? undefined} />
      ) : list.loading ? (
        <Card clip>
          <RowsSkeleton rows={5} />
        </Card>
      ) : list.error ? (
        <ErrorState error={list.error} onRetry={() => void list.reload()} />
      ) : (
        <>
          <Section title="Yours">
            <Card clip>
              {own.length ? (
                <Rows label="Your dashboards">
                  {own.map((d) => (
                    <DashboardRow key={d.id} d={d} />
                  ))}
                </Rows>
              ) : (
                <EmptyState
                  compact
                  icon="chart-line"
                  title="No dashboards yet"
                  line={canWrite ? "Chart your jobs' own metrics, or copy a built-in one." : undefined}
                  action={
                    canWrite ? (
                      <Button tone="primary" icon="plus" onClick={() => navigate(paths.newDashboard())}>
                        New
                      </Button>
                    ) : undefined
                  }
                />
              )}
            </Card>
          </Section>
          {others.length ? (
            <Section title="Everyone's">
              <Card clip>
                <Rows label="Other people's dashboards">
                  {others.map((d) => (
                    <DashboardRow key={d.id} d={d} />
                  ))}
                </Rows>
              </Card>
            </Section>
          ) : null}
          <Section title="Built in">
            <Card clip>
              <Rows label="Built-in dashboards">
                {builtin.map((d) => (
                  <DashboardRow key={d.id} d={d} />
                ))}
              </Rows>
            </Card>
          </Section>
        </>
      )}
    </Page>
  );
}
