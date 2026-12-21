// The audit log, for admins: who did what to what, newest first, with the API token and the coding
// agent when a request named them. Filters by person, action and target live in the URL; older
// entries load as the list nears its end.
import { useEffect, useMemo, useRef, useState } from "react";
import { getDirectory, listAudit } from "../../api/endpoints.ts";
import type { AuditEvent, Page as Paged } from "../../api/types.ts";
import { dateTime } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { navigate, paths, useLocation } from "../../router.ts";
import { Avatar, Badge, Button, Chip, MonoPill } from "../../ui/controls.tsx";
import { Picker, SearchField, type PickerOption } from "../../ui/fields.tsx";
import type { IconName } from "../../ui/icons/Icon.tsx";
import { Tooltip } from "../../ui/overlay.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Page, PageHeader, Row, Rows, RowsSkeleton } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";
import { AdminOnly } from "./parts.tsx";

/** Every action code the server writes, with what it means. */
export const ACTIONS: Record<string, string> = {
  "access.denied": "A request was refused",
  "auth.device_approve": "Approved a device sign-in",
  "auth.device_deny": "Denied a device sign-in",
  "auth.invite_accept": "Accepted an invite",
  "auth.login": "Signed in",
  "auth.logout": "Signed out",
  "auth.password": "Changed a password",
  "auth.setup": "Set up the server",
  "expose.hostname": "Published a hostname",
  "job.cancel": "Cancelled a job",
  "job.delete": "Deleted a job",
  "job.submit": "Submitted a job",
  "job.update": "Changed a job",
  "node.update": "Changed a node",
  "pipeline.apply": "Applied a pipeline",
  "pipeline.cancel": "Cancelled a pipeline",
  "pipeline.delete": "Deleted a pipeline",
  "secret.delete": "Deleted a secret",
  "secret.set": "Set a secret",
  "service.create": "Created a service",
  "service.delete": "Deleted a service",
  "service.update": "Changed a service",
  "settings.update": "Changed the settings",
  "token.create": "Created a token",
  "token.delete": "Revoked a token",
  "user.create": "Added a person",
  "user.delete": "Deleted a person",
  "user.invite": "Made an invite link",
  "user.update": "Changed a person",
  "volume.delete": "Deleted a volume",
};

const ICON: Record<string, IconName> = {
  access: "ban",
  auth: "key",
  expose: "world",
  job: "list",
  node: "server",
  pipeline: "route",
  secret: "lock",
  service: "world",
  settings: "settings",
  token: "circle-key",
  user: "users",
  volume: "database",
};

const iconOf = (action: string): IconName => ICON[action.split(".")[0]] ?? "history";

function EventRow({ e }: { e: AuditEvent }) {
  const system = e.actor === "system";
  return (
    <Row
      lead={system ? <span className="audit-system" aria-hidden="true">Q</span> : <Avatar name={e.actor} src={e.actor_avatar_url} size={26} />}
      name={<span className="audit-summary">{e.summary}</span>}
      line={
        <>
          {e.outcome === "denied" ? (
            <Badge tone="red" icon="ban">
              denied
            </Badge>
          ) : e.outcome === "error" ? (
            <Badge tone="orange" icon="alert-triangle">
              error
            </Badge>
          ) : null}
        </>
      }
      sub={
        <span className="audit-sub">
          <MonoPill>{e.action}</MonoPill>
          <span>{e.actor}</span>
          {e.target ? <span className="handle">{e.target}</span> : null}
          {e.token ? <Chip icon="key">{e.token}</Chip> : null}
          {e.agent ? <Chip icon="robot">{e.agent}</Chip> : null}
          {e.ip ? <span className="mono faint">{e.ip}</span> : null}
        </span>
      }
      end={
        <Tooltip label={dateTime(e.at)}>
          <span className="row-figure soft" tabIndex={0}>
            <RelativeTime at={e.at} tooltip={false} />
          </span>
        </Tooltip>
      }
    />
  );
}

function AuditView() {
  const location = useLocation();
  const q = new URLSearchParams(location.split("?")[1] ?? "");
  const actor = q.get("actor") ?? "";
  const action = q.get("action") ?? "";
  const target = q.get("target") ?? "";
  const [targetDraft, setTargetDraft] = useState(target);
  useEffect(() => setTargetDraft(target), [target]);

  const set = (k: string, v: string) => {
    const next = new URLSearchParams(q);
    if (v) {
      next.set(k, v);
    } else {
      next.delete(k);
    }
    navigate(paths.audit(Object.fromEntries(next)), { replace: true, keepScroll: true });
  };
  // The target filter is an exact match, so it applies after typing pauses rather than on each key.
  useEffect(() => {
    if (targetDraft.trim() === target) {
      return;
    }
    const t = window.setTimeout(() => set("target", targetDraft.trim()), 400);
    return () => window.clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [targetDraft]);

  const directory = useResource((signal) => getDirectory({ signal }), []);
  const first = useResource((signal) => listAudit({ actor: actor || undefined, action: action || undefined, target: target || undefined, limit: 50 }, { signal }), [actor, action, target]);
  const [more, setMore] = useState<{ items: AuditEvent[]; cursor: string | null; loading: boolean; error: unknown }>({ items: [], cursor: null, loading: false, error: null });
  useEffect(() => setMore({ items: [], cursor: first.data?.next_cursor ?? null, loading: false, error: null }), [first.data]);

  const loadMore = async () => {
    if (!more.cursor || more.loading) {
      return;
    }
    setMore((m) => ({ ...m, loading: true, error: null }));
    try {
      const page: Paged<AuditEvent> = await listAudit({ actor: actor || undefined, action: action || undefined, target: target || undefined, limit: 50, cursor: more.cursor });
      setMore((m) => ({ items: [...m.items, ...page.items], cursor: page.next_cursor ?? null, loading: false, error: null }));
    } catch (error) {
      setMore((m) => ({ ...m, loading: false, error }));
    }
  };
  const loadRef = useRef(loadMore);
  loadRef.current = loadMore;
  const sentinel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = sentinel.current;
    if (!el) {
      return;
    }
    const io = new IntersectionObserver((entries) => entries.some((x) => x.isIntersecting) && void loadRef.current(), { rootMargin: "400px" });
    io.observe(el);
    return () => io.disconnect();
  }, [first.data]);

  const people: PickerOption<string>[] = useMemo(
    () => [
      { value: "", title: "Everyone", icon: "users" },
      ...(directory.data ?? []).map((p) => ({ value: p.username, title: p.display_name || p.username, hint: <span className="handle">{p.username}</span>, icon: "user" as const })),
      { value: "system", title: "Quark", icon: "sparkles" as const },
    ],
    [directory.data],
  );
  const actions: PickerOption<string>[] = useMemo(
    () => [{ value: "", title: "Every action", icon: "list-details" }, ...Object.entries(ACTIONS).map(([code, what]) => ({ value: code, title: what, hint: <span className="handle">{code}</span>, icon: iconOf(code) }))],
    [],
  );
  const items = [...(first.data?.items ?? []), ...more.items];
  const filtered = !!(actor || action || target);

  return (
    <Page>
      <PageHeader title="Audit log" />
      <div className="toolbar">
        <Picker compact searchable label="Person" value={actor} options={people} onChange={(v) => set("actor", v)} />
        <Picker compact searchable label="Action" value={action} options={actions} onChange={(v) => set("action", v)} />
        <SearchField label="Target" placeholder="Target, such as j-7f3k2a" value={targetDraft} onChange={setTargetDraft} width={240} />
        {filtered ? (
          <Button size="chip" icon="x" onClick={() => navigate(paths.audit(), { replace: true, keepScroll: true })}>
            Clear
          </Button>
        ) : null}
      </div>
      <Card clip>
        {first.loading ? (
          <RowsSkeleton rows={8} />
        ) : first.error ? (
          <ErrorState error={first.error} onRetry={() => void first.reload()} />
        ) : items.length ? (
          <>
            <Rows label="Audit log">
              {items.map((e) => (
                <EventRow key={e.id} e={e} />
              ))}
            </Rows>
            {more.loading ? <RowsSkeleton rows={2} /> : null}
            {more.error ? (
              <div className="card-pad">
                <ErrorLine error={more.error} />
              </div>
            ) : null}
            <div ref={sentinel} aria-hidden="true" />
          </>
        ) : (
          <EmptyState compact icon="history" title={filtered ? "Nothing matches" : "Nothing yet"} />
        )}
      </Card>
    </Page>
  );
}

export function Audit() {
  return (
    <AdminOnly title="Audit log">
      <AuditView />
    </AdminOnly>
  );
}
