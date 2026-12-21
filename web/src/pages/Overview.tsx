// The overview: your compute units this week and this month against your limits, your running and
// waiting work, your services, and how full the cluster is. Everything refreshes from the live
// stream; nothing polls.
import { useMemo } from "react";
import { getCapacity, getUsageSeries, listJobs, listServices } from "../api/endpoints.ts";
import type { Capacity, WindowUsage } from "../api/types.ts";
import { cu, plural, rate, shortDate, until } from "../lib/format.ts";
import { cores, gib } from "../lib/quantity.ts";
import { useResource } from "../lib/resource.ts";
import { linkClick, navigate, paths } from "../router.ts";
import { useMe } from "../session.tsx";
import { useTitle } from "../shell/frame.tsx";
import { BarChart } from "../ui/charts.tsx";
import { Button, StatePill } from "../ui/controls.tsx";
import { isActive } from "./services/parts.tsx";
import { Meter } from "../ui/Meter.tsx";
import { Card, EmptyState, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton, Section, Stat, Stats, StatsSkeleton } from "../ui/page.tsx";
import { useNow } from "../ui/RelativeTime.tsx";
import { JobRow, SERVICE_STATE } from "./parts.tsx";

function WindowMeter({ title, w }: { title: string; w: WindowUsage }) {
  const now = useNow();
  const over = w.limit != null && w.used + w.reserved > w.limit;
  return (
    <Meter
      label={title}
      aside={`Resets ${until(w.end, now)}`}
      figure={
        <>
          {cu(w.used)}
          <span className="soft"> {w.limit != null ? `of ${cu(w.limit)} CU` : "CU, no limit"}</span>
        </>
      }
      segments={[
        { label: "Used", value: w.used, color: over ? "var(--red)" : "var(--ink)" },
        { label: "Reserved", value: w.reserved, color: "var(--series-3)" },
      ]}
      limit={w.limit}
      scale={w.limit == null ? Math.max(w.used + w.reserved, 1) * 1.25 : undefined}
      format={(n) => `${cu(n)} CU`}
      legend
    />
  );
}

function capacityMeters(c: Capacity) {
  const cpuTotal = cores(c.schedulable.cpu);
  const memTotal = gib(c.schedulable.memory);
  return [
    { key: "cpu", label: "CPU", used: cores(c.allocated.cpu), total: cpuTotal, unit: (n: number) => `${Number(n.toFixed(1))} cores` },
    { key: "mem", label: "Memory", used: gib(c.allocated.memory), total: memTotal, unit: (n: number) => `${Math.round(n)} GiB` },
    ...(c.schedulable.gpu > 0 ? [{ key: "gpu", label: "GPUs", used: c.allocated.gpu, total: c.schedulable.gpu, unit: (n: number) => plural(n, "GPU") }] : []),
  ];
}

function DailyUsage() {
  const range = useMemo(() => {
    const to = new Date();
    to.setHours(24, 0, 0, 0);
    const from = new Date(to.getTime() - 14 * 86_400_000);
    return { from: from.toISOString(), to: to.toISOString() };
  }, []);
  const series = useResource((signal) => getUsageSeries({ group: "total", from: range.from, to: range.to, step: 86_400 }, { signal }), [range], {
    live: { topics: ["usage"] },
  });
  if (series.error) {
    return <ErrorState compact error={series.error} onRetry={() => void series.reload()} />;
  }
  const data = series.data;
  const values = data?.series[0]?.values ?? [];
  const start = data ? Date.parse(data.from) : 0;
  const bars = values.map((v, i) => {
    const day = new Date(start + i * (data?.step ?? 86_400) * 1000).toISOString();
    return { key: day, label: shortDate(day).replace(/^\w+ /, ""), value: v };
  });
  return (
    <div className="card-pad">
      {series.loading ? (
        <div style={{ height: 210 }} />
      ) : (
        <BarChart title="Units per day" aside={<span className="soft">Last 14 days</span>} bars={bars} format={(v) => cu(v)} height={180} empty="You haven't used any units in the last 14 days." />
      )}
    </div>
  );
}

export function Overview() {
  useTitle("Overview");
  const me = useMe();
  const user = me.user.username;
  const jobs = useResource((signal) => listJobs({ state: ["active"], limit: 8 }, { signal }), [], { live: { topics: ["job", "queue"], owner: user } });
  const services = useResource((signal) => listServices({ signal }), [], { live: { topics: ["service"], owner: user } });
  const capacity = useResource((signal) => getCapacity({ signal }), [], { live: { topics: ["node", "job", "service", "queue"] } });
  const usage = me.usage;
  // The overview is what runs now: a service that was stopped or ran out of time is not counted.
  const live = services.data?.items.filter(isActive);
  const running = jobs.data?.items.filter((j) => j.state !== "queued").length ?? 0;
  const queued = jobs.data?.items.filter((j) => j.state === "queued").length ?? 0;

  return (
    <Page>
      <PageHeader title="Overview">
        <Button tone="primary" icon="plus" onClick={() => navigate(paths.newJob())}>
          New job
        </Button>
      </PageHeader>

      <div className="grid-2">
        <Card pad>
          <WindowMeter title="This week" w={usage.week} />
        </Card>
        <Card pad>
          <WindowMeter title="This month" w={usage.month} />
        </Card>
      </div>

      <Card>
        {jobs.loading ? (
          <StatsSkeleton />
        ) : (
          <Stats count={4}>
            <Stat label="Rate" value={rate(usage.rate)} />
            <Stat label="Running" value={running} />
            <Stat label="Queued" value={queued} />
            <Stat label="Services" value={live?.length ?? "–"} />
          </Stats>
        )}
      </Card>

      <Section
        title="Your work"
        action={
          <a className="btn btn-secondary btn-chip" href={paths.jobs()} onClick={(e) => linkClick(e, paths.jobs())}>
            <span>All jobs</span>
          </a>
        }
      >
        <Card clip>
          {jobs.loading ? (
            <RowsSkeleton rows={3} />
          ) : jobs.error ? (
            <ErrorState error={jobs.error} onRetry={() => void jobs.reload()} />
          ) : jobs.data && jobs.data.items.length ? (
            <Rows label="Running and queued jobs">
              {jobs.data.items.map((j) => (
                <JobRow key={j.id} job={j} />
              ))}
            </Rows>
          ) : (
            <EmptyState
              compact
              icon="terminal-2"
              title="Nothing running"
              line="Submit a job here or with quark run, and it shows up while it waits and runs."
              action={
                <Button tone="primary" icon="plus" onClick={() => navigate(paths.newJob())}>
                  New job
                </Button>
              }
            />
          )}
        </Card>
      </Section>

      <div className="grid-2">
        <Section title="Usage">
          <Card>
            <DailyUsage />
          </Card>
        </Section>
        <Section title="Cluster">
          <Card pad>
            {capacity.loading ? (
              <div style={{ height: 210 }} />
            ) : capacity.error || !capacity.data ? (
              <ErrorState compact error={capacity.error} onRetry={() => void capacity.reload()} />
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
                <div className="meter-label" style={{ fontSize: 13 }}>
                  <span>
                    {capacity.data.nodes_ready} of {plural(capacity.data.nodes, "node")} ready
                  </span>
                  <span>
                    {rate(capacity.data.rate)} of {rate(capacity.data.capacity_rate)}
                  </span>
                </div>
                {capacityMeters(capacity.data).map((m) => (
                  <Meter
                    key={m.key}
                    compact
                    label={m.label}
                    aside={`${m.unit(m.used)} of ${m.unit(m.total)}`}
                    segments={[{ label: "Allocated", value: m.used, color: "var(--series-1)" }]}
                    limit={m.total}
                    format={m.unit}
                  />
                ))}
                <div className="meter-label">
                  <span>
                    {plural(capacity.data.running_jobs, "job")} running, {capacity.data.queued_jobs} queued across everyone
                  </span>
                </div>
              </div>
            )}
          </Card>
        </Section>
      </div>

      {live?.length ? (
        <Section title="Your services">
          <Card clip>
            <Rows label="Services">
              {live.slice(0, 6).map((s) => {
                const st = SERVICE_STATE[s.state];
                return (
                  <Row
                    key={s.id}
                    href={paths.service(s.id)}
                    name={s.spec.name}
                    sub={
                      <>
                        <span className="handle">{s.urls[0]?.url.replace(/^https?:\/\//, "") ?? s.internal_address}</span> · {rate(s.cu.rate)}
                      </>
                    }
                    end={<StatePill tone={st.tone} label={st.label} live={st.live} />}
                  />
                );
              })}
            </Rows>
          </Card>
        </Section>
      ) : null}
    </Page>
  );
}
