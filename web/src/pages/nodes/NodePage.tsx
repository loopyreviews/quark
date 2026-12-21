// One node: how its room divides per resource and what it uses live, what runs there, what the
// cluster says about the machine, and for admins where it sits (pool), what Quark keeps back
// (reserve) and whether Quark places new work on it. Settings save as they change.
import { ApiError } from "../../api/client.ts";
import { getNode, listJobs, listServices, patchNode } from "../../api/endpoints.ts";
import type { Node, Resources } from "../../api/types.ts";
import { dateTime, plural, rate, resourcesLabel } from "../../lib/format.ts";
import { formatCpuMillis, formatMemoryMib, parseCpu, parseMemory } from "../../lib/quantity.ts";
import { useResource } from "../../lib/resource.ts";
import { countError, nameError } from "../../lib/validation.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { AutoSwitch, AutoTextField, useSaveQueue } from "../../ui/AutoSave.tsx";
import { Button, Chips, StatePill } from "../../ui/controls.tsx";
import { Bone, Card, EmptyState, ErrorState, Kv, Page, PageHeader, Row, Rows, RowsSkeleton, Section, SettingRow, Settings } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { JobRow, SERVICE_STATE } from "../parts.tsx";
import { NodeState, PoolChip, SplitBar } from "./parts.tsx";
import { nodeSplits } from "./split.ts";

/** What runs on the node: the person's own work, or everyone's for an admin. */
function RunningHere({ node, admin }: { node: Node; admin: boolean }) {
  const owner = useMe().user.username;
  const jobs = useResource((signal) => listJobs({ state: ["active"], all: admin || undefined, limit: 500 }, { signal }), [admin], { live: { topics: ["job"], owner: admin ? null : owner } });
  const services = useResource((signal) => listServices({ signal, all: admin }), [admin], { live: { topics: ["service"], owner: admin ? null : owner } });
  if (jobs.loading || services.loading) {
    return <RowsSkeleton rows={3} />;
  }
  if (jobs.error || services.error) {
    return (
      <ErrorState
        error={jobs.error ?? services.error}
        onRetry={() => {
          void jobs.reload();
          void services.reload();
        }}
      />
    );
  }
  const here = (jobs.data?.items ?? []).filter((j) => j.state !== "queued" && j.nodes?.includes(node.name));
  const svc = (services.data?.items ?? []).filter((s) => s.nodes?.includes(node.name));
  if (!here.length && !svc.length) {
    return (
      <EmptyState
        compact
        icon="server"
        title="Nothing running here"
        line={node.workloads > 0 && !admin ? `${plural(node.workloads, "workload")} of other people run here.` : "Work Quark places on this node shows up here."}
      />
    );
  }
  return (
    <Rows label="Running on this node">
      {here.map((j) => (
        <JobRow key={j.id} job={j} showOwner={admin} mine={admin && j.owner === owner} />
      ))}
      {svc.map((s) => {
        const st = SERVICE_STATE[s.state];
        return <Row key={s.id} href={paths.service(s.id)} name={s.spec.name} sub={<>{admin ? `${s.owner} · ` : ""}{resourcesLabel(s.spec.resources, s.spec.replicas ?? 1)} · {rate(s.cu.rate)}</>} end={<StatePill tone={st.tone} label={st.label} live={st.live} />} />;
      })}
    </Rows>
  );
}

/** The admin's settings: whether Quark places work here, its pool and its reserve. */
function Placement({ node, onSaved }: { node: Node; onSaved: (n: Node) => void }) {
  const queue = useSaveQueue();
  const save = (patch: Parameters<typeof patchNode>[1]) =>
    queue(async () => {
      onSaved(await patchNode(node.name, patch));
    });
  const reserve = (change: Partial<Resources>) => save({ reserve: { ...node.reserve, ...change } });
  const cpuError = (v: string) => {
    const p = parseCpu(v);
    return p.ok ? null : p.error;
  };
  const memError = (v: string) => {
    const p = parseMemory(v);
    return p.ok ? null : p.error;
  };
  return (
    <Settings>
      <SettingRow name="Schedulable" why="Off drains it: what runs here finishes, and nothing new is placed." inline>
        <AutoSwitch checked={node.schedulable} label="Schedulable" save={(schedulable) => save({ schedulable })} />
      </SettingRow>
      <SettingRow name="Pool" why="Work that names a pool runs only on that pool's nodes.">
        <AutoTextField label="Pool" mono value={node.pool} validate={(v) => nameError("A pool name", v.trim())} save={(v) => save({ pool: v.trim() })} />
      </SettingRow>
      <SettingRow name="Reserved CPU" why="Kept back for the machine and what runs outside Quark.">
        <AutoTextField label="Reserved CPU" mono value={node.reserve.cpu} validate={cpuError} save={(v) => reserve({ cpu: formatCpuMillis((parseCpu(v) as { value: number }).value) })} />
      </SettingRow>
      <SettingRow name="Reserved memory">
        <AutoTextField label="Reserved memory" mono value={node.reserve.memory} validate={memError} save={(v) => reserve({ memory: formatMemoryMib((parseMemory(v) as { value: number }).value) })} />
      </SettingRow>
      {node.allocatable.gpu > 0 || node.reserve.gpu > 0 ? (
        <SettingRow name="Reserved GPUs">
          <AutoTextField label="Reserved GPUs" mono inputMode="numeric" value={String(node.reserve.gpu)} validate={(v) => countError("Reserved GPUs", v, 0, node.allocatable.gpu)} save={(v) => reserve({ gpu: Number(v.trim()) })} />
        </SettingRow>
      ) : null}
    </Settings>
  );
}

function Details({ node }: { node: Node }) {
  const items: [React.ReactNode, React.ReactNode][] = [
    ["Machine", resourcesLabel(node.capacity)],
    ["For pods", resourcesLabel(node.allocatable)],
    ["Reserve", resourcesLabel(node.reserve)],
    ["Rate", `${rate(node.rate)} of ${rate(node.capacity_rate)}`],
    ["Runtimes", <Chips items={node.runtimes} />],
  ];
  const info = node.info;
  if (info?.os || info?.arch) {
    items.push(["System", [info.os, info.arch].filter(Boolean).join(" · ")]);
  }
  if (info?.kubelet) {
    items.push(["Kubelet", <span className="mono">{info.kubelet}</span>]);
  }
  if (info?.address) {
    items.push(["Address", <span className="mono">{info.address}</span>]);
  }
  items.push(["First seen", dateTime(node.first_seen_at)]);
  items.push(["Last seen", <RelativeTime at={node.last_seen_at} />]);
  return <Kv items={items} />;
}

function Labels({ labels }: { labels: Record<string, string> }) {
  const entries = Object.entries(labels).sort(([a], [b]) => a.localeCompare(b));
  return <Kv items={entries.map(([k, v]) => [<span className="mono">{k}</span>, <span className="mono">{v || "\u00a0"}</span>])} />;
}

export function NodePage({ name }: { name: string }) {
  useTitle(name);
  const me = useMe();
  const admin = me.user.role === "admin";
  const node = useResource((signal) => getNode(name, { signal }), [name], { live: { topics: ["node", "job", "service"] } });
  const back = { href: paths.nodes(), label: "Nodes" };

  if (node.loading) {
    return (
      <Page>
        <PageHeader title={<Bone w={140} h={22} />} back={back} />
        <Card pad>
          <div className="grid-3">
            {[0, 1, 2].map((i) => (
              <div key={i} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <Bone w="40%" h={10} />
                <Bone w="60%" h={22} />
                <Bone w="100%" h={8} round />
              </div>
            ))}
          </div>
        </Card>
        <Card>
          <RowsSkeleton rows={3} />
        </Card>
      </Page>
    );
  }
  if (node.error || !node.data) {
    const missing = node.error instanceof ApiError && node.error.status === 404;
    return (
      <Page>
        <PageHeader title={name} back={back} />
        <Card>
          {missing ? (
            <EmptyState icon="search" title="No such node" line={`The cluster reports no node called ${name}. It may have been removed.`} action={<Button onClick={() => navigate(paths.nodes())}>All nodes</Button>} />
          ) : (
            <ErrorState error={node.error} onRetry={() => void node.reload()} />
          )}
        </Card>
      </Page>
    );
  }
  const n = node.data;
  const labels = n.labels ?? {};
  return (
    <Page>
      <PageHeader
        title={<span className="mono">{n.name}</span>}
        back={back}
        lead={
          <>
            <NodeState node={n} />
            <PoolChip pool={n.pool} />
          </>
        }
      />
      <Card pad>
        <div className="grid-3">
          {nodeSplits(n).map((s) => (
            <SplitBar key={s.key} s={s} legend />
          ))}
        </div>
      </Card>

      <Section title="Running here">
        <Card clip>
          <RunningHere node={n} admin={admin} />
        </Card>
      </Section>

      <div className="grid-2 is-top">
        {admin ? (
          <Section title="Placement">
            <Card>
              <Placement node={n} onSaved={(next) => node.set(() => next)} />
            </Card>
          </Section>
        ) : null}
        <Section title="Machine">
          <Card pad>
            <Details node={n} />
          </Card>
        </Section>
        {Object.keys(labels).length ? (
          <Section title="Labels">
            <Card pad>
              <Labels labels={labels} />
            </Card>
          </Section>
        ) : null}
      </div>
    </Page>
  );
}
