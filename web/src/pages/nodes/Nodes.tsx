// Every node: a summary of the cluster's room on top (each resource split into Quark's work, the
// reserve, other tenants and free), then one card per node with the same bars, its pool, whether
// it is ready and what it is worth. Pools filter the list from the URL. Live from the stream.
import { useMemo } from "react";
import { getCapacity, listNodes } from "../../api/endpoints.ts";
import type { Node } from "../../api/types.ts";
import { cpuLabel, memLabel, plural, rate } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { linkClick, navigate, paths, useLocation } from "../../router.ts";
import { useTitle } from "../../shell/frame.tsx";
import { Segmented } from "../../ui/fields.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Bone, Card, EmptyState, ErrorState, Page, PageHeader, Section, Stat, Stats, StatsSkeleton } from "../../ui/page.tsx";
import { NodeState, PoolChip, SplitBar } from "./parts.tsx";
import { clusterSplits, nodeSplits } from "./split.ts";

function NodeCard({ node }: { node: Node }) {
  const href = paths.node(node.name);
  return (
    <a href={href} className="link-card" onClick={(e) => linkClick(e, href)} aria-label={`Node ${node.name}`}>
      <div className="link-card-head">
        <span className="link-card-title mono">{node.name}</span>
        <PoolChip pool={node.pool} />
        <NodeState node={node} />
        <Icon name="chevron-right" size={14} className="row-chev" />
      </div>
      {nodeSplits(node).map((s) => (
        <SplitBar key={s.key} s={s} compact />
      ))}
      <div className="link-card-foot">
        {plural(node.workloads, "workload")} · {rate(node.rate)} of {rate(node.capacity_rate)}
      </div>
    </a>
  );
}

function CardsSkeleton() {
  return (
    <div className="grid-3" aria-busy="true" aria-label="Loading">
      {Array.from({ length: 6 }, (_, i) => (
        <Card key={i} pad>
          <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
            <Bone w="45%" h={14} />
            <Bone w="100%" h={6} round />
            <Bone w="100%" h={6} round />
            <Bone w="55%" h={10} />
          </div>
        </Card>
      ))}
    </div>
  );
}

export function Nodes() {
  useTitle("Nodes");
  const location = useLocation();
  const pool = new URLSearchParams(location.split("?")[1] ?? "").get("pool") ?? "all";
  const nodes = useResource((signal) => listNodes({ signal }), [], { live: { topics: ["node", "job", "service"] } });
  const capacity = useResource((signal) => getCapacity({ signal }), [], { live: { topics: ["node", "job", "service", "queue"] } });
  const pools = useMemo(() => [...new Set((nodes.data ?? []).map((n) => n.pool))].sort(), [nodes.data]);
  const shown = (nodes.data ?? []).filter((n) => pool === "all" || n.pool === pool).sort((a, b) => a.pool.localeCompare(b.pool) || a.name.localeCompare(b.name));
  const c = capacity.data;

  return (
    <Page>
      <PageHeader title="Nodes" />
      <Card>
        {capacity.loading ? (
          <StatsSkeleton count={4} />
        ) : capacity.error || !c ? (
          <ErrorState compact error={capacity.error} onRetry={() => void capacity.reload()} />
        ) : (
          <Stats count={4}>
            <Stat label="Ready" value={c.nodes_ready} sub={`of ${c.nodes}`} />
            <Stat label="Rate" value={rate(c.rate)} sub={`of ${rate(c.capacity_rate)}`} />
            <Stat label="Largest free" value={cpuLabel(c.largest_free.cpu)} sub={[memLabel(c.largest_free.memory), c.largest_free.gpu ? plural(c.largest_free.gpu, "GPU") : ""].filter(Boolean).join(" · ")} />
            <Stat label="Work" value={plural(c.running_jobs + c.services, "workload")} sub={c.queued_jobs ? `${c.queued_jobs} queued` : undefined} />
          </Stats>
        )}
        {nodes.data && nodes.data.some((n) => n.ready) ? (
          <div className="card-pad grid-3 card-rule">
            {clusterSplits(nodes.data).map((s) => (
              <SplitBar key={s.key} s={s} legend={s.key === "cpu"} compact />
            ))}
          </div>
        ) : null}
      </Card>

      <Section
        title="All nodes"
        action={
          pools.length > 1 ? (
            <Segmented
              label="Pool"
              quiet
              value={pool}
              onChange={(v) => navigate(v === "all" ? paths.nodes() : `${paths.nodes()}?pool=${encodeURIComponent(v)}`, { replace: true, keepScroll: true })}
              options={[{ value: "all", label: "All" }, ...pools.map((p) => ({ value: p, label: p, count: nodes.data?.filter((n) => n.pool === p).length }))]}
            />
          ) : undefined
        }
      >
        {nodes.loading ? (
          <CardsSkeleton />
        ) : nodes.error ? (
          <Card>
            <ErrorState error={nodes.error} onRetry={() => void nodes.reload()} />
          </Card>
        ) : shown.length === 0 ? (
          <Card>
            <EmptyState
              icon="server"
              title={pool === "all" ? "No nodes yet" : "No nodes in this pool"}
              line={pool === "all" ? "Quark lists a node here as soon as the cluster reports it." : `Nothing is in the pool ${pool} any more.`}
            />
          </Card>
        ) : (
          <div className="grid-3 settle" key={pool}>
            {shown.map((n) => (
              <NodeCard key={n.name} node={n} />
            ))}
          </div>
        )}
      </Section>
    </Page>
  );
}
