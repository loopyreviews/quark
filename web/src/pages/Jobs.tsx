// The jobs list. The view (active, finished, all), the name filter and, for admins, everyone's
// jobs are in the URL, so a filtered list can be linked and survives a reload. The list loads
// more as it nears the end, and refreshes itself from the live stream.
import { useEffect, useRef, useState } from "react";
import { listJobs, type JobFilter } from "../api/endpoints.ts";
import type { Job } from "../api/types.ts";
import { useLive } from "../api/live.ts";
import { isAbort } from "../api/client.ts";
import { navigate, paths, useLocation } from "../router.ts";
import { useMe } from "../session.tsx";
import { useTitle } from "../shell/frame.tsx";
import { Button } from "../ui/controls.tsx";
import { SearchField, Segmented, Switch } from "../ui/fields.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Rows, RowsSkeleton } from "../ui/page.tsx";
import { Spinner } from "../ui/controls.tsx";
import { JobRow } from "./parts.tsx";

type View = "active" | "finished" | "all";
const PAGE = 50;

function readQuery(search: string) {
  const q = new URLSearchParams(search);
  const view = q.get("view");
  return {
    view: (view === "finished" || view === "all" ? view : "active") as View,
    name: q.get("q") ?? "",
    all: q.get("all") === "1",
  };
}

function writeQuery(v: { view: View; name: string; all: boolean }): string {
  const q = new URLSearchParams();
  if (v.view !== "active") {
    q.set("view", v.view);
  }
  if (v.name) {
    q.set("q", v.name);
  }
  if (v.all) {
    q.set("all", "1");
  }
  return q.toString();
}

interface ListState {
  items: Job[];
  cursor: string | null;
  loading: boolean;
  more: boolean;
  error: unknown;
  moreError: unknown;
}

export function Jobs() {
  useTitle("Jobs");
  const me = useMe();
  const admin = me.user.role === "admin";
  const location = useLocation();
  const query = readQuery(location.slice(location.indexOf("?") >= 0 ? location.indexOf("?") : location.length));
  const [text, setText] = useState(query.name);
  const [list, setList] = useState<ListState>({ items: [], cursor: null, loading: true, more: false, error: null, moreError: null });
  const ctl = useRef<AbortController | null>(null);
  const sentinel = useRef<HTMLDivElement>(null);
  const loadedCount = useRef(0);
  loadedCount.current = list.items.length;

  const filter: JobFilter = {
    state: query.view === "all" ? undefined : [query.view],
    name: query.name || undefined,
    all: admin && query.all ? true : undefined,
  };
  const key = JSON.stringify(filter);

  const set = (patch: Partial<typeof query>) => navigate(`${paths.jobs(writeQuery({ ...query, ...patch }))}`, { replace: true, keepScroll: true });

  // Typing filters after a short pause, so each keystroke doesn't cost a request.
  useEffect(() => {
    if (text.trim() === query.name) {
      return;
    }
    const t = window.setTimeout(() => set({ name: text.trim() }), 250);
    return () => window.clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [text]);

  /** Loads the first page; `keep` refetches as many rows as are shown, for a quiet refresh. */
  const load = async (keep: boolean) => {
    ctl.current?.abort();
    const c = new AbortController();
    ctl.current = c;
    if (!keep) {
      setList({ items: [], cursor: null, loading: true, more: false, error: null, moreError: null });
    }
    try {
      const page = await listJobs({ ...filter, limit: keep ? Math.min(500, Math.max(PAGE, loadedCount.current)) : PAGE }, { signal: c.signal });
      setList({ items: page.items, cursor: page.next_cursor ?? null, loading: false, more: false, error: null, moreError: null });
    } catch (e) {
      if (!isAbort(e)) {
        setList((l) => ({ ...l, loading: false, error: keep && l.items.length ? null : e }));
      }
    }
  };

  useEffect(() => {
    void load(false);
    return () => ctl.current?.abort();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  useLive({ topics: ["job"], owner: filter.all ? null : me.user.username }, () => void load(true), 400);

  const loadMore = async () => {
    if (!list.cursor || list.more) {
      return;
    }
    setList((l) => ({ ...l, more: true, moreError: null }));
    try {
      const page = await listJobs({ ...filter, limit: PAGE, cursor: list.cursor });
      setList((l) => ({ ...l, items: [...l.items, ...page.items.filter((j) => !l.items.some((x) => x.id === j.id))], cursor: page.next_cursor ?? null, more: false }));
    } catch (e) {
      setList((l) => ({ ...l, more: false, moreError: e }));
    }
  };

  // Load the next page as the end of the list comes near; no "Show more" row.
  useEffect(() => {
    const el = sentinel.current;
    if (!el || !list.cursor) {
      return;
    }
    const io = new IntersectionObserver((entries) => entries[0]?.isIntersecting && void loadMore(), { rootMargin: "400px" });
    io.observe(el);
    return () => io.disconnect();
  });

  const empty =
    query.name !== ""
      ? { title: "No jobs match", line: `Nothing ${query.view === "all" ? "" : query.view + " "}is named like “${query.name}”.` }
      : query.view === "active"
        ? { title: "Nothing running or queued", line: "Jobs you submit show up here while they wait and run." }
        : query.view === "finished"
          ? { title: "No finished jobs", line: "Jobs land here once they succeed, fail or are cancelled." }
          : { title: "No jobs yet", line: "Submit one here, or run quark run from your terminal." };

  return (
    <Page>
      <PageHeader title="Jobs">
        <Button tone="primary" icon="plus" onClick={() => navigate(paths.newJob())}>
          New job
        </Button>
      </PageHeader>
      <div className="toolbar">
        <Segmented
          label="Which jobs"
          value={query.view}
          onChange={(view) => set({ view })}
          options={[
            { value: "active", label: "Active" },
            { value: "finished", label: "Finished" },
            { value: "all", label: "All" },
          ]}
        />
        <div data-page-search>
          <SearchField value={text} onChange={setText} label="Filter by name" shortcut="/" />
        </div>
        {admin ? (
          <label className="toolbar-end" style={{ display: "inline-flex", alignItems: "center", gap: 8, fontSize: 13 }}>
            <span className="soft">Everyone</span>
            <Switch checked={query.all} onChange={(all) => set({ all })} label="Show everyone's jobs" />
          </label>
        ) : null}
      </div>
      <Card clip>
        {list.loading ? (
          <RowsSkeleton rows={6} lead={query.all} />
        ) : list.error ? (
          <ErrorState error={list.error} onRetry={() => void load(false)} />
        ) : list.items.length === 0 ? (
          <EmptyState
            icon={query.name ? "search" : "terminal-2"}
            title={empty.title}
            line={empty.line}
            action={
              query.name ? (
                <Button
                  onClick={() => {
                    setText("");
                    set({ name: "" });
                  }}
                >
                  Clear filter
                </Button>
              ) : (
                <Button tone="primary" icon="plus" onClick={() => navigate(paths.newJob())}>
                  New job
                </Button>
              )
            }
          />
        ) : (
          <>
            <Rows label="Jobs">
              {list.items.map((j) => (
                <JobRow key={j.id} job={j} showOwner={query.all} mine={query.all && j.owner === me.user.username} />
              ))}
            </Rows>
            <div ref={sentinel} />
            {list.more ? (
              <div className="table-foot" style={{ justifyContent: "center" }}>
                <Spinner />
              </div>
            ) : list.moreError ? (
              <div className="table-foot" style={{ justifyContent: "space-between" }}>
                <ErrorLine error={list.moreError} />
                <Button size="chip" onClick={() => void loadMore()}>
                  Try again
                </Button>
              </div>
            ) : null}
          </>
        )}
      </Card>
    </Page>
  );
}
