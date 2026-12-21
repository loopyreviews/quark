// The queue: everyone's running work, then everything waiting in the order it will start, with the
// reason each one waits and when it is expected to start. Your own rows are marked.
import { useMemo } from "react";
import { getQueue, listNodes } from "../api/endpoints.ts";
import { plural } from "../lib/format.ts";
import { useResource } from "../lib/resource.ts";
import { navigate, paths, useLocation } from "../router.ts";
import { useMe } from "../session.tsx";
import { useTitle } from "../shell/frame.tsx";
import { Picker } from "../ui/fields.tsx";
import { Card, EmptyState, ErrorState, Page, PageHeader, Rows, RowsSkeleton, Section } from "../ui/page.tsx";
import { JobRow } from "./parts.tsx";

export function Queue() {
  useTitle("Queue");
  const me = useMe();
  const location = useLocation();
  const pool = new URLSearchParams(location.includes("?") ? location.slice(location.indexOf("?")) : "").get("pool");
  const queue = useResource((signal) => getQueue(pool, { signal }), [pool], { live: { topics: ["queue", "job"] } });
  const nodes = useResource((signal) => listNodes({ signal }), []);
  const pools = useMemo(() => [...new Set((nodes.data ?? []).map((n) => n.pool))].sort(), [nodes.data]);
  const mine = (owner: string) => owner === me.user.username;

  return (
    <Page>
      <PageHeader title="Queue">
        {pools.length > 1 ? (
          <Picker
            compact
            align="end"
            label="Pool"
            value={pool ?? ""}
            onChange={(p) => navigate(p ? `${paths.queue()}?pool=${encodeURIComponent(p)}` : paths.queue(), { replace: true, keepScroll: true })}
            options={[{ value: "", title: "All pools", icon: "stack-2" }, ...pools.map((p) => ({ value: p, title: p, icon: "server" as const }))]}
          />
        ) : null}
      </PageHeader>
      {queue.loading ? (
        <>
          <Section title="Running">
            <Card>
              <RowsSkeleton rows={3} />
            </Card>
          </Section>
          <Section title="Waiting">
            <Card>
              <RowsSkeleton rows={5} />
            </Card>
          </Section>
        </>
      ) : queue.error || !queue.data ? (
        <Card>
          <ErrorState error={queue.error} onRetry={() => void queue.reload()} />
        </Card>
      ) : (
        <>
          <Section title={<>Running {queue.data.running.length ? <span className="soft">{queue.data.running.length}</span> : null}</>}>
            <Card clip>
              {queue.data.running.length ? (
                <Rows label="Running">
                  {queue.data.running.map((j) => (
                    <JobRow key={j.id} job={j} showOwner mine={mine(j.owner)} />
                  ))}
                </Rows>
              ) : (
                <EmptyState compact icon="player-pause" title="Nothing running" line={pool ? `No job runs in the ${pool} pool right now.` : "The cluster is idle."} />
              )}
            </Card>
          </Section>
          <Section title={<>Waiting {queue.data.waiting.length ? <span className="soft">{queue.data.waiting.length}</span> : null}</>}>
            <Card clip>
              {queue.data.waiting.length ? (
                <Rows label="Waiting, in start order">
                  {queue.data.waiting.map((e) => (
                    <JobRow key={e.job.id} job={e.job} showOwner mine={mine(e.job.owner)} position={e.position} />
                  ))}
                </Rows>
              ) : (
                <EmptyState compact icon="circle-check" title="Nothing waiting" line="Everything submitted has started." />
              )}
            </Card>
            {queue.data.waiting.some((e) => mine(e.job.owner)) ? (
              <p className="soft" style={{ fontSize: 12.5, padding: "0 4px" }}>
                {plural(queue.data.waiting.filter((e) => mine(e.job.owner)).length, "of your jobs waits", "of your jobs wait")}. The marked rows are yours.
              </p>
            ) : null}
          </Section>
        </>
      )}
    </Page>
  );
}
