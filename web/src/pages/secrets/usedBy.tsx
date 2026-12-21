// What uses a secret or a volume. The server gives ids of jobs, services and controls; this puts
// names on them from one list of each, and links each to its page.
import { Fragment, useMemo } from "react";
import { listJobs } from "../../api/endpoints.ts";
import { listControls, listServicesBy } from "../../api/resource-endpoints.ts";
import { useResource } from "../../lib/resource.ts";
import { linkClick, paths } from "../../router.ts";

export interface WorkName {
  name: string;
  href?: string;
  kind: "job" | "service" | "control" | "other";
}

/** Names for the ids of unfinished work. Failing to load one list leaves those ids as they are. */
export function useWorkNames(ids: string[]): Map<string, WorkName> {
  const want = ids.length > 0;
  const loaded = useResource(
    want
      ? async (signal) => {
          const quiet = <T,>(p: Promise<T>) => p.catch(() => null);
          const [svcs, jobs, controls] = await Promise.all([
            quiet(listServicesBy({ limit: 500 }, { signal })),
            quiet(listJobs({ state: ["active"], limit: 500 }, { signal })),
            ids.some((i) => i.startsWith("c-")) ? quiet(listControls({ signal })) : Promise.resolve(null),
          ]);
          return { svcs: svcs?.items ?? [], jobs: jobs?.items ?? [], controls: controls ?? [] };
        }
      : null,
    [want],
    { live: want ? { topics: ["service", "job"] } : null },
  );
  return useMemo(() => {
    const m = new Map<string, WorkName>();
    for (const s of loaded.data?.svcs ?? []) {
      m.set(s.id, { name: s.spec.name, href: paths.service(s.id), kind: "service" });
    }
    for (const j of loaded.data?.jobs ?? []) {
      m.set(j.id, { name: j.spec.name, href: paths.job(j.id), kind: "job" });
    }
    for (const c of loaded.data?.controls ?? []) {
      m.set(c.id, { name: c.spec.title ?? c.spec.name, href: paths.controls(), kind: "control" });
    }
    return m;
  }, [loaded.data]);
}

/** "model-api, train" with links, or "Nothing" in the soft ink. */
export function UsedBy({ ids, names, none = "Nothing uses it." }: { ids: string[] | undefined; names: Map<string, WorkName>; none?: string }) {
  if (!ids?.length) {
    return <span className="soft">{none}</span>;
  }
  return (
    <>
      {ids.map((id, i) => {
        const n = names.get(id);
        return (
          <Fragment key={id}>
            {i ? ", " : null}
            {n?.href ? (
              <a href={n.href} className="link" onClick={(e) => linkClick(e, n.href!)}>
                {n.name}
              </a>
            ) : (
              <span className="mono">{n?.name ?? id}</span>
            )}
          </Fragment>
        );
      })}
    </>
  );
}
