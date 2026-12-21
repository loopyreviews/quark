// Usage: the person's week and month against their limits, a chart of units over time grouped by
// person, node, kind or workload, and for admins everyone's usage and each node's. The range, step
// and grouping live in the URL so a view can be shared.
import { useMemo } from "react";
import { getJob, getSettings, getUsage, getUsageSeries, listNodeUsage, listServices, listUserUsage } from "../../api/endpoints.ts";
import type { NodeUsage, UsageGroup, UserUsage } from "../../api/types.ts";
import { clock, cu, rate, shortDate } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths, useLocation } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { SERIES_COLORS, TimeSeries, useSeriesSlots, type Series } from "../../ui/charts.tsx";
import { Avatar } from "../../ui/controls.tsx";
import { Segmented } from "../../ui/fields.tsx";
import { Bone, Card, EmptyState, ErrorState, Page, PageHeader, RowsSkeleton, Section } from "../../ui/page.tsx";
import { SortTable, type Column } from "../../ui/SortTable.tsx";
import { RANGES, STEPS, pickStep, stepsFor, topLines, unitSentence, windowFor, type RangeKey, type StepKey } from "./cu.ts";
import { WindowCell, WindowMeter } from "./parts.tsx";

/** How many named lines the chart draws; the rest are summed into "Others". */
const LINES = 5;

const GROUP_LABEL: Record<UsageGroup, string> = { total: "Total", user: "People", node: "Nodes", kind: "Kind", workload: "Workloads" };

function useQuery(): URLSearchParams {
  const location = useLocation();
  return new URLSearchParams(location.split("?")[1] ?? "");
}

/** Names for workload ids: jobs one by one, services from one list. Unknown ids keep their id. */
function useWorkloadNames(ids: string[]) {
  const key = ids.join(",");
  const names = useResource(
    ids.length
      ? async (signal) => {
          const out = new Map<string, string>();
          const jobs = ids.filter((id) => id.startsWith("j-"));
          const rest = ids.filter((id) => !id.startsWith("j-"));
          await Promise.all([
            ...jobs.map((id) =>
              getJob(id, { signal }).then(
                (j) => void out.set(id, j.spec.name ?? id),
                () => undefined,
              ),
            ),
            rest.length
              ? listServices({ signal, all: true }).then(
                  (p) => p.items.forEach((s) => out.set(s.id, s.spec.name)),
                  () => undefined,
                )
              : Promise.resolve(),
          ]);
          return out;
        }
      : null,
    [key],
  );
  return names.data ?? new Map<string, string>();
}

function UsageChart({ admin }: { admin: boolean }) {
  const q = useQuery();
  const range = (RANGES.some((r) => r.value === q.get("range")) ? q.get("range") : "7d") as RangeKey;
  const step = pickStep(range, q.get("step"));
  const groups: UsageGroup[] = admin ? ["user", "node", "kind", "workload", "total"] : ["workload", "kind", "node", "total"];
  const group = (groups.includes(q.get("group") as UsageGroup) ? q.get("group") : groups[0]) as UsageGroup;
  const set = (k: string, v: string) => {
    const next = new URLSearchParams(q);
    next.set(k, v);
    if (k === "range") {
      next.set("step", pickStep(v as RangeKey, next.get("step")));
    }
    navigate(paths.usage(Object.fromEntries(next)), { replace: true, keepScroll: true });
  };
  // The window is fixed when the controls change, not on every render.
  const win = useMemo(() => windowFor(range, step, Date.now()), [range, step]);
  const series = useResource((signal) => getUsageSeries({ group, from: win.from, to: win.to, step: win.step }, { signal }), [group, win], {
    live: { topics: ["usage"] },
  });
  const lines = useMemo(() => topLines(series.data?.series ?? [], LINES), [series.data]);
  const names = useWorkloadNames(group === "workload" ? lines.filter((l) => !l.others).map((l) => l.key) : []);

  const label = (key: string, others?: boolean) => {
    if (others) {
      return "Others";
    }
    switch (group) {
      case "kind":
        return key === "job" ? "Jobs" : key === "service" ? "Services" : key;
      case "workload":
        return names.get(key) ?? key;
      case "total":
        return "Units";
      default:
        return key;
    }
  };
  // Loading keeps the last places, so a new range repaints nobody who is still on the chart.
  const slots = useSeriesSlots(series.data ? lines.filter((l) => !l.others).map((l) => l.key) : null, group);
  const drawn: Series[] = lines.map((l, i) => ({
    key: l.key,
    label: label(l.key, l.others),
    color: l.others ? "var(--ink-faint)" : SERIES_COLORS[slots.get(l.key) ?? i],
    values: l.values,
  }));
  const formatTime = (ms: number) => {
    const iso = new Date(ms).toISOString();
    if (step === "hour") {
      return range === "24h" ? clock(iso) : `${shortDate(iso)} ${clock(iso)}`;
    }
    return shortDate(iso);
  };

  return (
    <Card>
      <div className="card-pad stack">
        <div className="control-row">
          <Segmented label="Group by" value={group} onChange={(v) => set("group", v)} options={groups.map((g) => ({ value: g, label: GROUP_LABEL[g] }))} />
          <span className="toolbar-end control-row">
            <Segmented quiet label="Step" value={step} onChange={(v) => set("step", v)} options={STEPS.filter((s) => stepsFor(range).includes(s.value)).map((s) => ({ value: s.value as StepKey, label: s.label }))} />
            <Segmented quiet label="Range" value={range} onChange={(v) => set("range", v)} options={RANGES.map((r) => ({ value: r.value, label: r.label }))} />
          </span>
        </div>
        {series.error ? (
          <ErrorState compact error={series.error} onRetry={() => void series.reload()} />
        ) : series.loading || !series.data ? (
          <Bone w="100%" h={240} />
        ) : (
          <TimeSeries
            title="Units"
            hideTitle
            series={drawn}
            start={Date.parse(series.data.from)}
            step={series.data.step}
            format={(v) => `${cu(v)} CU`}
            formatTime={formatTime}
            height={240}
            empty="Nothing was used in this range."
            stacked={group !== "total"}
          />
        )}
      </div>
    </Card>
  );
}

const PEOPLE: Column<UserUsage>[] = [
  {
    key: "person",
    label: "Person",
    wide: true,
    sort: (u) => u.display_name.toLowerCase(),
    render: (u) => (
      <span className="cell-person">
        <Avatar name={u.display_name} seed={u.username} src={u.avatar_url} size={22} />
        <span>{u.display_name}</span>
        <span className="handle">{u.username}</span>
      </span>
    ),
  },
  { key: "week", label: "Week", num: true, sort: (u) => u.week.used, render: (u) => <WindowCell w={u.week} /> },
  { key: "month", label: "Month", num: true, sort: (u) => u.month.used, render: (u) => <WindowCell w={u.month} /> },
  { key: "rate", label: "Rate", num: true, sort: (u) => u.rate, render: (u) => rate(u.rate) },
  { key: "running", label: "Running", num: true, soft: true, sort: (u) => u.running_jobs, render: (u) => u.running_jobs },
  { key: "queued", label: "Queued", num: true, soft: true, sort: (u) => u.queued_jobs, render: (u) => u.queued_jobs },
  { key: "services", label: "Services", num: true, soft: true, sort: (u) => u.services, render: (u) => u.services },
];

const NODES: Column<NodeUsage>[] = [
  { key: "node", label: "Node", wide: true, sort: (n) => n.node, render: (n) => n.node },
  { key: "rate", label: "Rate", num: true, sort: (n) => n.rate, render: (n) => `${cu(n.rate)} of ${rate(n.capacity_rate)}` },
  { key: "week", label: "Week", num: true, sort: (n) => n.week, render: (n) => cu(n.week) },
  { key: "month", label: "Month", num: true, sort: (n) => n.month, render: (n) => cu(n.month) },
];

function Everyone({ me }: { me: string }) {
  const people = useResource((signal) => listUserUsage({ signal }), [], { live: { topics: ["usage", "user", "job", "service"] } });
  const nodes = useResource((signal) => listNodeUsage({ signal }), [], { live: { topics: ["usage", "node"] } });
  return (
    <>
      <Section title="People">
        <Card clip>
          {people.loading ? (
            <RowsSkeleton rows={4} />
          ) : people.error ? (
            <ErrorState error={people.error} onRetry={() => void people.reload()} />
          ) : people.data?.length ? (
            <SortTable label="Usage by person" columns={PEOPLE} rows={people.data} rowKey={(u) => u.username} initial={{ key: "month", dir: "desc" }} href={(u) => paths.person(u.username)} mine={(u) => u.username === me} />
          ) : (
            <EmptyState compact icon="users" title="No one yet" />
          )}
        </Card>
      </Section>
      <Section title="Nodes">
        <Card clip>
          {nodes.loading ? (
            <RowsSkeleton rows={3} lead={false} />
          ) : nodes.error ? (
            <ErrorState error={nodes.error} onRetry={() => void nodes.reload()} />
          ) : nodes.data?.length ? (
            <SortTable label="Usage by node" columns={NODES} rows={nodes.data} rowKey={(n) => n.node} initial={{ key: "month", dir: "desc" }} href={(n) => paths.node(n.node)} />
          ) : (
            <EmptyState compact icon="server" title="No nodes yet" />
          )}
        </Card>
      </Section>
    </>
  );
}

export function Usage() {
  useTitle("Usage");
  const me = useMe();
  const admin = me.user.role === "admin";
  const usage = useResource((signal) => getUsage({ signal }), [], { live: { topics: ["usage", "job", "service"], owner: me.user.username } });
  const settings = useResource((signal) => getSettings({ signal }), [], { live: { topics: ["settings"] } });
  const own = usage.data ?? me.usage;

  return (
    <Page>
      <PageHeader title="Usage" />
      <div className="grid-2">
        <Card pad>
          <WindowMeter title="This week" w={own.week} />
        </Card>
        <Card pad>
          <WindowMeter title="This month" w={own.month} />
        </Card>
      </div>
      <div className="stack is-tight">
        <UsageChart admin={admin} />
        {settings.data ? <p className="footnote">{unitSentence(settings.data.cu)}</p> : null}
      </div>
      {admin ? <Everyone me={me.user.username} /> : null}
    </Page>
  );
}
