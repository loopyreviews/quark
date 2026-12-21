// The services list: what runs, whether it answers, where, and until when. The view, the name
// filter and, for admins, everyone's services are in the URL. It refreshes from the live stream.
import { useMemo, useState } from "react";
import { listServicesBy } from "../../api/resource-endpoints.ts";
import type { Service } from "../../api/types.ts";
import { plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths, useLocation } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { Notice } from "../../ui/blocks.tsx";
import { Button } from "../../ui/controls.tsx";
import { SearchField, Segmented, Switch } from "../../ui/fields.tsx";
import { Card, EmptyState, ErrorState, Page, PageHeader, Rows, RowsSkeleton } from "../../ui/page.tsx";
import { ServiceRow, isActive } from "./parts.tsx";

type View = "active" | "stopped" | "all";

function readQuery(location: string) {
  const i = location.indexOf("?");
  const q = new URLSearchParams(i >= 0 ? location.slice(i) : "");
  const view = q.get("view");
  return { view: (view === "stopped" || view === "all" ? view : "active") as View, name: q.get("q") ?? "", all: q.get("all") === "1" };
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
  const s = q.toString();
  return s ? `?${s}` : "";
}

export function Services() {
  useTitle("Services");
  const me = useMe();
  const policy = me.user.policy;
  const admin = me.user.role === "admin";
  const query = readQuery(useLocation());
  const [text, setText] = useState(query.name);
  const everyone = admin && query.all;
  const list = useResource((signal) => listServicesBy({ all: everyone || undefined, limit: 500 }, { signal }), [everyone], {
    live: { topics: ["service"], owner: everyone ? null : me.user.username },
  });
  const set = (patch: Partial<typeof query>) => navigate(`${paths.services()}${writeQuery({ ...query, ...patch })}`, { replace: true, keepScroll: true });

  const all = list.data?.items ?? [];
  const needle = text.trim().toLowerCase();
  const shown = useMemo(
    () => all.filter((s) => (query.view === "all" || (query.view === "active") === isActive(s)) && (!needle || s.spec.name.toLowerCase().includes(needle) || s.owner.includes(needle))),
    [all, query.view, needle],
  );
  const mine = all.filter((s) => s.owner === me.user.username);
  const atLimit = !list.loading && !list.error && mine.length >= policy.max_services;
  const canCreate = policy.create_services;

  const newButton = canCreate ? (
    <Button tone="primary" icon="plus" disabled={atLimit} onClick={() => navigate(paths.newService())}>
      New service
    </Button>
  ) : null;

  const empty =
    needle !== ""
      ? { icon: "search" as const, title: "No services match", line: `Nothing here is named like “${text.trim()}”.` }
      : query.view === "stopped"
        ? { icon: "player-stop" as const, title: "Nothing stopped", line: "Services you stop, and temporary ones that run out of time, wait here to be started again." }
        : !canCreate
          ? { icon: "server" as const, title: "No services", line: "Your role can't run services. An admin can change that." }
          : {
              icon: "server" as const,
              title: query.view === "active" ? "Nothing running" : "No services yet",
              line: "A service keeps a container answering at its own address: a model API, a notebook, a demo.",
            };

  return (
    <Page>
      <PageHeader title="Services">{newButton}</PageHeader>
      <div className="toolbar">
        <Segmented
          label="Which services"
          value={query.view}
          onChange={(view) => set({ view })}
          options={[
            { value: "active", label: "Active" },
            { value: "stopped", label: "Stopped" },
            { value: "all", label: "All" },
          ]}
        />
        <div data-page-search>
          <SearchField value={text} onChange={setText} label="Filter by name" shortcut="/" />
        </div>
        {admin ? (
          <label className="toolbar-end" style={{ display: "inline-flex", alignItems: "center", gap: 8, fontSize: 13 }}>
            <span className="soft">Everyone</span>
            <Switch checked={query.all} onChange={(v) => set({ all: v })} label="Show everyone's services" />
          </label>
        ) : null}
      </div>
      {atLimit && canCreate ? <Notice tone="wait">You have {plural(mine.length, "service")}, the most your role allows. Delete one to start another; a stopped service still counts.</Notice> : null}
      <Card clip>
        {list.loading ? (
          <RowsSkeleton rows={6} lead={everyone} />
        ) : list.error ? (
          <ErrorState error={list.error} onRetry={() => void list.reload()} />
        ) : shown.length === 0 ? (
          <EmptyState
            icon={empty.icon}
            title={empty.title}
            line={empty.line}
            action={
              needle ? (
                <Button onClick={() => setText("")}>Clear filter</Button>
              ) : query.view !== "stopped" && canCreate && !atLimit ? (
                <Button tone="primary" icon="plus" onClick={() => navigate(paths.newService())}>
                  New service
                </Button>
              ) : null
            }
          />
        ) : (
          <Rows label="Services">
            {shown.map((s: Service) => (
              <ServiceRow key={s.id} service={s} showOwner={everyone} mine={everyone && s.owner === me.user.username} />
            ))}
          </Rows>
        )}
      </Card>
    </Page>
  );
}
